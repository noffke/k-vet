//! A cancelled invoice that had gone out by e-mail reaches the customer once more, stamped
//! "Storniert" (migration 0055, 2026-12-20): with the invoice that corrects it — which names it —
//! or, when nothing replaces it, in a Storno mail of its own. The stamped copy is made once and
//! kept, so what is downloaded, what is mailed and what is looked at later are one file.

// Integration tests may panic on unexpected results — that is how a test reports failure.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
use crate::common;

use axum::http::{StatusCode, header};
use base64::Engine as _;
use chrono::Utc;
use common::{MailServer, TestApp};
use k_vet_backend::domain::files::AttachmentStore;
use k_vet_backend::jobs::{self, MailRun};
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, PgPool};

const RECIPIENT: &str = "kundin@example.com";

/// A treatment with one position; its invoice is written by `write`.
async fn treatment(app: &TestApp, pool: &PgPool) -> i64 {
    let customer_id = common::seed_customer(pool).await;
    let patient_id = common::seed_patient(pool, customer_id).await;
    let appointment_id = common::seed_appointment(pool, Utc::now()).await;
    let treatment_id = common::seed_treatment(pool, appointment_id, patient_id).await;
    let service_id = common::seed_got_service(pool).await;
    app.post(
        &format!("/api/treatments/{treatment_id}/items"),
        json!({ "kind": "service", "service_id": service_id, "quantity": "1" }),
    )
    .await;
    treatment_id
}

/// Writes the treatment's invoice — or, when one is released, cancels it and writes the
/// correction.
async fn write(app: &TestApp, treatment_id: i64) -> Value {
    let written = app
        .post(
            &format!("/api/treatments/{treatment_id}/invoice"),
            json!({}),
        )
        .await;
    assert_eq!(written.status, StatusCode::OK);
    written.json()
}

async fn release(app: &TestApp, invoice_id: i64, with_replaced: bool) {
    let released = app
        .post(
            &format!("/api/invoices/{invoice_id}/accept"),
            json!({
                "recipient_emails": [RECIPIENT],
                "send_at": Utc::now(),
                "template": "Standard",
                "with_replaced": with_replaced,
            }),
        )
        .await;
    assert_eq!(released.status, StatusCode::OK);
}

async fn invoice(app: &TestApp, invoice_id: i64) -> Value {
    app.get(&format!("/api/invoices/{invoice_id}")).await.json()
}

async fn run(app: &TestApp) -> MailRun {
    jobs::send_queued_mail(&app.state)
        .await
        .expect("the queue runs")
}

fn id(value: &Value) -> i64 {
    value["id"].as_i64().expect("an id")
}

/// An invoice released and e-mailed — what the customer holds.
async fn mailed_invoice(app: &TestApp, pool: &PgPool) -> (i64, Value) {
    let treatment_id = treatment(app, pool).await;
    let written = write(app, treatment_id).await;
    release(app, id(&written), false).await;
    assert_eq!(run(app).await.sent, 1);
    (treatment_id, invoice(app, id(&written)).await)
}

async fn stamped_attachment(pool: &PgPool, invoice_id: i64) -> Option<i64> {
    sqlx::query_scalar("SELECT cancelled_pdf_attachment_id FROM invoice WHERE id = $1")
        .bind(invoice_id)
        .fetch_one(pool)
        .await
        .expect("invoice")
}

async fn attachment_bytes(app: &TestApp, pool: &PgPool, attachment_id: i64) -> Vec<u8> {
    let sha256: String = sqlx::query_scalar("SELECT sha256 FROM attachment WHERE id = $1")
        .bind(attachment_id)
        .fetch_one(pool)
        .await
        .expect("attachment");
    std::fs::read(app.state.files.content_path(&sha256)).expect("the stored file")
}

async fn count(pool: &PgPool, sql: &'static str) -> i64 {
    sqlx::query_scalar(AssertSqlSafe(sql))
        .fetch_one(pool)
        .await
        .expect("count")
}

/// What the mail server took, one string per message, its lines unfolded so base64 can be
/// searched for.
fn unfolded(mail: &MailServer) -> Vec<String> {
    mail.messages
        .lock()
        .expect("messages")
        .iter()
        .map(|raw| raw.split(['\r', '\n']).collect())
        .collect()
}

