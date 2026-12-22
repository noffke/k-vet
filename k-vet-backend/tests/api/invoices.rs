//! Invoice lifecycle: numbers, PDF, freeze on accept, burned numbers, reversals (T026).

// Integration tests may panic on unexpected results — that is how a test reports failure.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
use crate::common;

use axum::http::StatusCode;
use chrono::{Datelike, Local, Utc};
use common::TestApp;
use k_vet_backend::jobs;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use sqlx::PgPool;

fn dec(value: &str) -> Decimal {
    Decimal::from_str_exact(value).expect("test literal is a decimal")
}

struct Billed {
    treatment_id: i64,
    lot_id: i64,
    packaging_id: i64,
}

/// A treatment with one GOT service line and one drug line dispensing 10 ml — the drug's 10 ml
/// Teilmenge, so a single Teilmenge row.
async fn billable_treatment(app: &TestApp, pool: &PgPool) -> Billed {
    let customer_id = common::seed_customer(pool).await;
    common::seed_customer_email(pool, customer_id, "kundin@example.com").await;
    let patient_id = common::seed_patient(pool, customer_id).await;
    let appointment_id = common::seed_appointment(pool, Utc::now()).await;
    let treatment_id = common::seed_treatment(pool, appointment_id, patient_id).await;

    let service_id = common::seed_got_service(pool).await;
    let drug = common::seed_drug(pool).await;
    let lot_id = common::seed_lot(pool, drug.packaging_id, 1, dec("100"), None).await;

    app.post(
        &format!("/api/treatments/{treatment_id}/items"),
        json!({ "kind": "service", "service_id": service_id, "quantity": "1" }),
    )
    .await;
    app.post(
        &format!("/api/treatments/{treatment_id}/items"),
        json!({
            "kind": "drug_packaging",
            "drug_packaging_id": drug.packaging_id,
            "quantity": "10"
        }),
    )
    .await;

    Billed {
        treatment_id,
        lot_id,
        packaging_id: drug.packaging_id,
    }
}

async fn create_invoice(app: &TestApp, treatment_id: i64) -> Value {
    let response = app
        .post(
            &format!("/api/treatments/{treatment_id}/invoice"),
            json!({ "includes_finding": true, "note": "Bitte innerhalb von 14 Tagen zahlen." }),
        )
        .await;
    assert_eq!(
        response.status,
        StatusCode::OK,
        "invoice creation failed: {}",
        String::from_utf8_lossy(&response.body)
    );
    response.json()
}

#[tokio::test]
async fn creating_an_invoice_allocates_a_number_and_renders_a_pdf() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;

    let invoice = create_invoice(&app, billed.treatment_id).await;

    assert_eq!(invoice["status"], "created");
    assert_eq!(
        invoice["invoice_number"],
        format!("{}-0001", Local::now().year()),
        "the configured pattern is {{year}}-{{counter:4}}"
    );
    assert_eq!(invoice["includes_finding"], true);
    assert_eq!(
        invoice["total_gross"], "31.09",
        "VAT per line: 4,49 on 23,62 plus 0,48 on 2,50 = 4,97 on a net of 26,12. Rounding on the
         group total would give 4,96 and a 31,08 total — a cent under the 28,11 + 2,98 the invoice
         actually prints.",
    );
    assert!(
        invoice["pdf_attachment_id"].is_i64(),
        "the PDF is attached for inspection"
    );

    let pdf = app
        .get(&format!("/api/invoices/{}/pdf", invoice["id"]))
        .await;
    assert_eq!(pdf.status, StatusCode::OK);
    assert_eq!(pdf.content_type.as_deref(), Some("application/pdf"));
    assert!(pdf.body.starts_with(b"%PDF-"));
}

#[tokio::test]
async fn updating_a_created_invoice_keeps_its_number() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;
    let first = create_invoice(&app, billed.treatment_id).await;

    let updated = app
        .post(
            &format!("/api/treatments/{}/invoice", billed.treatment_id),
            json!({ "includes_finding": false }),
        )
        .await
        .json();

    assert_eq!(updated["id"], first["id"], "the same invoice is updated");
    assert_eq!(updated["invoice_number"], first["invoice_number"]);
    assert_eq!(updated["includes_finding"], false);

    let invoices: i64 = sqlx::query_scalar("SELECT count(*) FROM invoice")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(invoices, 1, "no number was burned");
}

async fn due_date(pool: &PgPool, invoice_id: i64) -> Option<chrono::NaiveDate> {
    sqlx::query_scalar("SELECT due_date FROM invoice WHERE id = $1")
        .bind(invoice_id)
        .fetch_one(pool)
        .await
        .expect("due date")
}

/// "Bereits bezahlt" (2026-12-20): a customer who paid in cash still gets an invoice, one with
/// nothing due. Unticked again, the configured payment term is back.
#[tokio::test]
async fn an_invoice_paid_on_the_spot_has_no_due_date() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;

    let paid = app
        .post(
            &format!("/api/treatments/{}/invoice", billed.treatment_id),
            json!({ "includes_finding": false, "paid": true }),
        )
        .await;
    assert_eq!(paid.status, StatusCode::OK);
    let paid = paid.json();
    let id = paid["id"].as_i64().expect("id");
    assert_eq!(paid["paid"], true);
    assert_eq!(due_date(&pool, id).await, None);

    let unpaid = app
        .post(
            &format!("/api/treatments/{}/invoice", billed.treatment_id),
            json!({ "includes_finding": false }),
        )
        .await
        .json();
    assert_eq!(unpaid["id"], paid["id"], "the same invoice, updated");
    assert_eq!(unpaid["paid"], false, "absent is not paid");
    let date: chrono::NaiveDate =
        sqlx::query_scalar("SELECT invoice_date FROM invoice WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .expect("date");
    assert_eq!(
        due_date(&pool, id).await,
        Some(date + chrono::Days::new(14)),
        "the configured payment term"
    );

    // The correction of a released invoice is written as asked, paid or not.
    let released = app
        .post(
            &format!("/api/invoices/{id}/accept"),
            json!({ "by_post": true, "send_at": Utc::now(), "template": "Standard" }),
        )
        .await;
    assert_eq!(released.status, StatusCode::OK);
    let corrected = app
        .post(
            &format!("/api/treatments/{}/invoice", billed.treatment_id),
            json!({ "includes_finding": false, "paid": true }),
        )
        .await
        .json();
    assert_ne!(corrected["id"], paid["id"]);
    assert_eq!(corrected["paid"], true);
    assert_eq!(
        due_date(&pool, corrected["id"].as_i64().expect("id")).await,
        None
    );

    // The database holds it too: nothing is due on a paid invoice.
    let refused = sqlx::query("UPDATE invoice SET due_date = invoice_date WHERE paid")
        .execute(&pool)
        .await;
    assert!(
        refused.is_err(),
        "a paid invoice with a due date is refused"
    );
}

#[tokio::test]
async fn accepting_freezes_the_treatment() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;
    let invoice = create_invoice(&app, billed.treatment_id).await;
    let invoice_id = invoice["id"].as_i64().unwrap_or_default();

    let accepted = app
        .post(
            &format!("/api/invoices/{invoice_id}/accept"),
            json!({ "recipient_emails": ["kundin@example.com"], "send_at": Utc::now(), "template": "Standard" }),
        )
        .await;
    assert_eq!(accepted.status, StatusCode::OK);
    let accepted = accepted.json();
    assert_eq!(accepted["status"], "accepted");
    assert!(
        !accepted["ts_accepted"].is_null(),
        "the acceptance is timestamped"
    );
    assert_eq!(accepted["email_recipients"][0], "kundin@example.com");
    // No SMTP server in tests: the send fails, the invoice stays accepted and retriable.
    assert!(accepted["ts_sent_email"].is_null());

    // The dispense is frozen — but the line stays editable: the change reverses the frozen 10 ml
    // with a linked correction and books the new 20 ml as a draft (2026-11-22).
    let items = app
        .get(&format!("/api/treatments/{}/items", billed.treatment_id))
        .await
        .json();
    let drug_item = items[1]["id"].as_i64().unwrap_or_default();
    let changed = app
        .patch(
            &format!("/api/treatment-items/{drug_item}"),
            json!({ "quantity": "20" }),
        )
        .await;
    assert_eq!(changed.status, StatusCode::OK);
    assert_eq!(common::lot_remaining(&pool, billed.lot_id).await, dec("80"));
    let movements: Vec<(String, Decimal, bool, bool)> = sqlx::query_as(
        "SELECT kind::text, quantity, reverses_movement_id IS NOT NULL, frozen_at IS NOT NULL
         FROM drug_stock_movement WHERE lot_id = $1 ORDER BY id",
    )
    .bind(billed.lot_id)
    .fetch_all(&pool)
    .await
    .expect("movements");
    assert_eq!(
        movements,
        vec![
            ("dispense".to_owned(), dec("-10"), false, true),
            ("correction".to_owned(), dec("10"), true, false),
            ("dispense".to_owned(), dec("-20"), false, false),
        ],
        "the frozen dispense stays, reversed; the new one is a draft"
    );
    // The PDF shows the old quantity: the treatment says so.
    let treatment = app
        .get(&format!("/api/treatments/{}", billed.treatment_id))
        .await
        .json();
    assert!(
        treatment["pdf_changes"]["changed_items"]
            .as_array()
            .is_some_and(|ids| ids.iter().any(|id| id == drug_item)),
        "{}",
        treatment["pdf_changes"]
    );

    let treatment = app
        .get(&format!("/api/treatments/{}", billed.treatment_id))
        .await
        .json();
    assert_eq!(treatment["frozen"], true);
}

