//! Appointments: draft rules, auto-save PATCH, duplication, delete guard (T030), and the one
//! treatment each of them has (migration 0022).

// Integration tests may panic on unexpected results — that is how a test reports failure.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
use crate::common;

use axum::http::StatusCode;
use chrono::{DateTime, Local, Utc};
use common::TestApp;
use serde_json::json;
use sqlx::PgPool;

#[tokio::test]
async fn a_new_appointment_starts_as_an_empty_draft() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool).await;

    let created = app.post("/api/appointments", json!({})).await;

    assert_eq!(created.status, StatusCode::OK);
    let body = created.json();
    assert_eq!(
        body["draft"], true,
        "auto-save needs a row before anything is typed"
    );
    assert_eq!(body["missing_fields"][0], "starts_at");
    assert!(body["starts_at"].is_null());
}

#[tokio::test]
async fn filling_the_time_completes_the_appointment() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool).await;
    let created = app.post("/api/appointments", json!({})).await;

    let patched = app
        .patch(
            &format!("/api/appointments/{}", created.id()),
            json!({ "starts_at": "2026-05-04T09:30:00Z", "note": "Hausbesuch" }),
        )
        .await
        .json();

    assert_eq!(
        patched["draft"], false,
        "the draft flag flips without a save action"
    );
    assert_eq!(patched["missing_fields"].as_array().map(Vec::len), Some(0));
    assert_eq!(patched["note"], "Hausbesuch");
}

#[tokio::test]
async fn clearing_the_time_of_a_complete_appointment_is_rejected() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let id = common::seed_appointment(&pool, Utc::now()).await;

    let response = app
        .patch(
            &format!("/api/appointments/{id}"),
            json!({ "starts_at": null }),
        )
        .await;

    assert_eq!(response.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(response.error_fields().contains(&"starts_at".to_owned()));

    // The last valid value is still stored.
    let unchanged = app.get(&format!("/api/appointments/{id}")).await.json();
    assert!(!unchanged["starts_at"].is_null());
}

#[tokio::test]
async fn the_note_can_be_cleared() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool).await;
    let created = app
        .post(
            "/api/appointments",
            json!({ "starts_at": "2026-05-04T09:30:00Z", "note": "x" }),
        )
        .await;

    let cleared = app
        .patch(
            &format!("/api/appointments/{}", created.id()),
            json!({ "note": null }),
        )
        .await
        .json();

    assert!(cleared["note"].is_null());
    assert_eq!(
        cleared["draft"], false,
        "an optional field never affects completeness"
    );
}

#[tokio::test]
async fn the_list_shows_newest_first_each_with_its_treatment() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let older = common::seed_appointment(
        &pool,
        "2026-05-01T09:00:00Z".parse::<DateTime<Utc>>().unwrap(),
    )
    .await;
    let newer = common::seed_appointment(
        &pool,
        "2026-05-04T09:00:00Z".parse::<DateTime<Utc>>().unwrap(),
    )
    .await;
    let customer_id = common::seed_customer(&pool).await;
    let patient_id = common::seed_patient(&pool, customer_id).await;
    let newer_treatment = common::seed_treatment(&pool, newer, patient_id).await;

    let list = app.get("/api/appointments").await.json();

    assert_eq!(list[0]["id"], newer);
    assert_eq!(list[0]["treatment_id"], newer_treatment);
    assert_eq!(list[1]["id"], older);
    assert!(
        list[1]["treatment_id"].as_i64().is_some(),
        "an appointment without animals has its treatment all the same"
    );
}

