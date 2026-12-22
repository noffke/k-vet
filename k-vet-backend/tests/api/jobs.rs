//! Scheduled maintenance: picker usage refresh, abandoned-draft cleanup, orphaned
//! attachment sweep (T076).

// Integration tests may panic on unexpected results — that is how a test reports failure.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
use crate::common;

use chrono::Utc;
use common::TestApp;
use k_vet_backend::domain::files::AttachmentStore;
use k_vet_backend::jobs;
use rust_decimal::Decimal;
use serde_json::json;
use sqlx::{AssertSqlSafe, PgPool};

fn dec(value: &str) -> Decimal {
    Decimal::from_str_exact(value).expect("test literal is a decimal")
}

/// Ages a row so the cleanup considers it abandoned. The table names are test literals.
async fn age(pool: &PgPool, table: &str, id: i64, hours: i64) {
    let sql =
        format!("UPDATE {table} SET created_at = now() - ($2 || ' hours')::interval WHERE id = $1");
    sqlx::query(AssertSqlSafe(sql))
        .bind(id)
        .bind(hours.to_string())
        .execute(pool)
        .await
        .expect("age row");
}

async fn exists(pool: &PgPool, table: &str, id: i64) -> bool {
    let sql = format!("SELECT true FROM {table} WHERE id = $1");
    sqlx::query_scalar::<_, bool>(AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(pool)
        .await
        .expect("exists")
        .is_some()
}

#[tokio::test]
async fn the_picker_usage_table_is_rebuilt_from_the_billed_lines() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let service_id = common::seed_got_service(&pool).await;
    let drug = common::seed_drug(&pool).await;
    common::seed_lot(&pool, drug.packaging_id, 1, dec("100"), None).await;
    let customer_id = common::seed_customer(&pool).await;
    let patient_id = common::seed_patient(&pool, customer_id).await;
    let appointment_id = common::seed_appointment(&pool, Utc::now()).await;
    let treatment_id = common::seed_treatment(&pool, appointment_id, patient_id).await;

    // The service is billed twice, the drug once.
    for _ in 0..2 {
        app.post(
            &format!("/api/treatments/{treatment_id}/items"),
            json!({ "kind": "service", "service_id": service_id, "quantity": "1" }),
        )
        .await;
    }
    app.post(
        &format!("/api/treatments/{treatment_id}/items"),
        json!({
            "kind": "drug_packaging",
            "drug_packaging_id": drug.packaging_id,
            "quantity": "10"
        }),
    )
    .await;

    // A stale weight that no longer matches reality has to disappear.
    sqlx::query("INSERT INTO picker_usage (kind, item_id, uses) VALUES ('service', $1, 999)")
        .bind(service_id + 10_000)
        .execute(&pool)
        .await
        .expect("stale weight");

    let rows = jobs::refresh_picker_usage(&pool).await.expect("refresh");
    assert_eq!(rows, 2, "one row per used item");

    let service_uses: i64 =
        sqlx::query_scalar("SELECT uses FROM picker_usage WHERE kind = 'service' AND item_id = $1")
            .bind(service_id)
            .fetch_one(&pool)
            .await
            .expect("service uses");
    assert_eq!(service_uses, 2);

    let drug_uses: i64 = sqlx::query_scalar(
        "SELECT uses FROM picker_usage WHERE kind = 'drug_packaging' AND item_id = $1",
    )
    .bind(drug.packaging_id)
    .fetch_one(&pool)
    .await
    .expect("drug uses");
    assert_eq!(drug_uses, 1);

    let stale: i64 = sqlx::query_scalar("SELECT count(*) FROM picker_usage WHERE uses = 999")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(stale, 0, "the rebuild replaces the whole table");
}