#[tokio::test]
async fn updating_an_accepted_invoice_burns_its_number_and_keeps_the_stock() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;
    let first = create_invoice(&app, billed.treatment_id).await;
    let first_id = first["id"].as_i64().unwrap_or_default();
    app.post(
        &format!("/api/invoices/{first_id}/accept"),
        json!({ "recipient_emails": ["kundin@example.com"], "send_at": Utc::now(), "template": "Standard" }),
    )
    .await;

    let replacement = app
        .post(
            &format!("/api/treatments/{}/invoice", billed.treatment_id),
            json!({ "includes_finding": true }),
        )
        .await;
    assert_eq!(replacement.status, StatusCode::OK);
    let replacement = replacement.json();

    assert_ne!(replacement["id"], first["id"], "a new invoice is created");
    assert_ne!(
        replacement["invoice_number"], first["invoice_number"],
        "the accepted invoice's number is burned"
    );
    assert_eq!(replacement["status"], "created");

    let cancelled = app.get(&format!("/api/invoices/{first_id}")).await.json();
    assert_eq!(cancelled["status"], "cancelled");
    assert!(!cancelled["ts_cancelled"].is_null());

    // The 10 ml stay dispensed: the invoice is replaced, the treatment is not undone. Until now
    // the update gave them back, and the reissued invoice billed drugs the shelf still counted.
    assert_eq!(common::lot_remaining(&pool, billed.lot_id).await, dec("90"));
    let movements: Vec<(String, Decimal)> = sqlx::query_as(
        "SELECT kind::text, quantity FROM drug_stock_movement WHERE lot_id = $1 ORDER BY id",
    )
    .bind(billed.lot_id)
    .fetch_all(&pool)
    .await
    .expect("movements");
    assert_eq!(movements, vec![("dispense".to_owned(), dec("-10"))]);

    // Raised to 20 ml: the frozen 10 ml are reversed, the 20 ml booked.
    let items = app
        .get(&format!("/api/treatments/{}/items", billed.treatment_id))
        .await
        .json();
    let drug_item = items[1]["id"].as_i64().unwrap_or_default();
    let patched = app
        .patch(
            &format!("/api/treatment-items/{drug_item}"),
            json!({ "quantity": "20" }),
        )
        .await;
    assert_eq!(
        patched.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&patched.body)
    );
    assert_eq!(common::lot_remaining(&pool, billed.lot_id).await, dec("80"));
}

#[tokio::test]
async fn cancelling_an_accepted_invoice_restores_the_stock() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;
    let invoice = create_invoice(&app, billed.treatment_id).await;
    let invoice_id = invoice["id"].as_i64().unwrap_or_default();
    app.post(
        &format!("/api/invoices/{invoice_id}/accept"),
        json!({ "recipient_emails": ["kundin@example.com"], "send_at": Utc::now(), "template": "Standard" }),
    )
    .await;

    let cancelled = app
        .post_empty(&format!("/api/invoices/{invoice_id}/cancel"))
        .await;
    assert_eq!(cancelled.status, StatusCode::OK);
    assert_eq!(cancelled.json()["status"], "cancelled");

    assert_eq!(
        common::lot_remaining(&pool, billed.lot_id).await,
        dec("100"),
        "initial quantity plus all movements equals the remaining stock (SC-007)"
    );

    // Cancelling twice is refused rather than writing a second reversal.
    let again = app
        .post_empty(&format!("/api/invoices/{invoice_id}/cancel"))
        .await;
    assert_eq!(again.status, StatusCode::CONFLICT);
}

/// Accepts the treatment's created invoice; the response, refused or not.
async fn accept(app: &TestApp, invoice_id: i64) -> common::TestResponse {
    app.post(
        &format!("/api/invoices/{invoice_id}/accept"),
        json!({ "recipient_emails": [], "send_at": Utc::now(), "template": "Standard" }),
    )
    .await
}

/// A released invoice's Storno and the invoice issued after it for the same positions.
async fn storno_and_reinvoice(app: &TestApp, treatment_id: i64) -> i64 {
    let first = create_invoice(app, treatment_id).await;
    let first_id = first["id"].as_i64().unwrap_or_default();
    assert_eq!(accept(app, first_id).await.status, StatusCode::OK);
    let cancelled = app
        .post_empty(&format!("/api/invoices/{first_id}/cancel"))
        .await;
    assert_eq!(cancelled.status, StatusCode::OK);
    create_invoice(app, treatment_id).await["id"]
        .as_i64()
        .unwrap_or_default()
}

/// A Storno gives the stock back; the positions stay. The invoice issued for them afterwards
/// bills the same drugs, so accepting it takes them off the shelf again (2026-11-22) — the
/// old code billed them without, and the shelf counted them twice.
#[tokio::test]
async fn a_new_invoice_after_a_storno_books_the_stock_again() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;

    let invoice_id = storno_and_reinvoice(&app, billed.treatment_id).await;
    assert_eq!(
        common::lot_remaining(&pool, billed.lot_id).await,
        dec("100"),
        "a created invoice books nothing yet"
    );

    let accepted = accept(&app, invoice_id).await;
    assert_eq!(
        accepted.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&accepted.body)
    );
    assert_eq!(common::lot_remaining(&pool, billed.lot_id).await, dec("90"));

    // The ledger tells it as it happened: dispensed, given back by the Storno, dispensed again
    // — and the last one is frozen with the invoice that holds it.
    let ledger: Vec<(String, Decimal, Option<String>, bool)> = sqlx::query_as(
        "SELECT kind::text, quantity, reason, frozen_at IS NOT NULL
           FROM drug_stock_movement WHERE lot_id = $1 ORDER BY id",
    )
    .bind(billed.lot_id)
    .fetch_all(&pool)
    .await
    .expect("ledger");
    assert_eq!(
        ledger,
        vec![
            ("dispense".to_owned(), dec("-10"), None, true),
            (
                "correction".to_owned(),
                dec("10"),
                Some("Rechnungsstorno".to_owned()),
                false
            ),
            ("dispense".to_owned(), dec("-10"), None, true),
        ]
    );
}

#[tokio::test]
async fn accepting_after_a_storno_is_refused_when_the_stock_is_gone() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;
    let invoice_id = storno_and_reinvoice(&app, billed.treatment_id).await;

    // Meanwhile the shelf emptied: 5 ml left of what the line bills as 10.
    sqlx::query(
        "INSERT INTO drug_stock_movement (lot_id, kind, quantity, reason)
         VALUES ($1, 'correction', -95, 'Inventur')",
    )
    .bind(billed.lot_id)
    .execute(&pool)
    .await
    .expect("stocktake");

    let refused = accept(&app, invoice_id).await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(refused.json()["errors"][0]["field"], "items");
    assert_eq!(refused.json()["errors"][0]["message"], "invoice.stockShort");
    assert_eq!(
        app.get(&format!("/api/invoices/{invoice_id}")).await.json()["status"],
        "created",
        "not released, nothing booked"
    );
    assert_eq!(common::lot_remaining(&pool, billed.lot_id).await, dec("5"));
}

/// Changed between the Storno and the new invoice, a line books what it holds then — and the
/// acceptance does not book it a second time.
#[tokio::test]
async fn a_line_changed_after_a_storno_is_not_booked_twice() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;
    let invoice_id = storno_and_reinvoice(&app, billed.treatment_id).await;

    let items = app
        .get(&format!("/api/treatments/{}/items", billed.treatment_id))
        .await
        .json();
    let drug_item = items[1]["id"].as_i64().unwrap_or_default();
    let changed = app
        .patch(
            &format!("/api/treatment-items/{drug_item}"),
            json!({ "quantity": "20" }),
        )
        .await;
    assert_eq!(changed.status, StatusCode::OK);
    assert_eq!(common::lot_remaining(&pool, billed.lot_id).await, dec("80"));

    create_invoice(&app, billed.treatment_id).await;
    assert_eq!(accept(&app, invoice_id).await.status, StatusCode::OK);
    assert_eq!(common::lot_remaining(&pool, billed.lot_id).await, dec("80"));
}