/// The customer page lists the customer's appointments: only theirs, newest first, and page by
/// page like every list.
#[tokio::test]
async fn the_list_can_be_limited_to_one_customer() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let customer_id = common::seed_customer(&pool).await;
    let patient_id = common::seed_patient(&pool, customer_id).await;
    let other_customer = common::seed_customer(&pool).await;
    let other_patient = common::seed_patient(&pool, other_customer).await;
    let mut theirs = Vec::new();
    for day in ["2026-05-01", "2026-05-03"] {
        let id = common::seed_appointment(
            &pool,
            format!("{day}T09:00:00Z").parse::<DateTime<Utc>>().unwrap(),
        )
        .await;
        common::seed_treatment(&pool, id, patient_id).await;
        theirs.push(id);
    }
    let elsewhere = common::seed_appointment(
        &pool,
        "2026-05-02T09:00:00Z".parse::<DateTime<Utc>>().unwrap(),
    )
    .await;
    common::seed_treatment(&pool, elsewhere, other_patient).await;

    let ids = |list: &serde_json::Value| -> Vec<i64> {
        list.as_array()
            .map(|rows| rows.iter().filter_map(|row| row["id"].as_i64()).collect())
            .unwrap_or_default()
    };
    let listed = app
        .get(&format!("/api/appointments?customer_id={customer_id}"))
        .await
        .json();
    assert_eq!(
        ids(&listed),
        vec![theirs[1], theirs[0]],
        "theirs, newest first"
    );

    let second_page = app
        .get(&format!(
            "/api/appointments?customer_id={customer_id}&limit=1&offset=1"
        ))
        .await
        .json();
    assert_eq!(ids(&second_page), vec![theirs[0]]);
}

#[tokio::test]
async fn the_list_marks_appointments_whose_work_nobody_billed() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let appointment_id = common::seed_appointment(
        &pool,
        "2026-05-04T09:00:00Z".parse::<DateTime<Utc>>().unwrap(),
    )
    .await;
    let customer_id = common::seed_customer(&pool).await;
    let patient_id = common::seed_patient(&pool, customer_id).await;
    let treatment_id = common::seed_treatment(&pool, appointment_id, patient_id).await;

    // A treatment without positions is nothing to bill, so it is nothing to mark.
    let list = app.get("/api/appointments").await.json();
    assert_eq!(list[0]["unbilled"], false);

    let service_id = common::seed_got_service(&pool).await;
    app.post(
        &format!("/api/treatments/{treatment_id}/items"),
        json!({ "kind": "service", "service_id": service_id, "quantity": "1" }),
    )
    .await;
    let list = app.get("/api/appointments").await.json();
    assert_eq!(list[0]["unbilled"], true);

    // The invoice is what clears it — writing one is enough, it need not be released.
    app.post(
        &format!("/api/treatments/{treatment_id}/invoice"),
        json!({}),
    )
    .await;
    let list = app.get("/api/appointments").await.json();
    assert_eq!(list[0]["unbilled"], false);
}

#[tokio::test]
async fn duplicating_moves_the_appointment_to_today_and_copies_its_treatments() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let source = common::seed_appointment(
        &pool,
        "2026-01-15T14:45:00Z".parse::<DateTime<Utc>>().unwrap(),
    )
    .await;
    let customer_id = common::seed_customer(&pool).await;
    let patient_id = common::seed_patient(&pool, customer_id).await;
    let treatment_id = common::seed_treatment(&pool, source, patient_id).await;
    let service_id = common::seed_got_service(&pool).await;
    app.post(
        &format!("/api/treatments/{treatment_id}/items"),
        json!({ "kind": "service", "service_id": service_id, "quantity": "1" }),
    )
    .await;

    let copy = app
        .post(
            &format!("/api/appointments/{source}/duplicate"),
            json!({ "price_mode": "verbatim" }),
        )
        .await;
    assert_eq!(
        copy.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&copy.body)
    );
    let copy = copy.json();

    assert_ne!(copy["id"], source);
    assert_ne!(
        copy["treatment_id"], treatment_id,
        "the copy has its own treatment"
    );
    assert_eq!(copy["draft"], false);

    let starts_at: DateTime<Utc> = copy["starts_at"]
        .as_str()
        .and_then(|value| value.parse().ok())
        .expect("the copy has a start time");
    assert_eq!(
        starts_at.with_timezone(&Local).date_naive(),
        Local::now().date_naive(),
        "the duplicate's date defaults to today"
    );

    let copied = app
        .get(&format!("/api/treatments/{}", copy["treatment_id"]))
        .await
        .json();
    let items = app
        .get(&format!("/api/treatments/{}/items", copy["treatment_id"]))
        .await
        .json();
    assert_eq!(items[0]["price_net"], "23.62", "prices are copied verbatim");
    assert_eq!(copied["patients"][0]["patient_id"], patient_id);
    assert_eq!(
        copied["patients"][0]["treatment_reason"],
        common::doc("Routinekontrolle"),
        "the animal's record is copied with its text, formatting and all"
    );
    assert_eq!(
        items[0]["patient_treatment_id"], copied["patients"][0]["id"],
        "the copied line belongs to the copy's own record for that animal, not the source's"
    );
    // The copy used to leave the customer behind; the keys skip NULLs, so that was accepted —
    // and gave a treatment that could never be billed.
    assert_eq!(
        copied["customer_id"], customer_id,
        "the customer comes along"
    );
    let invoice = app
        .post(
            &format!("/api/treatments/{}/invoice", copy["treatment_id"]),
            json!({}),
        )
        .await;
    assert_eq!(
        invoice.status,
        StatusCode::OK,
        "the copy can be billed: {}",
        String::from_utf8_lossy(&invoice.body)
    );
}