/// Updating a released invoice cancels it and writes its correction, which names it; the
/// cancelled one is stamped at once and kept. Releasing the correction with the "Storniert" copy
/// sends both in one mail and records the Storno on the cancelled invoice.
#[tokio::test]
async fn a_correction_names_the_invoice_it_replaces_and_carries_its_storno() {
    let db = common::database().await;
    let pool = db.pool();
    let mail = MailServer::start();
    let app = TestApp::with_config(pool.clone(), |config| config.mail.smtp_port = mail.port).await;
    let (treatment_id, old) = mailed_invoice(&app, &pool).await;
    let old_id = id(&old);
    let old_number = old["invoice_number"].as_str().expect("number").to_owned();

    let correction = write(&app, treatment_id).await;
    let new_id = id(&correction);
    assert_ne!(new_id, old_id);
    assert_eq!(correction["replaces"]["id"], json!(old_id));
    assert_eq!(correction["replaces"]["invoice_number"], json!(old_number));
    assert!(
        correction["replaces"]["ts_sent_email"].is_string(),
        "the customer has the old one"
    );
    assert!(correction["replaces"]["ts_cancellation_sent_email"].is_null());
    let old = invoice(&app, old_id).await;
    assert_eq!(old["status"], json!("cancelled"));
    assert_eq!(old["replaced_by_id"], json!(new_id));
    assert!(
        stamped_attachment(&pool, old_id).await.is_some(),
        "the cancellation stamps the old PDF right away"
    );

    // Writing the correction again keeps its number and its link.
    let again = write(&app, treatment_id).await;
    assert_eq!(id(&again), new_id);
    assert_eq!(again["replaces"]["id"], json!(old_id));

    release(&app, new_id, true).await;
    assert_eq!(
        invoice(&app, new_id).await["email_queue"]["with_replaced"],
        json!(true)
    );
    assert_eq!(run(&app).await.sent, 1);

    let messages = unfolded(&mail);
    assert_eq!(messages.len(), 2, "the first invoice, then the correction");
    let raw = &messages[1];
    let new_number = correction["invoice_number"].as_str().expect("number");
    assert!(raw.contains(&format!("Rechnung-{new_number}.pdf")), "{raw}");
    assert!(
        raw.contains(&format!("Rechnung-{old_number}-storniert.pdf")),
        "the old one, stamped, goes with it"
    );
    assert!(
        raw.contains(&format!("ersetzt die Rechnung {old_number}")),
        "the default text says what it replaces"
    );
    let stamped = attachment_bytes(
        &app,
        &pool,
        stamped_attachment(&pool, old_id).await.unwrap(),
    )
    .await;
    assert!(
        raw.contains(&base64::engine::general_purpose::STANDARD.encode(&stamped)),
        "the stored copy, byte for byte"
    );

    let old = invoice(&app, old_id).await;
    assert!(old["ts_cancellation_sent_email"].is_string());
    assert_eq!(old["cancellation_sent_to"], json!([RECIPIENT]));
    assert_eq!(
        invoice(&app, new_id).await["replaces"]["ts_cancellation_sent_email"],
        old["ts_cancellation_sent_email"]
    );
}

/// A correction that is itself cancelled before it went out corrects nothing: the next invoice
/// replaces the one the customer actually has.
#[tokio::test]
async fn a_correction_cancelled_before_it_went_out_passes_the_link_on() {
    let db = common::database().await;
    let pool = db.pool();
    let mail = MailServer::start();
    let app = TestApp::with_config(pool.clone(), |config| config.mail.smtp_port = mail.port).await;
    let (treatment_id, old) = mailed_invoice(&app, &pool).await;

    let correction = write(&app, treatment_id).await;
    let cancelled = app
        .post(
            &format!("/api/invoices/{}/cancel", id(&correction)),
            json!({}),
        )
        .await;
    assert_eq!(cancelled.status, StatusCode::OK);
    assert!(cancelled.json()["replaces"].is_null());

    let next = write(&app, treatment_id).await;
    assert_eq!(next["replaces"]["id"], json!(id(&old)));
}