#[tokio::test]
async fn cancelling_a_created_invoice_leaves_the_draft_dispenses_alone() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;
    let invoice = create_invoice(&app, billed.treatment_id).await;

    app.post_empty(&format!("/api/invoices/{}/cancel", invoice["id"]))
        .await;

    // Draft dispenses were never booked, so there is nothing to compensate.
    let corrections: i64 =
        sqlx::query_scalar("SELECT count(*) FROM drug_stock_movement WHERE kind = 'correction'")
            .fetch_one(&pool)
            .await
            .expect("count");
    assert_eq!(corrections, 0);
    assert_eq!(common::lot_remaining(&pool, billed.lot_id).await, dec("90"));
}

#[tokio::test]
async fn numbers_are_monotonic_and_never_reused() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let year = Local::now().year();

    let mut numbers = Vec::new();
    for _ in 0..3 {
        let billed = billable_treatment(&app, &pool).await;
        let invoice = create_invoice(&app, billed.treatment_id).await;
        let invoice_id = invoice["id"].as_i64().unwrap_or_default();
        numbers.push(
            invoice["invoice_number"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        );
        // Accept and cancel: the number is burned.
        app.post(
            &format!("/api/invoices/{invoice_id}/accept"),
            json!({ "recipient_emails": ["kundin@example.com"], "send_at": Utc::now(), "template": "Standard" }),
        )
        .await;
        app.post_empty(&format!("/api/invoices/{invoice_id}/cancel"))
            .await;
    }

    assert_eq!(
        numbers,
        vec![
            format!("{year}-0001"),
            format!("{year}-0002"),
            format!("{year}-0003"),
        ]
    );

    // Every burned number belongs to exactly one cancelled invoice (SC-006).
    let cancelled: i64 =
        sqlx::query_scalar("SELECT count(*) FROM invoice WHERE status = 'cancelled'")
            .fetch_one(&pool)
            .await
            .expect("count");
    assert_eq!(cancelled, 3);
    let distinct: i64 = sqlx::query_scalar("SELECT count(DISTINCT invoice_number) FROM invoice")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(distinct, 3);

    // The counter row is the monotonic source of truth.
    let counter: i64 = sqlx::query_scalar("SELECT counter FROM invoice_number_sequence")
        .fetch_one(&pool)
        .await
        .expect("counter");
    assert_eq!(counter, 3);
}

#[tokio::test]
async fn a_treatment_without_lines_cannot_be_invoiced() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let customer_id = common::seed_customer(&pool).await;
    let patient_id = common::seed_patient(&pool, customer_id).await;
    let appointment_id = common::seed_appointment(&pool, Utc::now()).await;
    let treatment_id = common::seed_treatment(&pool, appointment_id, patient_id).await;

    let response = app
        .post(
            &format!("/api/treatments/{treatment_id}/invoice"),
            json!({}),
        )
        .await;

    assert_eq!(response.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn only_a_created_invoice_can_be_accepted() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;
    let invoice = create_invoice(&app, billed.treatment_id).await;
    let invoice_id = invoice["id"].as_i64().unwrap_or_default();

    app.post(
        &format!("/api/invoices/{invoice_id}/accept"),
        json!({ "recipient_emails": ["kundin@example.com"], "send_at": Utc::now(), "template": "Standard" }),
    )
    .await;
    let twice = app
        .post(
            &format!("/api/invoices/{invoice_id}/accept"),
            json!({ "recipient_emails": ["kundin@example.com"], "send_at": Utc::now(), "template": "Standard" }),
        )
        .await;

    assert_eq!(twice.status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn one_live_invoice_per_treatment_is_enforced_by_the_database() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;
    create_invoice(&app, billed.treatment_id).await;

    // Bypassing the API: the partial unique index is the real guarantee.
    let result = sqlx::query(
        "INSERT INTO invoice (treatment_id, invoice_number, invoice_date)
         VALUES ($1, 'MANUELL-1', current_date)",
    )
    .bind(billed.treatment_id)
    .execute(&pool)
    .await;

    assert!(result.is_err(), "a second live invoice must be impossible");
}

#[tokio::test]
async fn a_dispensed_treatment_cannot_be_deleted_once_invoiced() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;
    create_invoice(&app, billed.treatment_id).await;

    // The treatment goes only with its appointment (migration 0022), and that is refused.
    let appointment: i64 = sqlx::query_scalar("SELECT appointment_id FROM treatment WHERE id = $1")
        .bind(billed.treatment_id)
        .fetch_one(&pool)
        .await
        .expect("appointment id");
    let rejected = app
        .delete(&format!("/api/appointments/{appointment}"))
        .await;
    assert_eq!(rejected.status, StatusCode::CONFLICT);

    // Unused packagings stay available for other treatments.
    assert!(billed.packaging_id > 0);
}

/// The case that made "delete" look broken: the guard used to ignore cancelled invoices, so
/// the delete went through to the database, hit `invoice.treatment_id` (no ON DELETE) and came
/// back as a foreign-key 422 the screen had no branch for — nothing happened and nothing was
/// said. A burned invoice number is a record in its own right, so the answer is a plain 409.
#[tokio::test]
async fn a_cancelled_invoice_still_keeps_its_treatment_and_appointment() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;
    let invoice = create_invoice(&app, billed.treatment_id).await;
    let invoice_id = invoice["id"].as_i64().unwrap_or_default();

    let cancelled = app
        .post_empty(&format!("/api/invoices/{invoice_id}/cancel"))
        .await;
    assert_eq!(cancelled.status, StatusCode::OK);
    assert_eq!(cancelled.json()["status"], "cancelled");

    let appointment: i64 = sqlx::query_scalar("SELECT appointment_id FROM treatment WHERE id = $1")
        .bind(billed.treatment_id)
        .fetch_one(&pool)
        .await
        .expect("appointment id");
    let rejected = app
        .delete(&format!("/api/appointments/{appointment}"))
        .await;
    assert_eq!(rejected.status, StatusCode::CONFLICT);

    // Refused, not half-done: both rows are still there.
    assert_eq!(
        app.get(&format!("/api/appointments/{appointment}"))
            .await
            .status,
        StatusCode::OK,
    );
}

#[tokio::test]
async fn sending_needs_a_released_invoice_and_an_address_to_send_to() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;
    let invoice = create_invoice(&app, billed.treatment_id).await;
    let invoice_id = invoice["id"].as_i64().unwrap_or_default();

    let too_early = app
        .post(
            &format!("/api/invoices/{invoice_id}/send"),
            json!({ "recipient_emails": ["kundin@example.com"], "send_at": Utc::now(), "template": "Standard" }),
        )
        .await;
    assert_eq!(too_early.status, StatusCode::CONFLICT);

    // Accepted with nobody ticked — which used to make the invoice unsendable for good,
    // because only `accept` could ever write the recipients.
    app.post(
        &format!("/api/invoices/{invoice_id}/accept"),
        json!({ "recipient_emails": [], "send_at": Utc::now(), "template": "Standard" }),
    )
    .await;
    let without_recipients = app
        .post(
            &format!("/api/invoices/{invoice_id}/send"),
            json!({ "recipient_emails": [], "send_at": Utc::now(), "template": "Standard" }),
        )
        .await;
    assert_eq!(without_recipients.status, StatusCode::UNPROCESSABLE_ENTITY);

    // With an address it is queued: no request talks to a mail server (migration 0026). The
    // invoice stays accepted — what the dashboard calls "not sent" — until the queue's run
    // delivers it.
    let queued = app
        .post(
            &format!("/api/invoices/{invoice_id}/send"),
            json!({ "recipient_emails": [" andere@example.com "], "send_at": Utc::now(), "template": "Standard" }),
        )
        .await;
    assert_eq!(queued.status, StatusCode::OK);
    let after = queued.json();
    assert_eq!(after["status"], "accepted");
    assert!(after["ts_sent_email"].is_null());
    assert_eq!(
        after["email_queue"]["recipients"],
        json!(["andere@example.com"])
    );
    assert!(after["email_queue"]["last_error"].is_null());
    assert_eq!(
        after["email_recipients"][0], "andere@example.com",
        "the address the vet just typed is the one a retry uses"
    );
}