#[tokio::test]
async fn an_appointment_can_be_deleted_while_it_is_not_invoiced() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let id = common::seed_appointment(&pool, Utc::now()).await;

    assert_eq!(
        app.delete(&format!("/api/appointments/{id}")).await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        app.get(&format!("/api/appointments/{id}")).await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn creating_an_appointment_creates_its_one_treatment() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;

    let created = app.post("/api/appointments", json!({})).await.json();
    let treatment = app
        .get(&format!("/api/treatments/{}", created["treatment_id"]))
        .await
        .json();

    assert_eq!(treatment["appointment_id"], created["id"]);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM treatment WHERE appointment_id = $1")
        .bind(created["id"].as_i64())
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(count, 1);
}

/// A second invoice for the same visit is a second appointment; the database refuses a second
/// treatment from any code path.
#[tokio::test]
async fn a_second_treatment_on_one_appointment_is_impossible() {
    let db = common::database().await;
    let pool = db.pool();
    let id = common::seed_appointment(&pool, Utc::now()).await;

    let second = sqlx::query("INSERT INTO treatment (appointment_id) VALUES ($1)")
        .bind(id)
        .execute(&pool)
        .await;

    assert!(second.is_err(), "one treatment per appointment");
}

/// The customer can change until something is entered on the treatment. Its animals are only
/// the default until then — the customer's only one is attached by itself — so they go with
/// the change rather than locking a visit to a customer picked by mistake.
#[tokio::test]
async fn the_customer_can_change_until_something_is_entered() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let first = common::seed_customer(&pool).await;
    let second = common::seed_customer(&pool).await;
    common::seed_patient(&pool, first).await;
    let second_animal = common::seed_patient(&pool, second).await;
    let appointment = app
        .post(
            "/api/appointments",
            json!({ "starts_at": "2026-05-04T09:30:00Z" }),
        )
        .await
        .json();
    let uri = format!("/api/appointments/{}", appointment["id"]);
    let treatment_uri = format!("/api/treatments/{}", appointment["treatment_id"]);

    app.patch(&uri, json!({ "customer_id": first })).await;
    assert_eq!(app.get(&treatment_uri).await.json()["customer_id"], first);

    // The first customer's only animal came along by itself, and goes with the change.
    let moved = app.patch(&uri, json!({ "customer_id": second })).await;
    assert_eq!(moved.status, StatusCode::OK);
    let treatment = app.get(&treatment_uri).await.json();
    assert_eq!(treatment["customer_id"], second);
    assert_eq!(treatment["patients"].as_array().map(Vec::len), Some(1));
    assert_eq!(treatment["patients"][0]["patient_id"], second_animal);

    // A line is something entered: from here on the visit is this customer's.
    let service_id = common::seed_got_service(&pool).await;
    app.post(
        &format!("{treatment_uri}/items"),
        json!({ "kind": "service", "service_id": service_id, "quantity": "1" }),
    )
    .await;
    let locked = app.patch(&uri, json!({ "customer_id": first })).await;
    assert_eq!(locked.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(locked.error_fields().contains(&"customer_id".to_owned()));
    let cleared = app.patch(&uri, json!({ "customer_id": null })).await;
    assert_eq!(cleared.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(app.get(&uri).await.json()["customer_id"], second);
}

/// issues.md, 2026-10-17: with one animal there is nothing to choose. It is attached as soon as
/// the customer is, and it stays — removing it is refused.
#[tokio::test]
async fn a_customers_only_animal_is_attached_and_stays() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let customer_id = common::seed_customer(&pool).await;
    let animal = common::seed_patient(&pool, customer_id).await;

    // Chosen on creation …
    let created = app
        .post(
            "/api/appointments",
            json!({ "starts_at": "2026-05-04T09:30:00Z", "customer_id": customer_id }),
        )
        .await
        .json();
    let treatment = app
        .get(&format!("/api/treatments/{}", created["treatment_id"]))
        .await
        .json();
    assert_eq!(treatment["patients"][0]["patient_id"], animal);

    // … or later, by the customer picker.
    let later = app
        .post(
            "/api/appointments",
            json!({ "starts_at": "2026-05-04T10:30:00Z" }),
        )
        .await
        .json();
    app.patch(
        &format!("/api/appointments/{}", later["id"]),
        json!({ "customer_id": customer_id }),
    )
    .await;
    let treatment_uri = format!("/api/treatments/{}", later["treatment_id"]);
    let treatment = app.get(&treatment_uri).await.json();
    assert_eq!(treatment["patients"].as_array().map(Vec::len), Some(1));
    assert_eq!(treatment["patients"][0]["patient_id"], animal);

    let removal = app
        .delete(&format!("{treatment_uri}/patients/{animal}"))
        .await;
    assert_eq!(removal.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(removal.error_fields().contains(&"patient_id".to_owned()));
    // Asking again for the same customer changes nothing, and attaches nothing twice.
    app.patch(
        &format!("/api/appointments/{}", later["id"]),
        json!({ "customer_id": customer_id }),
    )
    .await;
    let treatment = app.get(&treatment_uri).await.json();
    assert_eq!(treatment["patients"].as_array().map(Vec::len), Some(1));
}

/// An animal entered after its visit was made — a customer made from the appointment, whose
/// first animal is entered on their page — goes onto the visits still waiting for one as soon
/// as it is complete, as if it had been there when the customer was picked. Where there are two
/// or more animals the vet chooses.
#[tokio::test]
async fn an_animal_completed_later_goes_onto_the_visits_waiting_for_one() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let customer_id = common::seed_customer(&pool).await;
    let animals_on = |treatment_id: serde_json::Value| {
        let app = &app;
        async move {
            app.get(&format!("/api/treatments/{treatment_id}"))
                .await
                .json()["patients"]
                .as_array()
                .map(|patients| {
                    patients
                        .iter()
                        .map(|patient| patient["patient_id"].clone())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        }
    };

    // A visit parked for a customer without any animal yet.
    let parked = app
        .post(
            "/api/appointments",
            json!({ "starts_at": "2026-05-04T09:30:00Z", "customer_id": customer_id }),
        )
        .await
        .json();
    assert!(animals_on(parked["treatment_id"].clone()).await.is_empty());

    // Still a draft, the animal goes nowhere …
    let bello = app
        .post("/api/patients", json!({ "customer_id": customer_id }))
        .await
        .id();
    app.patch(
        &format!("/api/patients/{bello}"),
        json!({ "name": "Bello", "species": "Hund" }),
    )
    .await;
    assert!(animals_on(parked["treatment_id"].clone()).await.is_empty());

    // … complete, it is on the parked visit.
    let completed = app
        .patch(&format!("/api/patients/{bello}"), json!({ "sex": "male" }))
        .await;
    assert_eq!(completed.status, StatusCode::OK);
    assert_eq!(
        animals_on(parked["treatment_id"].clone()).await,
        vec![json!(bello)]
    );

    // A second animal is not added by itself: with two there is a choice.
    let wuffi = app
        .post("/api/patients", json!({ "customer_id": customer_id }))
        .await
        .id();
    app.patch(
        &format!("/api/patients/{wuffi}"),
        json!({ "name": "Wuffi", "species": "Hund", "sex": "female" }),
    )
    .await;
    assert_eq!(
        animals_on(parked["treatment_id"].clone()).await,
        vec![json!(bello)]
    );

    // Nor onto a visit of a customer who has animals to choose from already.
    let family = common::seed_customer(&pool).await;
    common::seed_patient(&pool, family).await;
    common::seed_patient(&pool, family).await;
    let waiting = app
        .post(
            "/api/appointments",
            json!({ "starts_at": "2026-05-05T09:30:00Z", "customer_id": family }),
        )
        .await
        .json();
    let third = app
        .post("/api/patients", json!({ "customer_id": family }))
        .await
        .id();
    app.patch(
        &format!("/api/patients/{third}"),
        json!({ "name": "Mieze", "species": "Katze", "sex": "female" }),
    )
    .await;
    assert!(animals_on(waiting["treatment_id"].clone()).await.is_empty());
}

/// With two animals the vet chooses: none is attached, and either can come off again.
#[tokio::test]
async fn with_two_animals_nothing_is_preselected() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let customer_id = common::seed_customer(&pool).await;
    let bello = common::seed_patient(&pool, customer_id).await;
    let minka = common::seed_patient(&pool, customer_id).await;
    let created = app
        .post(
            "/api/appointments",
            json!({ "starts_at": "2026-05-04T09:30:00Z", "customer_id": customer_id }),
        )
        .await
        .json();
    let treatment_uri = format!("/api/treatments/{}", created["treatment_id"]);
    assert_eq!(
        app.get(&treatment_uri).await.json()["patients"]
            .as_array()
            .map(Vec::len),
        Some(0)
    );

    for animal in [bello, minka] {
        app.post(
            &format!("{treatment_uri}/patients"),
            json!({ "patient_id": animal }),
        )
        .await;
    }
    let removal = app
        .delete(&format!("{treatment_uri}/patients/{bello}"))
        .await;
    assert_eq!(removal.status, StatusCode::OK);
}

/// "Only animal" counts the animals that can still come: an archived or deceased one is not a
/// choice, so a customer with one living and one deceased animal has one — and one whose only
/// animal is archived has none to attach.
#[tokio::test]
async fn deceased_and_archived_animals_are_no_choice() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let customer_id = common::seed_customer(&pool).await;
    let living = common::seed_patient(&pool, customer_id).await;
    let deceased = common::seed_patient(&pool, customer_id).await;
    sqlx::query("UPDATE patient SET date_of_death = '2026-01-10', archived = true WHERE id = $1")
        .bind(deceased)
        .execute(&pool)
        .await
        .expect("deceased");
    let created = app
        .post(
            "/api/appointments",
            json!({ "starts_at": "2026-05-04T09:30:00Z", "customer_id": customer_id }),
        )
        .await
        .json();
    let treatment = app
        .get(&format!("/api/treatments/{}", created["treatment_id"]))
        .await
        .json();
    assert_eq!(treatment["patients"].as_array().map(Vec::len), Some(1));
    assert_eq!(treatment["patients"][0]["patient_id"], living);

    let other = common::seed_customer(&pool).await;
    let archived = common::seed_patient(&pool, other).await;
    sqlx::query("UPDATE patient SET archived = true WHERE id = $1")
        .bind(archived)
        .execute(&pool)
        .await
        .expect("archived");
    let created = app
        .post(
            "/api/appointments",
            json!({ "starts_at": "2026-05-04T10:30:00Z", "customer_id": other }),
        )
        .await
        .json();
    let treatment = app
        .get(&format!("/api/treatments/{}", created["treatment_id"]))
        .await
        .json();
    assert_eq!(treatment["patients"].as_array().map(Vec::len), Some(0));
}