#[tokio::test]
async fn untouched_drafts_are_removed_after_a_day() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;

    // Opened by accident and left alone: no field was ever filled in.
    let abandoned = app.post("/api/customers", json!({})).await.id();
    let abandoned_patient = app.post("/api/patients", json!({})).await.id();
    let abandoned_service = app
        .post("/api/services", json!({ "type": "self_defined" }))
        .await
        .id();
    let abandoned_template = app.post("/api/treatment-templates", json!({})).await.id();
    let abandoned_drug = app.post("/api/drugs", json!({})).await.id();
    let abandoned_supplier = app.post("/api/suppliers", json!({})).await.id();
    let abandoned_appointment = app.post("/api/appointments", json!({})).await.id();

    for (table, id) in [
        ("customer", abandoned),
        ("patient", abandoned_patient),
        ("service", abandoned_service),
        ("treatment_template", abandoned_template),
        ("drug", abandoned_drug),
        ("supplier", abandoned_supplier),
        ("appointment", abandoned_appointment),
    ] {
        age(&pool, table, id, 30).await;
    }

    // Just as old, but the vet started writing — that draft is work in progress.
    let started = app.post("/api/customers", json!({})).await.id();
    app.patch(
        &format!("/api/customers/{started}"),
        json!({ "last_name": "Müller" }),
    )
    .await;
    age(&pool, "customer", started, 30).await;

    // Untouched, but not yet a day old.
    let fresh = app.post("/api/customers", json!({})).await.id();

    let removed = jobs::cleanup_abandoned_drafts(&pool)
        .await
        .expect("cleanup");
    assert_eq!(removed.total(), 7, "one per abandoned draft: {removed:?}");

    assert!(!exists(&pool, "customer", abandoned).await);
    assert!(!exists(&pool, "patient", abandoned_patient).await);
    assert!(!exists(&pool, "service", abandoned_service).await);
    assert!(!exists(&pool, "treatment_template", abandoned_template).await);
    assert!(!exists(&pool, "drug", abandoned_drug).await);
    assert!(!exists(&pool, "supplier", abandoned_supplier).await);
    assert!(!exists(&pool, "appointment", abandoned_appointment).await);

    assert!(
        exists(&pool, "customer", started).await,
        "a started draft is kept"
    );
    assert!(
        exists(&pool, "customer", fresh).await,
        "today's draft is kept"
    );
}

/// An undated appointment is the vet's to-do list: written down with a note or a customer, or
/// something to bring, and dated a day or two later (2026-11-30). Only an empty one goes.
#[tokio::test]
async fn an_undated_appointment_with_anything_entered_is_kept() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;

    let with_note = app.post("/api/appointments", json!({})).await.id();
    app.patch(
        &format!("/api/appointments/{with_note}"),
        json!({ "note": "Bello impfen, Frau Müller ruft zurück" }),
    )
    .await;
    let with_customer = app.post("/api/appointments", json!({})).await.id();
    let customer_id = common::seed_customer(&pool).await;
    app.patch(
        &format!("/api/appointments/{with_customer}"),
        json!({ "customer_id": customer_id }),
    )
    .await;
    let with_reminder = app.post("/api/appointments", json!({})).await.id();
    let drug = common::seed_drug(&pool).await;
    let reminder = app
        .post(
            &format!("/api/appointments/{with_reminder}/reminders"),
            json!({ "drug_packaging_id": drug.packaging_id }),
        )
        .await;
    assert!(
        reminder.status.is_success(),
        "{}",
        String::from_utf8_lossy(&reminder.body)
    );
    let empty = app.post("/api/appointments", json!({})).await.id();
    for id in [with_note, with_customer, with_reminder, empty] {
        age(&pool, "appointment", id, 72).await;
    }

    let removed = jobs::cleanup_abandoned_drafts(&pool)
        .await
        .expect("cleanup");
    assert_eq!(removed.appointments, 1, "{removed:?}");
    assert!(!exists(&pool, "appointment", empty).await);
    for (stub, id) in [
        ("a note", with_note),
        ("a customer", with_customer),
        ("something to bring", with_reminder),
    ] {
        assert!(exists(&pool, "appointment", id).await, "a stub with {stub}");
    }
}

#[tokio::test]
async fn a_draft_with_children_is_never_removed() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;

    // An empty customer draft that already has an email address and a patient attached.
    let customer_id = app.post("/api/customers", json!({})).await.id();
    app.post(
        &format!("/api/customers/{customer_id}/emails"),
        json!({ "email": "erika@example.com", "email_type": "private" }),
    )
    .await;
    age(&pool, "customer", customer_id, 48).await;

    // An empty drug draft with a packaging under it.
    let drug_id = app.post("/api/drugs", json!({})).await.id();
    app.post(
        &format!("/api/drugs/{drug_id}/packagings"),
        json!({ "kind": "original" }),
    )
    .await;
    age(&pool, "drug", drug_id, 48).await;

    // An appointment cannot be in this test: a treatment only attaches to a *complete*
    // appointment, so a draft appointment never has children to protect.

    jobs::cleanup_abandoned_drafts(&pool)
        .await
        .expect("cleanup");

    assert!(exists(&pool, "customer", customer_id).await);
    assert!(exists(&pool, "drug", drug_id).await);
}