#[tokio::test]
async fn a_postal_hand_over_is_recorded_by_hand() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;
    let invoice = create_invoice(&app, billed.treatment_id).await;
    let invoice_id = invoice["id"].as_i64().unwrap_or_default();

    let too_early = app
        .post_empty(&format!("/api/invoices/{invoice_id}/mark-posted"))
        .await;
    assert_eq!(
        too_early.status,
        StatusCode::CONFLICT,
        "an invoice that was never released cannot have been posted"
    );

    app.post(
        &format!("/api/invoices/{invoice_id}/accept"),
        json!({ "recipient_emails": [], "send_at": Utc::now(), "template": "Standard" }),
    )
    .await;

    let posted = app
        .post_empty(&format!("/api/invoices/{invoice_id}/mark-posted"))
        .await;
    assert_eq!(
        posted.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&posted.body)
    );
    let posted = posted.json();
    assert_eq!(posted["status"], "sent");
    assert!(!posted["ts_sent_post"].is_null(), "FR-035 wants the stamp");
    assert!(
        posted["ts_sent_email"].is_null(),
        "nothing was emailed — the two routes stay distinguishable"
    );

    // Only the accepted stage offers the button, so saying it twice is a mistake.
    let again = app
        .post_empty(&format!("/api/invoices/{invoice_id}/mark-posted"))
        .await;
    assert_eq!(again.status, StatusCode::CONFLICT);
}

/// Releasing says how the invoice goes out (2026-12-18): "Per Post" releases it and records the
/// postal hand-over in one step — released, frozen, and at the customer, with no mail queued even
/// when an address came along.
#[tokio::test]
async fn releasing_by_post_marks_it_posted_at_once() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;
    let invoice = create_invoice(&app, billed.treatment_id).await;
    let invoice_id = invoice["id"].as_i64().unwrap_or_default();

    let released = app
        .post(
            &format!("/api/invoices/{invoice_id}/accept"),
            json!({
                "recipient_emails": ["kundin@example.com"],
                "send_at": Utc::now(),
                "template": "Standard",
                "by_post": true,
            }),
        )
        .await;
    assert_eq!(
        released.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&released.body)
    );
    let released = released.json();
    assert_eq!(released["status"], "sent");
    assert!(!released["ts_accepted"].is_null(), "it was released");
    assert!(!released["ts_sent_post"].is_null(), "and posted");
    assert!(released["ts_sent_email"].is_null());
    assert_eq!(
        released["email_recipients"],
        json!([]),
        "the address is ignored"
    );
    assert!(released["email_queue"].is_null());
    let queued: i64 = sqlx::query_scalar("SELECT count(*) FROM mail_queue")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(queued, 0, "nothing is mailed");

    // Released all the same: the dispense is frozen.
    let frozen: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM drug_stock_movement WHERE lot_id = $1 AND frozen_at IS NOT NULL",
    )
    .bind(billed.lot_id)
    .fetch_one(&pool)
    .await
    .expect("count");
    assert_eq!(frozen, 1);

    // Already at the customer: there is nothing left to mark as posted.
    let again = app
        .post_empty(&format!("/api/invoices/{invoice_id}/mark-posted"))
        .await;
    assert_eq!(again.status, StatusCode::CONFLICT);
}

/// The regression guard for the bug migration `0009` fixed.
///
/// GOT fees are published **net**, and `0008` imported them as such — but everything downstream
/// used to treat them as gross and extract VAT from them, billing every position about 16 % too
/// low. The expected values here were not produced by this project: they are read off the
/// practice's own RE-289, written by the system k-vet replaces. See item `GOT-01` in `review.md`.
#[tokio::test]
async fn got_positions_are_billed_with_vat_on_top() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;

    // (GOT number, published net fee, gross amount on RE-289)
    let positions = [
        ("16", "23.62", "28.11"),
        ("17", "15.39", "18.31"),
        ("40", "34.50", "41.06"),
        ("251", "17.25", "20.53"),
        ("394", "16.50", "19.64"),
        ("662", "10.26", "12.21"),
    ];

    for (got_number, net, gross) in positions {
        let customer_id = common::seed_customer(&pool).await;
        let patient_id = common::seed_patient(&pool, customer_id).await;
        let appointment_id = common::seed_appointment(&pool, Utc::now()).await;
        let treatment_id = common::seed_treatment(&pool, appointment_id, patient_id).await;

        // Straight from the catalogue migration `0008` imported, not from a fixture.
        let service_id: i64 =
            sqlx::query_scalar("SELECT id FROM service WHERE got_number = $1 AND type = 'got'")
                .bind(got_number)
                .fetch_one(&pool)
                .await
                .expect("the GOT catalogue is in every test database");

        let added = app
            .post(
                &format!("/api/treatments/{treatment_id}/items"),
                json!({ "kind": "service", "service_id": service_id, "quantity": "1" }),
            )
            .await;
        assert_eq!(
            added.status,
            StatusCode::OK,
            "{}",
            String::from_utf8_lossy(&added.body)
        );

        let item = added.json();
        assert_eq!(
            item["price_net"], net,
            "GOT {got_number} keeps the published net fee",
        );
        assert_eq!(
            item["line_gross"], gross,
            "GOT {got_number} must bill {gross} EUR — the amount on RE-289 — not the net fee",
        );

        let invoice = create_invoice(&app, treatment_id).await;
        assert_eq!(
            invoice["total_gross"], gross,
            "GOT {got_number}: the invoice total is the gross amount",
        );
    }
}

/// Renders a two-animal invoice with the practice fully configured and writes it to
/// `KVET_PDF_DUMP` when set, so the layout can be eyeballed against RE-289.
#[tokio::test]
async fn a_realistic_invoice_renders_for_inspection() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;

    sqlx::query(
        "UPDATE global_settings SET
             practice_name = 'Mobile Tierärztin Dr. Erika Musterfrau',
             practice_street = 'Musterstraße 1', practice_zip = '12345',
             practice_city = 'Musterstadt', practice_country = 'DE',
             email = 'praxis@example.com', iban = 'DE02120300000000202051',
             bic = 'BYLADEM1001', bank_name = 'Musterbank', ustid = 'DE123456789'
         WHERE id",
    )
    .execute(&pool)
    .await
    .expect("settings");

    let customer_id = common::seed_customer(&pool).await;
    sqlx::query(
        "UPDATE customer SET salutation = 'herr', first_name = 'Thomas',
             last_name = 'Mustermann', company = 'Hundepension Musterhof GmbH',
             home_street = 'Musterweg 7a',
             home_zip = '12345', home_city = 'Musterstadt' WHERE id = $1",
    )
    .bind(customer_id)
    .execute(&pool)
    .await
    .expect("customer");

    let eddie = common::seed_patient(&pool, customer_id).await;
    let helene = common::seed_patient(&pool, customer_id).await;
    sqlx::query(
        "UPDATE patient SET name = 'Eddie', species = 'Hund', race = 'Havaneser',
             date_of_birth = DATE '2021-01-01' WHERE id = $1",
    )
    .bind(eddie)
    .execute(&pool)
    .await
    .expect("eddie");
    sqlx::query(
        "UPDATE patient SET name = 'Helene', species = 'Heimtier',
             race = 'Kaninchen (Zwergwidder)', date_of_birth = DATE '2017-07-01' WHERE id = $1",
    )
    .bind(helene)
    .execute(&pool)
    .await
    .expect("helene");

    let appointment_id = common::seed_appointment(&pool, Utc::now()).await;
    let (treatment_id, eddies_record) =
        common::seed_patient_treatment(&pool, appointment_id, eddie).await;
    let helenes_record: i64 = sqlx::query_scalar(
        "INSERT INTO patient_treatment (treatment_id, patient_id) VALUES ($1, $2) RETURNING id",
    )
    .bind(treatment_id)
    .bind(helene)
    .fetch_one(&pool)
    .await
    .expect("second patient");

    // A reason and a finding per animal — the invoice prints one block for each.
    app.patch(
        &format!("/api/patient-treatments/{eddies_record}"),
        json!({
            "treatment_reason": common::doc("Vorstellung zum Verbandswechsel."),
            "finding": common::doc("Allgemeinbefinden: gut. Wunde sauber und trocken."),
        }),
    )
    .await;
    app.patch(
        &format!("/api/patient-treatments/{helenes_record}"),
        json!({
            "treatment_reason": common::doc("Ohrenkontrolle."),
            "finding": common::doc("Otitis externa beidseitig, behandelt."),
        }),
    )
    .await;

    for (got_number, record_id) in [
        ("16", eddies_record),
        ("251", eddies_record),
        ("17", helenes_record),
    ] {
        let service_id: i64 =
            sqlx::query_scalar("SELECT id FROM service WHERE got_number = $1 AND type = 'got'")
                .bind(got_number)
                .fetch_one(&pool)
                .await
                .expect("GOT position");
        app.post(
            &format!("/api/treatments/{treatment_id}/items"),
            json!({
                "kind": "service", "service_id": service_id,
                "quantity": "1", "patient_treatment_id": record_id,
            }),
        )
        .await;
    }

    let invoice = create_invoice(&app, treatment_id).await;
    let pdf = app
        .get(&format!("/api/invoices/{}/pdf", invoice["id"]))
        .await;
    assert_eq!(pdf.status, StatusCode::OK);
    assert!(pdf.body.starts_with(b"%PDF-"));

    if let Ok(path) = std::env::var("KVET_PDF_DUMP") {
        std::fs::write(&path, &pdf.body).expect("write the PDF");
        println!("wrote {} bytes to {path}", pdf.body.len());
    }
}