/// Migration 0022 on data written under the old rule: an appointment with two treatments is
/// split in two, one without a treatment gets its empty one, and moving an invoiced treatment
/// does not make its invoice PDF look stale.
#[sqlx::test(migrations = false)]
async fn the_migration_splits_and_backfills(pool: PgPool) {
    let migrator = sqlx::migrate!("./migrations");
    migrator
        .run_to(21, &pool)
        .await
        .expect("migrate up to the rule");

    let customer_id = common::seed_customer(&pool).await;
    let shared: i64 = sqlx::query_scalar(
        "INSERT INTO appointment (starts_at, note, customer_id, draft)
         VALUES ('2026-03-02T10:00:00Z', 'Zwei Hunde', $1, false) RETURNING id",
    )
    .bind(customer_id)
    .fetch_one(&pool)
    .await
    .expect("appointment");
    let mut treatments = Vec::new();
    for _ in 0..2 {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO treatment (appointment_id, customer_id, updated_at)
             VALUES ($1, $2, '2026-03-02T11:00:00Z') RETURNING id",
        )
        .bind(shared)
        .bind(customer_id)
        .fetch_one(&pool)
        .await
        .expect("treatment");
        treatments.push(id);
    }
    let empty: i64 = sqlx::query_scalar(
        "INSERT INTO appointment (starts_at, draft) VALUES ('2026-03-03T10:00:00Z', false)
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("appointment without treatment");

    migrator.run_to(22, &pool).await.expect("apply 0022");

    let homes: Vec<(i64, Option<String>, Option<i64>)> = sqlx::query_as(
        "SELECT appointment.id, appointment.note, appointment.customer_id
           FROM treatment JOIN appointment ON appointment.id = treatment.appointment_id
          WHERE treatment.id = ANY($1) ORDER BY treatment.id",
    )
    .bind(&treatments)
    .fetch_all(&pool)
    .await
    .expect("where the treatments are now");
    assert_eq!(homes[0].0, shared, "the oldest treatment stays");
    assert_ne!(
        homes[1].0, shared,
        "the second moves to a copy of the appointment"
    );
    assert_eq!(homes[1].1.as_deref(), Some("Zwei Hunde"));
    assert_eq!(homes[1].2, Some(customer_id));

    let untouched: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM treatment
          WHERE id = ANY($1) AND updated_at = '2026-03-02T11:00:00Z'",
    )
    .bind(&treatments)
    .fetch_one(&pool)
    .await
    .expect("timestamps");
    assert_eq!(untouched, 2, "moving a treatment is not editing it");

    let backfilled: i64 =
        sqlx::query_scalar("SELECT count(*) FROM treatment WHERE appointment_id = $1")
            .bind(empty)
            .fetch_one(&pool)
            .await
            .expect("count");
    assert_eq!(backfilled, 1, "every appointment has its treatment");
}