#[tokio::test]
async fn orphaned_attachments_are_swept_with_their_files() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let store = AttachmentStore::new(app.attachments.path());

    // Referenced by nothing: an upload whose form was abandoned.
    let orphan = app
        .post_multipart("/api/attachments", "logo.png", "image/png", &png(), &[])
        .await;
    let orphan_id = orphan.id();
    let orphan_sha: String = sqlx::query_scalar("SELECT sha256 FROM attachment WHERE id = $1")
        .bind(orphan_id)
        .fetch_one(&pool)
        .await
        .expect("sha");
    age(&pool, "attachment", orphan_id, 24 * 40).await;

    // The practice logo is referenced, so it stays whatever its age.
    let logo = app
        .post_multipart("/api/attachments", "praxis.png", "image/png", &png2(), &[])
        .await;
    let logo_id = logo.id();
    app.patch("/api/settings", json!({ "logo_attachment_id": logo_id }))
        .await;
    age(&pool, "attachment", logo_id, 24 * 40).await;

    // A young orphan is left alone: its form may still be open in another tab.
    let young = app
        .post_multipart("/api/attachments", "neu.png", "image/png", &png3(), &[])
        .await;
    let young_id = young.id();

    let swept = jobs::sweep_orphan_attachments(&pool, &store)
        .await
        .expect("sweep");
    assert_eq!(swept, 1, "only the aged orphan");

    assert!(!exists(&pool, "attachment", orphan_id).await);
    assert!(exists(&pool, "attachment", logo_id).await);
    assert!(exists(&pool, "attachment", young_id).await);
    assert!(
        !store.content_path(&orphan_sha).exists(),
        "the file goes with the row"
    );
}

/// Three distinct PNGs: identical content would be deduplicated into one attachment.
fn png() -> Vec<u8> {
    png_with(20, 90, 70)
}
fn png2() -> Vec<u8> {
    png_with(27, 54, 93)
}
fn png3() -> Vec<u8> {
    png_with(155, 80, 35)
}

fn png_with(r: u8, g: u8, b: u8) -> Vec<u8> {
    let mut bytes = Vec::new();
    let image = image::RgbImage::from_pixel(8, 8, image::Rgb([r, g, b]));
    image::DynamicImage::ImageRgb8(image)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .expect("encodes png");
    bytes
}

/// The day `days_ago` days back, in the practice's time zone as the job counts.
fn days_ago(days: u64) -> chrono::NaiveDate {
    chrono::Local::now().date_naive() - chrono::Days::new(days)
}

/// Records the animal's death `days` days back, archiving it as the app does.
async fn died(pool: &PgPool, patient_id: i64, days: u64) {
    sqlx::query("UPDATE patient SET date_of_death = $2, archived = true WHERE id = $1")
        .bind(patient_id)
        .bind(days_ago(days))
        .execute(pool)
        .await
        .expect("death");
}

async fn customer_archived(pool: &PgPool, customer_id: i64) -> bool {
    sqlx::query_scalar("SELECT archived FROM customer WHERE id = $1")
        .bind(customer_id)
        .fetch_one(pool)
        .await
        .expect("customer")
}

/// A customer whose animals have all died is archived the set number of days after the last
/// death (2026-12-20) — not before, not while one animal lives, and not without animals.
#[tokio::test]
async fn customers_whose_animals_all_died_are_archived_after_the_delay() {
    let db = common::database().await;
    let pool = db.pool();

    // Both dead, the last one eight days ago: archived.
    let bereaved = common::seed_customer(&pool).await;
    died(&pool, common::seed_patient(&pool, bereaved).await, 20).await;
    died(&pool, common::seed_patient(&pool, bereaved).await, 8).await;
    // An animal never finished (a draft) does not keep its customer.
    let with_draft = common::seed_customer(&pool).await;
    died(&pool, common::seed_patient(&pool, with_draft).await, 30).await;
    sqlx::query("INSERT INTO patient (customer_id) VALUES ($1)")
        .bind(with_draft)
        .execute(&pool)
        .await
        .expect("draft animal");
    // The last death only six days ago: not yet.
    let recent = common::seed_customer(&pool).await;
    died(&pool, common::seed_patient(&pool, recent).await, 6).await;
    // One animal still alive — archived alive too, given away say: the customer stays.
    let one_alive = common::seed_customer(&pool).await;
    died(&pool, common::seed_patient(&pool, one_alive).await, 30).await;
    let given_away = common::seed_patient(&pool, one_alive).await;
    sqlx::query("UPDATE patient SET archived = true WHERE id = $1")
        .bind(given_away)
        .execute(&pool)
        .await
        .expect("archived alive");
    // No animals at all: nothing died.
    let without = common::seed_customer(&pool).await;

    assert_eq!(
        jobs::archive_bereaved_customers(&pool, 0)
            .await
            .expect("job"),
        0,
        "0 days archives nobody"
    );
    assert!(!customer_archived(&pool, bereaved).await);

    let archived = jobs::archive_bereaved_customers(&pool, 7)
        .await
        .expect("job");
    assert_eq!(archived, 2);
    assert!(customer_archived(&pool, bereaved).await);
    assert!(customer_archived(&pool, with_draft).await);
    assert!(!customer_archived(&pool, recent).await);
    assert!(!customer_archived(&pool, one_alive).await);
    assert!(!customer_archived(&pool, without).await);
    let marked: Option<chrono::NaiveDate> =
        sqlx::query_scalar("SELECT archived_for_death FROM customer WHERE id = $1")
            .bind(bereaved)
            .fetch_one(&pool)
            .await
            .expect("marker");
    assert_eq!(marked, Some(days_ago(8)), "the last death it acted on");

    assert_eq!(
        jobs::archive_bereaved_customers(&pool, 7)
            .await
            .expect("job"),
        0,
        "a second night changes nothing"
    );
}