/// "Sent to" names where the mail went, not where it was asked to go (issues.md, 2026-10-17):
/// recorded only once the mail server took the message, CC and BCC from the settings included,
/// and left alone by a resend that never got through.
#[tokio::test]
async fn an_emailed_invoice_records_where_it_actually_went() {
    let db = common::database().await;
    let pool = db.pool();
    let mail = common::MailServer::start();
    let app = TestApp::with_config(pool.clone(), |config| config.mail.smtp_port = mail.port).await;
    sqlx::query(
        "UPDATE global_settings
            SET cc_emails = '{buchhaltung@example.com}', bcc_emails = '{archiv@example.com}'",
    )
    .execute(&pool)
    .await
    .expect("CC and BCC");
    let billed = billable_treatment(&app, &pool).await;
    let invoice = create_invoice(&app, billed.treatment_id).await;
    let invoice_id = invoice["id"].as_i64().unwrap_or_default();

    let accepted = app
        .post(
            &format!("/api/invoices/{invoice_id}/accept"),
            json!({ "recipient_emails": ["kundin@example.com"], "send_at": Utc::now(), "template": "Standard" }),
        )
        .await;
    assert_eq!(accepted.status, StatusCode::OK);
    // Queued with the release; the queue's run delivers it.
    let run = jobs::send_queued_mail(&app.state)
        .await
        .expect("the queue runs");
    assert_eq!(run.sent, 1);

    let sent = app.get(&format!("/api/invoices/{invoice_id}")).await.json();
    assert_eq!(sent["status"], "sent");
    assert!(
        sent["email_queue"].is_null(),
        "a delivered mail leaves the queue"
    );
    assert_eq!(sent["sent_email_to"], json!(["kundin@example.com"]));
    assert_eq!(sent["sent_email_cc"], json!(["buchhaltung@example.com"]));
    assert_eq!(sent["sent_email_bcc"], json!(["archiv@example.com"]));
    assert_eq!(
        mail.delivered(),
        [
            "archiv@example.com",
            "buchhaltung@example.com",
            "kundin@example.com"
        ],
        "and that is where the mail server was told to deliver it"
    );

    // A resend through a mail server that turns it away for now: the new address is what the
    // queue keeps trying, but "sent to" still names the delivery that happened.
    mail.refuse();
    let queued = app
        .post(
            &format!("/api/invoices/{invoice_id}/send"),
            json!({ "recipient_emails": ["andere@example.com"], "send_at": Utc::now(), "template": "Standard" }),
        )
        .await;
    assert_eq!(queued.status, StatusCode::OK);
    let run = jobs::send_queued_mail(&app.state)
        .await
        .expect("the queue runs");
    assert_eq!(run.failed, 1, "a 421 is worth another try");
    let after = app.get(&format!("/api/invoices/{invoice_id}")).await.json();
    assert_eq!(after["email_recipients"], json!(["andere@example.com"]));
    assert_eq!(after["sent_email_to"], json!(["kundin@example.com"]));
    assert_eq!(after["ts_sent_email"], sent["ts_sent_email"]);
    assert!(after["email_queue"]["gave_up_at"].is_null());
    assert!(
        after["email_queue"]["last_error"]
            .as_str()
            .is_some_and(|error| error.contains("421")),
        "the mail server's own answer is kept: {}",
        after["email_queue"]["last_error"]
    );
}

/// Two animals on one visit, a euthanasia drug dispensed for the first: its record and the
/// treatment's, with an invoice ready to release. The visit is at noon UTC on 2 March, which is
/// 2 March in the practice's time zone too.
async fn euthanasia_visit(app: &TestApp, pool: &PgPool) -> (i64, i64, i64) {
    let customer_id = common::seed_customer(pool).await;
    let put_down = common::seed_patient(pool, customer_id).await;
    let companion = common::seed_patient(pool, customer_id).await;
    let appointment_id =
        common::seed_appointment(pool, "2026-03-02T12:00:00Z".parse().expect("timestamp")).await;
    let (treatment_id, record) =
        common::seed_patient_treatment(pool, appointment_id, put_down).await;
    let (_, companion_record) =
        common::seed_patient_treatment(pool, appointment_id, companion).await;

    let drug = common::seed_drug(pool).await;
    sqlx::query("UPDATE drug SET euthanasia = true WHERE id = $1")
        .bind(drug.drug_id)
        .execute(pool)
        .await
        .expect("mark the drug");
    common::seed_lot(pool, drug.packaging_id, 1, dec("100"), None).await;
    let service_id = common::seed_got_service(pool).await;
    app.post(
        &format!("/api/treatments/{treatment_id}/items"),
        json!({
            "kind": "drug_packaging", "drug_packaging_id": drug.packaging_id,
            "quantity": "10", "patient_treatment_id": record
        }),
    )
    .await;
    app.post(
        &format!("/api/treatments/{treatment_id}/items"),
        json!({
            "kind": "service", "service_id": service_id, "quantity": "1",
            "patient_treatment_id": companion_record
        }),
    )
    .await;
    (treatment_id, put_down, companion)
}

async fn death(pool: &PgPool, patient_id: i64) -> (Option<chrono::NaiveDate>, bool) {
    sqlx::query_as("SELECT date_of_death, archived FROM patient WHERE id = $1")
        .bind(patient_id)
        .fetch_one(pool)
        .await
        .expect("patient")
}

/// Releasing an invoice with a euthanasia drug on it ends that animal's record on the day of the
/// appointment (issues.md) — that animal's only — and a release after an update changes nothing.
#[tokio::test]
async fn releasing_a_euthanasia_line_sets_the_animals_date_of_death() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let (treatment_id, put_down, companion) = euthanasia_visit(&app, &pool).await;
    let items = app
        .get(&format!("/api/treatments/{treatment_id}/items"))
        .await
        .json();
    assert_eq!(items[0]["euthanasia"], true, "the release page can warn");
    assert_eq!(items[1]["euthanasia"], false);

    let invoice = create_invoice(&app, treatment_id).await;
    assert_eq!(
        death(&pool, put_down).await,
        (None, false),
        "not before the release"
    );
    let released = app
        .post(
            &format!("/api/invoices/{}/accept", invoice["id"]),
            json!({ "recipient_emails": [], "send_at": Utc::now(), "template": "Standard" }),
        )
        .await;
    assert_eq!(released.status, StatusCode::OK);

    let day = chrono::NaiveDate::from_ymd_opt(2026, 3, 2);
    assert_eq!(death(&pool, put_down).await, (day, true));
    assert_eq!(
        death(&pool, companion).await,
        (None, false),
        "only the animal the drug was given to"
    );

    // An update cancels the released invoice and makes a new one; releasing that finds the date
    // already set.
    sqlx::query("UPDATE patient SET date_of_death = '2026-03-01' WHERE id = $1")
        .bind(put_down)
        .execute(&pool)
        .await
        .expect("a date the vet corrected by hand");
    let updated = create_invoice(&app, treatment_id).await;
    let released_again = app
        .post(
            &format!("/api/invoices/{}/accept", updated["id"]),
            json!({ "recipient_emails": [], "send_at": Utc::now(), "template": "Standard" }),
        )
        .await;
    assert_eq!(released_again.status, StatusCode::OK);
    assert_eq!(
        death(&pool, put_down).await.0,
        chrono::NaiveDate::from_ymd_opt(2026, 3, 1),
        "a date already entered is the vet's and stays"
    );
}

/// Migration 0025 marks the practice's euthanasia preparation, under whatever strength it was
/// entered, and nothing else.
#[sqlx::test(migrations = false)]
async fn the_migration_marks_release_as_a_euthanasia_drug(pool: PgPool) {
    let migrator = sqlx::migrate!("./migrations");
    migrator.run_to(24, &pool).await.expect("migrate to 0024");
    let mut ids = Vec::new();
    for name in ["Release 500 mg/ml", "RELEASE 300", "Amoxicillin 100"] {
        let id: i64 = sqlx::query_scalar("INSERT INTO drug (name) VALUES ($1) RETURNING id")
            .bind(name)
            .fetch_one(&pool)
            .await
            .expect("drug");
        ids.push(id);
    }

    migrator.run_to(25, &pool).await.expect("apply 0025");

    let mut marked: Vec<i64> = sqlx::query_scalar("SELECT id FROM drug WHERE euthanasia")
        .fetch_all(&pool)
        .await
        .expect("marked drugs");
    marked.sort_unstable();
    assert_eq!(marked, vec![ids[0], ids[1]]);
}