/// The list says whose visit it is and which animals came (issues.md, 2026-10-17), and can be
/// searched by both — the note is no longer a column.
#[tokio::test]
async fn the_list_names_customer_and_animals_and_finds_them() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let appointment = common::seed_appointment(&pool, Utc::now()).await;
    let customer_id = common::seed_customer(&pool).await;
    let bello = common::seed_patient(&pool, customer_id).await;
    let minka = common::seed_patient(&pool, customer_id).await;
    sqlx::query("UPDATE patient SET name = 'Minka' WHERE id = $1")
        .bind(minka)
        .execute(&pool)
        .await
        .expect("rename");
    common::seed_treatment(&pool, appointment, bello).await;
    common::seed_treatment(&pool, appointment, minka).await;
    common::seed_appointment(&pool, Utc::now()).await;

    let list = app.get("/api/appointments").await.json();
    let row = list
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["id"] == appointment))
        .expect("the appointment is listed");
    assert_eq!(row["customer_name"], "Erika Mustermann");
    assert_eq!(row["patient_names"], json!(["Bello", "Minka"]));

    for term in ["minka", "Musterm"] {
        let found = app.get(&format!("/api/appointments?q={term}")).await.json();
        assert_eq!(
            found.as_array().map(Vec::len),
            Some(1),
            "searching {term:?} finds the one appointment"
        );
        assert_eq!(found[0]["id"], appointment);
    }
}