/// The vet may take such a customer out of the archive again — a new animal is coming, say.
/// The job leaves them out, until another of their animals dies.
#[tokio::test]
async fn a_customer_taken_out_of_the_archive_stays_out_until_another_animal_dies() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;

    let customer = common::seed_customer(&pool).await;
    died(&pool, common::seed_patient(&pool, customer).await, 10).await;
    jobs::archive_bereaved_customers(&pool, 7)
        .await
        .expect("job");
    assert!(customer_archived(&pool, customer).await);

    let out = app
        .post_empty(&format!("/api/customers/{customer}/unarchive"))
        .await;
    assert_eq!(out.status, axum::http::StatusCode::OK);
    jobs::archive_bereaved_customers(&pool, 7)
        .await
        .expect("job");
    assert!(
        !customer_archived(&pool, customer).await,
        "the vet's decision stands"
    );

    // The new animal dies too.
    died(&pool, common::seed_patient(&pool, customer).await, 8).await;
    jobs::archive_bereaved_customers(&pool, 7)
        .await
        .expect("job");
    assert!(
        customer_archived(&pool, customer).await,
        "a later death archives again"
    );
}

/// A customer the vet took out of the archive by hand, before the job ever ran — the backlog
/// of old data — is left alone too.
#[tokio::test]
async fn a_customer_taken_out_of_the_archive_by_hand_is_left_alone() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;

    let customer = common::seed_customer(&pool).await;
    died(&pool, common::seed_patient(&pool, customer).await, 400).await;
    app.post_empty(&format!("/api/customers/{customer}/archive"))
        .await;
    app.post_empty(&format!("/api/customers/{customer}/unarchive"))
        .await;

    jobs::archive_bereaved_customers(&pool, 7)
        .await
        .expect("job");
    assert!(!customer_archived(&pool, customer).await);
}

/// Files whose row is gone are swept once they are a day old; everything else on the disk — a
/// fresh file, one with a row, something that is not an attachment — stays. And nothing at all
/// goes while the database knows no attachment.
#[tokio::test]
async fn files_without_a_row_are_swept() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let store = AttachmentStore::new(app.attachments.path());
    let put = |name: &str, old: bool| {
        let path = store.content_path(name);
        std::fs::create_dir_all(path.parent().expect("a shard")).expect("shard");
        std::fs::write(&path, b"x").expect("write");
        if old {
            let file = std::fs::File::options()
                .write(true)
                .open(&path)
                .expect("open");
            let then = std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 86_400);
            file.set_modified(then).expect("age");
        }
        path
    };
    let stray = put(&"ab".repeat(32), true);
    let fresh = put(&"cd".repeat(32), false);
    let other = put("ef-readme.txt", true);

    let sweep = || async { jobs::sweep_stray_files(&pool, &store).await.expect("sweep") };
    assert_eq!(sweep().await, 0, "an empty database is no reason to delete");
    assert!(stray.exists());

    let kept = app
        .post_multipart("/api/attachments", "logo.png", "image/png", &png(), &[])
        .await;
    let sha: String = sqlx::query_scalar("SELECT sha256 FROM attachment WHERE id = $1")
        .bind(kept.id())
        .fetch_one(&pool)
        .await
        .expect("sha");
    let known = put(&sha, true);
    assert_eq!(sweep().await, 1);
    assert!(!stray.exists());
    assert!(fresh.exists() && other.exists() && known.exists());
}

/// A draft customer nobody filled in, but with an appointment: it stays, and does not keep the
/// night's other drafts from being removed.
#[tokio::test]
async fn a_draft_customer_with_an_appointment_does_not_stop_the_cleanup() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let booked = app.post_empty("/api/customers").await.id();
    let empty = app.post_empty("/api/customers").await.id();
    let appointment_id = common::seed_appointment(&pool, chrono::Utc::now()).await;
    sqlx::query("UPDATE appointment SET customer_id = $2 WHERE id = $1")
        .bind(appointment_id)
        .bind(booked)
        .execute(&pool)
        .await
        .expect("booked");
    age(&pool, "customer", booked, 48).await;
    age(&pool, "customer", empty, 48).await;

    let removed = jobs::cleanup_abandoned_drafts(&pool)
        .await
        .expect("cleanup");
    assert_eq!(removed.customers, 1);
    assert!(exists(&pool, "customer", booked).await);
    assert!(!exists(&pool, "customer", empty).await);
}