#[tokio::test]
async fn a_wegegeld_line_without_kilometres_holds_the_invoice_back() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;
    let treatment_id = billed.treatment_id;
    let wegegeld = common::seed_travel_service(&pool).await;
    let add_wegegeld = || async {
        app.post(
            &format!("/api/treatments/{treatment_id}/items"),
            json!({ "kind": "service", "service_id": wegegeld, "quantity": "1" }),
        )
        .await
        .json()
    };
    let invoice_count = || async {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM invoice")
            .fetch_one(&pool)
            .await
            .unwrap()
    };

    // Without kilometres the line would bill the bare catalogue price.
    let line = add_wegegeld().await;
    assert_eq!(line["km"], Value::Null);
    let refused = app
        .post(
            &format!("/api/treatments/{treatment_id}/invoice"),
            json!({ "includes_finding": true }),
        )
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        refused.json()["errors"][0]["message"],
        "invoice.travelWithoutKm"
    );
    assert_eq!(invoice_count().await, 0, "no number is spent on a refusal");

    // Zero is a distance too.
    app.patch(
        &format!("/api/treatment-items/{}", line["id"]),
        json!({ "km": "0" }),
    )
    .await;
    let invoice = create_invoice(&app, treatment_id).await;
    let invoice_id = invoice["id"].as_i64().unwrap();

    // Lines stay editable until the release: one added now holds back updating and releasing.
    let late = add_wegegeld().await;
    let update = app
        .post(
            &format!("/api/treatments/{treatment_id}/invoice"),
            json!({ "includes_finding": true }),
        )
        .await;
    assert_eq!(update.status, StatusCode::UNPROCESSABLE_ENTITY);
    let accept = || async {
        app.post(
            &format!("/api/invoices/{invoice_id}/accept"),
            json!({ "recipient_emails": [], "send_at": Utc::now(), "template": "Standard" }),
        )
        .await
    };
    let release = accept().await;
    assert_eq!(release.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        release.json()["errors"][0]["message"],
        "invoice.travelWithoutKm"
    );

    app.patch(
        &format!("/api/treatment-items/{}", late["id"]),
        json!({ "km": "5" }),
    )
    .await;
    create_invoice(&app, treatment_id).await;
    assert_eq!(accept().await.status, StatusCode::OK);
}

async fn treatment_of(app: &TestApp, treatment_id: i64) -> Value {
    app.get(&format!("/api/treatments/{treatment_id}"))
        .await
        .json()
}

async fn line_ids(app: &TestApp, treatment_id: i64) -> Vec<i64> {
    app.get(&format!("/api/treatments/{treatment_id}/items"))
        .await
        .json()
        .as_array()
        .expect("the lines")
        .iter()
        .map(|line| line["id"].as_i64().expect("an id"))
        .collect()
}

/// The PDF is made once; the treatment can change after. What changed is said, line by line
/// (issues.md): the appointment list and the dashboard know it too, and updating the invoice
/// makes a PDF that matches again.
#[tokio::test]
async fn what_changed_since_the_pdf_is_said_everywhere() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;
    let invoice = create_invoice(&app, billed.treatment_id).await;
    let treatment = treatment_of(&app, billed.treatment_id).await;
    assert_eq!(treatment["pdf_stale"], false);
    assert!(treatment["pdf_changes"].is_null());
    let record = treatment["patients"][0]["id"].as_i64().expect("the record");
    let [service_line, drug_line] = line_ids(&app, billed.treatment_id).await[..] else {
        panic!("two lines");
    };

    // A line added, one changed, one removed, the printed finding rewritten.
    let service_id = common::seed_got_service(&pool).await;
    let added = app
        .post(
            &format!("/api/treatments/{}/items", billed.treatment_id),
            json!({ "kind": "service", "service_id": service_id, "quantity": "1" }),
        )
        .await
        .json()["id"]
        .as_i64()
        .expect("the new line");
    app.patch(
        &format!("/api/treatment-items/{drug_line}"),
        json!({ "quantity": "20" }),
    )
    .await;
    app.delete(&format!("/api/treatment-items/{service_line}"))
        .await;
    app.patch(
        &format!("/api/patient-treatments/{record}"),
        json!({ "finding": common::doc("Ohr sauber") }),
    )
    .await;

    let treatment = treatment_of(&app, billed.treatment_id).await;
    assert_eq!(treatment["pdf_stale"], true);
    let mut changed = vec![drug_line, added];
    changed.sort_unstable();
    assert_eq!(
        treatment["pdf_changes"],
        json!({
            "changed_items": changed,
            "removed_items": 1,
            "changed_records": [record],
            "removed_records": 0,
            "reordered": false,
        })
    );
    let customer_id = treatment["customer_id"].as_i64().expect("a customer");
    let appointments = app
        .get(&format!("/api/appointments?customer_id={customer_id}"))
        .await
        .json();
    assert_eq!(appointments[0]["pdf_stale"], true);
    let dashboard = app.get("/api/dashboard").await.json();
    assert_eq!(dashboard["stale_pdfs"]["count"], 1);
    assert_eq!(
        dashboard["stale_pdfs"]["entries"][0]["invoice_number"],
        invoice["invoice_number"]
    );

    // Updated, the invoice's new PDF shows the treatment as it is.
    create_invoice(&app, billed.treatment_id).await;
    let treatment = treatment_of(&app, billed.treatment_id).await;
    assert_eq!(treatment["pdf_stale"], false);
    assert!(treatment["pdf_changes"].is_null());
    let dashboard = app.get("/api/dashboard").await.json();
    assert_eq!(dashboard["stale_pdfs"]["count"], 0);
}

/// Only what the PDF prints counts: a change taken back, and a finding an invoice without
/// "Befund aufführen" does not print, leave it current. A new order is a change of its own.
#[tokio::test]
async fn only_what_the_pdf_prints_makes_it_out_of_date() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;
    let created = app
        .post(
            &format!("/api/treatments/{}/invoice", billed.treatment_id),
            json!({ "includes_finding": false }),
        )
        .await;
    assert_eq!(created.status, StatusCode::OK);
    let treatment = treatment_of(&app, billed.treatment_id).await;
    let record = treatment["patients"][0]["id"].as_i64().expect("the record");
    let [service_line, _] = line_ids(&app, billed.treatment_id).await[..] else {
        panic!("two lines");
    };

    for quantity in ["2", "1"] {
        app.patch(
            &format!("/api/treatment-items/{service_line}"),
            json!({ "quantity": quantity }),
        )
        .await;
    }
    app.patch(
        &format!("/api/patient-treatments/{record}"),
        json!({ "finding": common::doc("Nicht auf der Rechnung") }),
    )
    .await;
    assert_eq!(
        treatment_of(&app, billed.treatment_id).await["pdf_stale"],
        false
    );

    app.post(
        &format!("/api/treatment-items/{service_line}/move"),
        json!({ "direction": "down" }),
    )
    .await;
    let treatment = treatment_of(&app, billed.treatment_id).await;
    assert_eq!(treatment["pdf_stale"], true);
    assert_eq!(treatment["pdf_changes"]["changed_items"], json!([]));
    assert_eq!(treatment["pdf_changes"]["reordered"], true);
}

/// An invoice whose PDF was made before its contents were recorded is still judged by the
/// timestamps, as it was until now — it can say that something changed, not what.
#[tokio::test]
async fn a_pdf_from_before_the_snapshot_keeps_the_old_rule() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;
    create_invoice(&app, billed.treatment_id).await;
    sqlx::query("UPDATE invoice SET pdf_snapshot = NULL WHERE treatment_id = $1")
        .bind(billed.treatment_id)
        .execute(&pool)
        .await
        .expect("an invoice from before migration 0034");
    assert_eq!(
        treatment_of(&app, billed.treatment_id).await["pdf_stale"],
        false
    );

    let [service_line, _] = line_ids(&app, billed.treatment_id).await[..] else {
        panic!("two lines");
    };
    app.patch(
        &format!("/api/treatment-items/{service_line}"),
        json!({ "quantity": "2" }),
    )
    .await;
    let treatment = treatment_of(&app, billed.treatment_id).await;
    assert_eq!(treatment["pdf_stale"], true);
    assert!(treatment["pdf_changes"].is_null());
}