/// An invoice that replaces none sends no Storno, whatever the form asked.
#[tokio::test]
async fn with_replaced_means_nothing_without_a_replaced_invoice() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let treatment_id = treatment(&app, &pool).await;
    let written = write(&app, treatment_id).await;
    assert!(written["replaces"].is_null());
    release(&app, id(&written), true).await;
    assert_eq!(
        invoice(&app, id(&written)).await["email_queue"]["with_replaced"],
        json!(false)
    );
}

/// The "Storniert" copy is made once — by the cancellation — and served from then on, by name;
/// the original stays available. An invoice cancelled before the copy existed gets one on its
/// first download, and the monthly sweep leaves it alone.
#[tokio::test]
async fn the_stamped_copy_is_made_once_and_kept() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let treatment_id = treatment(&app, &pool).await;
    let written = write(&app, treatment_id).await;
    let invoice_id = id(&written);
    let number = written["invoice_number"]
        .as_str()
        .expect("number")
        .to_owned();
    let original_id: i64 = written["pdf_attachment_id"].as_i64().expect("a PDF");
    let original = attachment_bytes(&app, &pool, original_id).await;

    let cancelled = app
        .post(&format!("/api/invoices/{invoice_id}/cancel"), json!({}))
        .await;
    assert_eq!(cancelled.status, StatusCode::OK);
    let stamped_id = stamped_attachment(&pool, invoice_id)
        .await
        .expect("stamped on cancelling");
    let stamped = attachment_bytes(&app, &pool, stamped_id).await;
    assert!(stamped.starts_with(b"%PDF-"));
    assert_ne!(stamped, original);
    let attachments = count(&pool, "SELECT count(*) FROM attachment").await;

    let served = app.get(&format!("/api/invoices/{invoice_id}/pdf")).await;
    assert_eq!(served.status, StatusCode::OK);
    assert_eq!(served.body, stamped, "the stored copy, not a new one");
    assert!(
        served
            .header(header::CONTENT_DISPOSITION)
            .expect("a name")
            .contains(&format!("Rechnung-{number}-storniert.pdf"))
    );
    app.get(&format!("/api/invoices/{invoice_id}/pdf")).await;
    assert_eq!(
        count(&pool, "SELECT count(*) FROM attachment").await,
        attachments,
        "a second download makes nothing new"
    );
    let first = app
        .get(&format!("/api/invoices/{invoice_id}/pdf?original=true"))
        .await;
    assert_eq!(first.body, original);

    // The monthly sweep keeps it, however old.
    sqlx::query("UPDATE attachment SET created_at = now() - interval '400 days' WHERE id = $1")
        .bind(stamped_id)
        .execute(&pool)
        .await
        .expect("age");
    let store = AttachmentStore::new(app.attachments.path());
    jobs::sweep_orphan_attachments(&pool, &store)
        .await
        .expect("sweep");
    assert_eq!(
        stamped_attachment(&pool, invoice_id).await,
        Some(stamped_id)
    );

    // As if cancelled before this release: the first download makes and keeps it.
    sqlx::query("UPDATE invoice SET cancelled_pdf_attachment_id = NULL WHERE id = $1")
        .bind(invoice_id)
        .execute(&pool)
        .await
        .expect("forget");
    let served = app.get(&format!("/api/invoices/{invoice_id}/pdf")).await;
    assert_eq!(served.status, StatusCode::OK);
    let remade = stamped_attachment(&pool, invoice_id)
        .await
        .expect("made on first use");
    assert_eq!(served.body, attachment_bytes(&app, &pool, remade).await);
}