/// "Anstehend" and "Vergangen": from the start of today on, earliest first with the undated
/// drafts at the top; before today, latest first. The search works within each.
#[tokio::test]
async fn the_list_splits_upcoming_from_past() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let create = |starts_at: Option<DateTime<Utc>>, note: &str| {
        let body = json!({ "starts_at": starts_at, "note": note });
        let app = &app;
        async move {
            app.post("/api/appointments", body).await.json()["id"]
                .as_i64()
                .expect("an appointment")
        }
    };
    let day = chrono::TimeDelta::days(1);
    // Noon today, in the server's own day: today whether it is ahead or already gone.
    let today_noon = Local::now()
        .date_naive()
        .and_hms_opt(12, 0, 0)
        .and_then(|noon| noon.and_local_timezone(Local).earliest())
        .expect("noon today")
        .with_timezone(&Utc);

    let long_ago = create(Some(today_noon - day * 10), "Kontrolle").await;
    let yesterday = create(Some(today_noon - day), "Impfung").await;
    let today = create(Some(today_noon), "Impfung").await;
    let tomorrow = create(Some(today_noon + day), "Impfung").await;
    let next_week = create(Some(today_noon + day * 7), "Kontrolle").await;
    let undated = create(None, "Rückruf").await;

    let ids = |uri: &'static str| {
        let app = &app;
        async move {
            app.get(uri)
                .await
                .json()
                .as_array()
                .expect("a list")
                .iter()
                .map(|row| row["id"].as_i64().expect("an id"))
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(
        ids("/api/appointments?when=upcoming").await,
        [undated, today, tomorrow, next_week]
    );
    assert_eq!(
        ids("/api/appointments?when=past").await,
        [yesterday, long_ago]
    );
    assert_eq!(
        ids("/api/appointments?when=upcoming&q=Kontrolle").await,
        [next_week]
    );
    assert_eq!(
        ids("/api/appointments?when=past&q=Kontrolle").await,
        [long_ago]
    );
    // Without a side, everything, newest first — what the customer page reads.
    assert_eq!(
        ids("/api/appointments").await,
        [undated, next_week, tomorrow, today, yesterday, long_ago]
    );
    // Today alone — the dashboard's day: no undated draft, nothing from either side of it.
    let early = create(Some(today_noon - chrono::TimeDelta::hours(3)), "Früh").await;
    assert_eq!(
        ids("/api/appointments?when=today").await,
        [early, today],
        "earliest first"
    );
}