/// Migration 0034's backfill on the invoices it finds: a PDF still current by the old rule gets
/// the treatment as it is for its snapshot, one already out of date keeps the old rule — so the
/// upgrade neither invents nor hides a change.
#[tokio::test]
async fn the_migration_snapshots_only_pdfs_that_are_current() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let current = billable_treatment(&app, &pool).await;
    let outdated = billable_treatment(&app, &pool).await;
    for billed in [&current, &outdated] {
        create_invoice(&app, billed.treatment_id).await;
    }
    sqlx::query("UPDATE invoice SET pdf_snapshot = NULL")
        .execute(&pool)
        .await
        .expect("invoices from before 0034");
    let [line, _] = line_ids(&app, outdated.treatment_id).await[..] else {
        panic!("two lines");
    };
    app.patch(
        &format!("/api/treatment-items/{line}"),
        json!({ "quantity": "2" }),
    )
    .await;

    // The migration's own statement, as it ran.
    let migration = include_str!("../../migrations/0034_pdf_snapshot.sql");
    let backfill = &migration[migration.rfind("UPDATE invoice").expect("the backfill")..];
    sqlx::raw_sql(sqlx::AssertSqlSafe(backfill))
        .execute(&pool)
        .await
        .expect("the backfill runs");

    let snapshotted = |treatment_id: i64| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, bool>(
                "SELECT pdf_snapshot IS NOT NULL FROM invoice WHERE treatment_id = $1",
            )
            .bind(treatment_id)
            .fetch_one(&pool)
            .await
            .expect("the invoice")
        }
    };
    assert!(snapshotted(current.treatment_id).await);
    assert!(!snapshotted(outdated.treatment_id).await);
    assert_eq!(
        treatment_of(&app, current.treatment_id).await["pdf_stale"],
        false
    );
    assert_eq!(
        treatment_of(&app, outdated.treatment_id).await["pdf_stale"],
        true
    );
}

/// Releases the treatment's created invoice; returns it.
async fn release(app: &TestApp, treatment_id: i64) -> Value {
    let invoice = create_invoice(app, treatment_id).await;
    let accepted = app
        .post(
            &format!("/api/invoices/{}/accept", invoice["id"]),
            json!({ "recipient_emails": [], "send_at": Utc::now(), "template": "Standard" }),
        )
        .await;
    assert_eq!(accepted.status, StatusCode::OK);
    accepted.json()
}

/// The positions of a released invoice stay editable however far it got — accepted, sent,
/// handed over to bookkeeping (2026-11-22). The animals do not.
#[tokio::test]
async fn a_released_invoice_s_positions_stay_editable_in_every_state() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    for stage in ["accepted", "sent", "submitted"] {
        let billed = billable_treatment(&app, &pool).await;
        let invoice = release(&app, billed.treatment_id).await;
        let id = invoice["id"].as_i64().unwrap_or_default();
        if stage != "accepted" {
            let posted = app
                .post_empty(&format!("/api/invoices/{id}/mark-posted"))
                .await;
            assert_eq!(posted.status, StatusCode::OK, "{stage}");
        }
        if stage == "submitted" {
            let submitted = app.post_empty(&format!("/api/invoices/{id}/submit")).await;
            assert_eq!(submitted.status, StatusCode::OK, "{stage}");
        }
        assert_eq!(
            app.get(&format!("/api/invoices/{id}")).await.json()["status"],
            stage
        );

        let items = app
            .get(&format!("/api/treatments/{}/items", billed.treatment_id))
            .await
            .json();
        let drug_item = items[1]["id"].as_i64().unwrap_or_default();
        let changed = app
            .patch(
                &format!("/api/treatment-items/{drug_item}"),
                json!({ "quantity": "20" }),
            )
            .await;
        assert_eq!(changed.status, StatusCode::OK, "{stage}");
        assert_eq!(
            common::lot_remaining(&pool, billed.lot_id).await,
            dec("80"),
            "{stage}"
        );

        // Whom the invoice is for stays fixed until it is updated.
        let treatment = app
            .get(&format!("/api/treatments/{}", billed.treatment_id))
            .await
            .json();
        assert_eq!(treatment["frozen"], true, "{stage}");
        let customer_id = treatment["customer_id"].as_i64().unwrap_or_default();
        let other = common::seed_patient(&pool, customer_id).await;
        let added = app
            .post(
                &format!("/api/treatments/{}/patients", billed.treatment_id),
                json!({ "patient_id": other }),
            )
            .await;
        assert_eq!(added.status, StatusCode::CONFLICT, "{stage}");
    }
}

/// Corrected as often as needed: release, change a line, update — three times over. Every round
/// burns one number and leaves one live invoice; the shelf always shows what the lines hold now,
/// and the ledger keeps every frozen dispense with its reversal.
#[tokio::test]
async fn a_released_invoice_can_be_corrected_any_number_of_times() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;
    let items = app
        .get(&format!("/api/treatments/{}/items", billed.treatment_id))
        .await
        .json();
    let drug_item = items[1]["id"].as_i64().unwrap_or_default();
    let quantity = |value: &str| {
        let app = &app;
        let value = value.to_owned();
        async move {
            let response = app
                .patch(
                    &format!("/api/treatment-items/{drug_item}"),
                    json!({ "quantity": value }),
                )
                .await;
            assert_eq!(
                response.status,
                StatusCode::OK,
                "{}",
                String::from_utf8_lossy(&response.body)
            );
        }
    };

    // Updating a created invoice keeps its number, however often.
    let created = create_invoice(&app, billed.treatment_id).await;
    let again = create_invoice(&app, billed.treatment_id).await;
    let and_again = create_invoice(&app, billed.treatment_id).await;
    assert_eq!(again["invoice_number"], created["invoice_number"]);
    assert_eq!(and_again["invoice_number"], created["invoice_number"]);

    let mut numbers = Vec::new();
    let mut invoice = app
        .post(
            &format!("/api/invoices/{}/accept", and_again["id"]),
            json!({ "recipient_emails": [], "send_at": Utc::now(), "template": "Standard" }),
        )
        .await
        .json();
    numbers.push(invoice["invoice_number"].clone());
    for (round, (typed, kept)) in [
        (vec!["30", "20"], "20"),
        (vec!["40"], "40"),
        (vec!["10", "60", "50"], "50"),
    ]
    .into_iter()
    .enumerate()
    {
        // Typed over and over between two releases: only drafts are replaced.
        for value in typed {
            quantity(value).await;
        }
        let kept_quantity = dec(kept);
        assert_eq!(
            common::lot_remaining(&pool, billed.lot_id).await,
            dec("100") - kept_quantity,
            "round {round}"
        );
        // "Rechnung aktualisieren": a new number, the shelf untouched; then released again.
        let updated = create_invoice(&app, billed.treatment_id).await;
        assert!(
            !numbers.contains(&updated["invoice_number"]),
            "round {round}: a number never seen before"
        );
        assert_eq!(
            common::lot_remaining(&pool, billed.lot_id).await,
            dec("100") - kept_quantity,
            "round {round}: the update keeps the stock"
        );
        invoice = app
            .post(
                &format!("/api/invoices/{}/accept", updated["id"]),
                json!({ "recipient_emails": [], "send_at": Utc::now(), "template": "Standard" }),
            )
            .await
            .json();
        assert_eq!(invoice["status"], "accepted", "round {round}");
        numbers.push(updated["invoice_number"].clone());
    }

    // Four numbers, three of them burned; one live invoice.
    let statuses: Vec<(String, String)> = sqlx::query_as(
        "SELECT invoice_number, status::text FROM invoice WHERE treatment_id = $1 ORDER BY id",
    )
    .bind(billed.treatment_id)
    .fetch_all(&pool)
    .await
    .expect("invoices");
    assert_eq!(statuses.len(), 4);
    assert_eq!(
        statuses
            .iter()
            .filter(|(_, status)| status == "cancelled")
            .count(),
        3
    );
    assert_eq!(statuses[3].1, "accepted");

    // The ledger: each round's frozen dispense reversed, never deleted; the last one live.
    let movements: Vec<(String, Decimal, bool, bool)> = sqlx::query_as(
        "SELECT kind::text, quantity, reverses_movement_id IS NOT NULL, frozen_at IS NOT NULL
         FROM drug_stock_movement WHERE lot_id = $1 ORDER BY id",
    )
    .bind(billed.lot_id)
    .fetch_all(&pool)
    .await
    .expect("movements");
    let frozen: Vec<Decimal> = movements
        .iter()
        .filter(|(kind, _, _, frozen)| kind == "dispense" && *frozen)
        .map(|(_, quantity, _, _)| *quantity)
        .collect();
    assert_eq!(frozen, vec![dec("-10"), dec("-20"), dec("-40"), dec("-50")]);
    let reversals = movements
        .iter()
        .filter(|(kind, _, reverses, _)| kind == "correction" && *reverses)
        .count();
    assert_eq!(
        reversals, 3,
        "one per change of a frozen line: {movements:?}"
    );
    assert_eq!(common::lot_remaining(&pool, billed.lot_id).await, dec("50"));

    // A line added and one removed after the last release: booked and given back alike.
    let added = app
        .post(
            &format!("/api/treatments/{}/items", billed.treatment_id),
            json!({ "kind": "drug_packaging", "drug_packaging_id": billed.packaging_id,
                    "quantity": "10" }),
        )
        .await;
    assert_eq!(added.status, StatusCode::OK);
    assert_eq!(common::lot_remaining(&pool, billed.lot_id).await, dec("40"));
    let removed = app
        .delete(&format!("/api/treatment-items/{drug_item}"))
        .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT);
    assert_eq!(common::lot_remaining(&pool, billed.lot_id).await, dec("90"));
    let fourth = create_invoice(&app, billed.treatment_id).await;
    assert!(!numbers.contains(&fourth["invoice_number"]));
}