/// A Storno with nothing to replace it goes out in a mail of its own — the stored "Storniert"
/// copy with the Storno template — and is recorded on the cancelled invoice, which stays
/// cancelled.
#[tokio::test]
async fn a_storno_goes_out_on_its_own_when_nothing_replaces_it() {
    let db = common::database().await;
    let pool = db.pool();
    let mail = MailServer::start();
    let app = TestApp::with_config(pool.clone(), |config| config.mail.smtp_port = mail.port).await;
    let (_, sent) = mailed_invoice(&app, &pool).await;
    let invoice_id = id(&sent);
    let number = sent["invoice_number"].as_str().expect("number").to_owned();
    app.post(&format!("/api/invoices/{invoice_id}/cancel"), json!({}))
        .await;

    let nobody = app
        .post(
            &format!("/api/invoices/{invoice_id}/send-cancellation"),
            json!({ "recipient_emails": [], "send_at": Utc::now() }),
        )
        .await;
    assert_eq!(nobody.status, StatusCode::UNPROCESSABLE_ENTITY);

    let queued = app
        .post(
            &format!("/api/invoices/{invoice_id}/send-cancellation"),
            json!({ "recipient_emails": [RECIPIENT], "send_at": Utc::now() }),
        )
        .await;
    assert_eq!(queued.status, StatusCode::OK);
    assert_eq!(queued.json()["email_queue"]["kind"], json!("cancellation"));

    assert_eq!(run(&app).await.sent, 1);
    let messages = unfolded(&mail);
    let raw = messages.last().expect("the Storno");
    assert!(raw.contains(common::CANCELLATION_SUBJECT_START), "{raw}");
    assert!(raw.contains(&format!("die Rechnung {number} ist storniert")));
    assert!(raw.contains(&format!("Rechnung-{number}-storniert.pdf")));
    assert!(
        !raw.contains(&format!("Rechnung-{number}.pdf")),
        "only the stamped copy"
    );
    let stamped = attachment_bytes(
        &app,
        &pool,
        stamped_attachment(&pool, invoice_id)
            .await
            .expect("stamped"),
    )
    .await;
    assert!(raw.contains(&base64::engine::general_purpose::STANDARD.encode(&stamped)));

    let after = invoice(&app, invoice_id).await;
    assert_eq!(after["status"], json!("cancelled"));
    assert_eq!(after["ts_sent_email"], sent["ts_sent_email"]);
    assert!(after["ts_cancellation_sent_email"].is_string());
    assert_eq!(after["cancellation_sent_to"], json!([RECIPIENT]));
    assert!(after["email_queue"].is_null());
}

/// Only a cancelled invoice the customer got by e-mail, and that nothing replaces, has a Storno
/// to send; and only with the Storno template in place.
#[tokio::test]
async fn a_storno_is_refused_where_there_is_nothing_to_withdraw() {
    let db = common::database().await;
    let pool = db.pool();
    let mail = MailServer::start();
    let app = TestApp::with_config(pool.clone(), |config| config.mail.smtp_port = mail.port).await;
    let storno = |invoice_id: i64| {
        let app = &app;
        async move {
            app.post(
                &format!("/api/invoices/{invoice_id}/send-cancellation"),
                json!({ "recipient_emails": [RECIPIENT], "send_at": Utc::now() }),
            )
            .await
            .status
        }
    };

    // Live, not cancelled.
    let (treatment_id, sent) = mailed_invoice(&app, &pool).await;
    assert_eq!(storno(id(&sent)).await, StatusCode::CONFLICT);
    // Replaced: its Storno goes with the correction.
    write(&app, treatment_id).await;
    assert_eq!(storno(id(&sent)).await, StatusCode::CONFLICT);
    // Never e-mailed.
    let other = treatment(&app, &pool).await;
    let written = write(&app, other).await;
    app.post(&format!("/api/invoices/{}/cancel", id(&written)), json!({}))
        .await;
    assert_eq!(storno(id(&written)).await, StatusCode::CONFLICT);
}

/// The Storno template is the practice's own file; while it is missing, nothing is queued and the
/// form is told why.
#[tokio::test]
async fn a_storno_without_its_template_is_refused() {
    let db = common::database().await;
    let pool = db.pool();
    let mail = MailServer::start();
    let app = TestApp::with_config(pool.clone(), |config| {
        config.mail.smtp_port = mail.port;
        config.invoice.cancellation_email.file = "fehlt.txt".to_owned();
    })
    .await;
    let template = app.get("/api/email-templates/cancellation").await.json();
    assert_eq!(template["available"], json!(false));

    let (_, sent) = mailed_invoice(&app, &pool).await;
    app.post(&format!("/api/invoices/{}/cancel", id(&sent)), json!({}))
        .await;
    let refused = app
        .post(
            &format!("/api/invoices/{}/send-cancellation", id(&sent)),
            json!({ "recipient_emails": [RECIPIENT], "send_at": Utc::now() }),
        )
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        refused
            .json()
            .to_string()
            .contains("invoice.templateMissing"),
        "{:?}",
        refused.json()
    );
    assert_eq!(count(&pool, "SELECT count(*) FROM mail_queue").await, 0);
}