/// From the customer's page or an animal's: the appointment is the customer's, and an animal
/// named is the one on it — the only one, even when the customer has more. Without one, a
/// customer's only animal comes along as before.
#[tokio::test]
async fn an_appointment_is_made_for_a_customer_or_one_of_their_animals() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let customer_id = common::seed_customer(&pool).await;
    let bello = common::seed_patient(&pool, customer_id).await;
    let minka = common::seed_patient(&pool, customer_id).await;
    sqlx::query("UPDATE patient SET name = 'Minka' WHERE id = $1")
        .bind(minka)
        .execute(&pool)
        .await
        .expect("a second name");

    // For Minka alone, the customer read from her.
    let for_minka = app
        .post("/api/appointments", json!({ "patient_id": minka }))
        .await;
    assert_eq!(for_minka.status, StatusCode::OK);
    let for_minka = for_minka.json();
    assert_eq!(for_minka["customer_id"], customer_id);
    assert_eq!(for_minka["patient_names"], json!(["Minka"]));
    assert_eq!(for_minka["draft"], true, "the time is still to be chosen");

    // For the customer: two animals, so none is chosen for the vet.
    let for_customer = app
        .post("/api/appointments", json!({ "customer_id": customer_id }))
        .await
        .json();
    assert_eq!(for_customer["patient_names"], json!([]));

    // Another customer's animal is refused, and nothing is left behind.
    let other_customer = common::seed_customer(&pool).await;
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM appointment")
        .fetch_one(&pool)
        .await
        .expect("count");
    let refused = app
        .post(
            "/api/appointments",
            json!({ "customer_id": other_customer, "patient_id": bello }),
        )
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        refused.json()["errors"][0]["message"],
        "treatment.patientOtherCustomer"
    );
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM appointment")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(after, before);

    // A customer with one animal: that animal, as before.
    let single = common::seed_customer(&pool).await;
    common::seed_patient(&pool, single).await;
    let for_single = app
        .post("/api/appointments", json!({ "customer_id": single }))
        .await
        .json();
    assert_eq!(for_single["patient_names"], json!(["Bello"]));
}

/// The list says where each visit goes — the customer's home address — so the upcoming
/// appointments can be driven to from the list; one without a customer has none.
#[tokio::test]
async fn an_appointment_carries_the_address_it_goes_to() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let customer_id = common::seed_customer(&pool).await;
    let visit = app
        .post(
            "/api/appointments",
            json!({ "customer_id": customer_id, "starts_at": "2099-05-04T09:30:00Z" }),
        )
        .await
        .id();
    let nobody = app
        .post(
            "/api/appointments",
            json!({ "starts_at": "2099-05-04T11:00:00Z" }),
        )
        .await
        .id();

    let address = json!({
        "street": "Musterweg 5", "zip": "12345", "city": "Musterstadt", "country": null,
        "note": null
    });
    let detail = app.get(&format!("/api/appointments/{visit}")).await.json();
    assert_eq!(detail["address"], address);

    let list = app
        .get(&format!(
            "/api/appointments?when=upcoming&customer_id={customer_id}"
        ))
        .await
        .json();
    assert_eq!(list[0]["address"], address);

    let without = app.get(&format!("/api/appointments/{nobody}")).await.json();
    assert_eq!(without["address"], serde_json::Value::Null);
}