/// Adds a drug line to the treatment, dispensing `quantity` ml.
async fn add_drug_line(app: &TestApp, billed: &Billed, quantity: &str) {
    let added = app
        .post(
            &format!("/api/treatments/{}/items", billed.treatment_id),
            json!({
                "kind": "drug_packaging",
                "drug_packaging_id": billed.packaging_id,
                "quantity": quantity
            }),
        )
        .await;
    assert!(added.status.is_success(), "{:?}", added.status);
}

async fn cancel(app: &TestApp, invoice: &Value) {
    let cancelled = app
        .post_empty(&format!("/api/invoices/{}/cancel", invoice["id"]))
        .await;
    assert_eq!(cancelled.status, StatusCode::OK);
}

/// A drug added after the release is given back by the Storno like the rest, so the invoice
/// issued after it takes both off the shelf. It used to bill the second one without.
#[tokio::test]
async fn a_drug_added_after_the_release_leaves_the_shelf_with_the_next_invoice() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;
    let released = release(&app, billed.treatment_id).await;
    add_drug_line(&app, &billed, "20").await;
    assert_eq!(common::lot_remaining(&pool, billed.lot_id).await, dec("70"));

    cancel(&app, &released).await;
    assert_eq!(
        common::lot_remaining(&pool, billed.lot_id).await,
        dec("100")
    );

    release(&app, billed.treatment_id).await;
    assert_eq!(common::lot_remaining(&pool, billed.lot_id).await, dec("70"));
}

/// Cancelling the correction of a released invoice leaves no invoice at all: the stock comes
/// back, though the cancelled one had not been released itself.
#[tokio::test]
async fn cancelling_an_unreleased_correction_returns_the_stock() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;
    release(&app, billed.treatment_id).await;
    let correction = create_invoice(&app, billed.treatment_id).await;
    assert_eq!(correction["status"], "created");
    assert_eq!(common::lot_remaining(&pool, billed.lot_id).await, dec("90"));

    cancel(&app, &correction).await;
    assert_eq!(
        common::lot_remaining(&pool, billed.lot_id).await,
        dec("100")
    );

    release(&app, billed.treatment_id).await;
    assert_eq!(common::lot_remaining(&pool, billed.lot_id).await, dec("90"));
}

/// An invoice's total is what its PDF asks for, whatever becomes of the positions.
#[tokio::test]
async fn an_invoice_keeps_the_total_it_was_written_with() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;
    let first = release(&app, billed.treatment_id).await;
    let total_of = async |id: &Value| {
        app.get(&format!("/api/invoices/{id}")).await.json()["total_gross"].clone()
    };
    add_drug_line(&app, &billed, "20").await;
    assert_eq!(total_of(&first["id"]).await, first["total_gross"]);

    let second = create_invoice(&app, billed.treatment_id).await;
    assert_ne!(second["total_gross"], first["total_gross"]);
    let listed = app.get("/api/invoices?cancelled=true").await.json();
    let totals: Vec<&Value> = listed
        .as_array()
        .expect("a list")
        .iter()
        .map(|invoice| &invoice["total_gross"])
        .collect();
    assert_eq!(totals, vec![&second["total_gross"], &first["total_gross"]]);
}

/// Invoices from before the total was kept: filled in where the PDF still shows the treatment.
#[tokio::test]
async fn totals_are_filled_in_only_where_the_pdf_is_current() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let current = billable_treatment(&app, &pool).await;
    let changed = billable_treatment(&app, &pool).await;
    let current_invoice = release(&app, current.treatment_id).await;
    release(&app, changed.treatment_id).await;
    add_drug_line(&app, &changed, "20").await;
    sqlx::query("UPDATE invoice SET total_gross = NULL")
        .execute(&pool)
        .await
        .expect("as before migration 0056");

    let filled = k_vet_backend::api::invoices::fill_totals(&pool)
        .await
        .expect("fill");
    assert_eq!(filled, 1);
    let kept: Option<Decimal> =
        sqlx::query_scalar("SELECT total_gross FROM invoice WHERE treatment_id = $1")
            .bind(current.treatment_id)
            .fetch_one(&pool)
            .await
            .expect("total");
    assert_eq!(
        kept.map(|total| total.to_string()).as_deref(),
        current_invoice["total_gross"].as_str()
    );
    let unknown: Option<Decimal> =
        sqlx::query_scalar("SELECT total_gross FROM invoice WHERE treatment_id = $1")
            .bind(changed.treatment_id)
            .fetch_one(&pool)
            .await
            .expect("total");
    assert_eq!(unknown, None, "what it asked for is only on its PDF");
}

/// The PDF is what goes out, so an invoice is released only while it shows the treatment.
#[tokio::test]
async fn an_outdated_or_missing_pdf_is_not_released() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;
    let invoice = create_invoice(&app, billed.treatment_id).await;
    let id = invoice["id"].as_i64().unwrap_or_default();
    add_drug_line(&app, &billed, "20").await;

    let refused = accept(&app, id).await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(refused.json()["errors"][0]["message"], "invoice.pdfStale");

    create_invoice(&app, billed.treatment_id).await;
    sqlx::query("UPDATE invoice SET pdf_attachment_id = NULL WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .expect("a render that failed");
    let refused = accept(&app, id).await;
    assert_eq!(refused.json()["errors"][0]["message"], "invoice.pdfStale");

    create_invoice(&app, billed.treatment_id).await;
    assert_eq!(accept(&app, id).await.status, StatusCode::OK);
}

/// A PDF that cannot be made leaves the invoice without one, not with the old one looking
/// current; and an update with nothing left to bill is refused before anything is cancelled.
#[tokio::test]
async fn a_failed_render_and_an_emptied_treatment_leave_no_wrong_invoice() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;
    let invoice = create_invoice(&app, billed.treatment_id).await;
    let broken = TestApp::with_config(pool.clone(), |config| {
        config.invoice.typst_template = Some("/nowhere/invoice.typ".into());
    })
    .await;
    let failed = broken
        .post(
            &format!("/api/treatments/{}/invoice", billed.treatment_id),
            json!({ "note": "neu" }),
        )
        .await;
    assert_eq!(failed.status, StatusCode::INTERNAL_SERVER_ERROR);
    let after = app
        .get(&format!("/api/invoices/{}", invoice["id"]))
        .await
        .json();
    assert_eq!(after["note"], "neu");
    assert!(after["pdf_attachment_id"].is_null());

    let released = release(&app, billed.treatment_id).await;
    for line in line_ids(&app, billed.treatment_id).await {
        app.delete(&format!("/api/treatment-items/{line}")).await;
    }
    let refused = app
        .post(
            &format!("/api/treatments/{}/invoice", billed.treatment_id),
            json!({}),
        )
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(refused.json()["errors"][0]["message"], "invoice.noLines");
    let kept = app
        .get(&format!("/api/invoices/{}", released["id"]))
        .await
        .json();
    assert_eq!(kept["status"], "accepted");
}

/// Neither a free nor a negative position, and no lot that gives back what another takes twice.
#[tokio::test]
async fn factors_and_lot_quantities_are_positive() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let billed = billable_treatment(&app, &pool).await;
    let lines = line_ids(&app, billed.treatment_id).await;
    let refused = app
        .patch(
            &format!("/api/treatment-items/{}", lines[0]),
            json!({ "factor": "0" }),
        )
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(refused.json()["errors"][0]["field"], "factor");

    let other = common::seed_lot(&pool, billed.packaging_id, 1, dec("100"), None).await;
    let refused = app
        .post(
            &format!("/api/treatment-items/{}/lots", lines[1]),
            json!([
                { "lot_id": billed.lot_id, "quantity": "15" },
                { "lot_id": other, "quantity": "-5" }
            ]),
        )
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        refused.json()["errors"][0]["message"],
        "value.mustBePositive"
    );
}
