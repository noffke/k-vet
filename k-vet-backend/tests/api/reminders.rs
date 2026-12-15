//! "Mitbringen" (migration 0035): drugs to bring to a visit, taken into a position on the day,
//! and the day's Packliste.

// Integration tests may panic on unexpected results — that is how a test reports failure.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
use crate::common;

use axum::http::StatusCode;
use chrono::{DateTime, Local, TimeDelta, Utc};
use common::TestApp;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use sqlx::PgPool;

fn dec(value: &str) -> Decimal {
    Decimal::from_str_exact(value).expect("test literal is a decimal")
}

/// Noon of the server's today, `days` later: the same calendar day whatever the hour now.
fn noon(days: i64) -> DateTime<Utc> {
    (Local::now().date_naive() + TimeDelta::days(days))
        .and_hms_opt(12, 0, 0)
        .and_then(|noon| noon.and_local_timezone(Local).earliest())
        .expect("noon")
        .with_timezone(&Utc)
}

/// An appointment at `starts_at` with one animal on it; returns the appointment, its treatment
/// and the animal's record.
async fn visit(pool: &PgPool, starts_at: DateTime<Utc>) -> (i64, i64, i64) {
    let customer_id = common::seed_customer(pool).await;
    let patient_id = common::seed_patient(pool, customer_id).await;
    let appointment_id = common::seed_appointment(pool, starts_at).await;
    let (treatment_id, record_id) =
        common::seed_patient_treatment(pool, appointment_id, patient_id).await;
    (appointment_id, treatment_id, record_id)
}

async fn remind(app: &TestApp, appointment_id: i64, packaging_id: i64, quantity: &str) -> Value {
    let created = app
        .post(
            &format!("/api/appointments/{appointment_id}/reminders"),
            json!({ "drug_packaging_id": packaging_id, "quantity": quantity }),
        )
        .await;
    assert_eq!(
        created.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&created.body)
    );
    created.json()
}

/// A reminder is written as the vet picks it, changed and ticked off in place, and removed;
/// the positions close up. Nothing is dispensed by a reminder.
#[tokio::test]
async fn a_reminder_is_kept_changed_and_removed() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let drug = common::seed_drug(&pool).await;
    let lot = common::seed_lot(&pool, drug.packaging_id, 1, dec("100"), None).await;
    let (appointment_id, ..) = visit(&pool, noon(1)).await;

    let bottle = remind(&app, appointment_id, drug.packaging_id, "100").await;
    // Named by its Teilmenge, the drug is still its original pack, counted in ml.
    let subsets = remind(&app, appointment_id, drug.subset_packaging_id, "30").await;
    assert_eq!(bottle["name"], "Amoxicillin 100");
    assert_eq!(bottle["position"], 1);
    assert_eq!(subsets["position"], 2);
    assert_eq!(subsets["drug_packaging_id"], drug.packaging_id);
    assert_eq!(subsets["size"], "100.00");
    assert_eq!(subsets["unit"], "ml");
    assert_eq!(subsets["rule"]["step"], "10.00");
    assert!(subsets["taken_item_id"].is_null());
    assert_eq!(common::lot_remaining(&pool, lot).await, dec("100"));

    let changed = app
        .patch(
            &format!("/api/reminders/{}", subsets["id"]),
            json!({ "quantity": "20", "note": "  für Bello  ", "packed": true }),
        )
        .await
        .json();
    assert_eq!(changed["quantity"], "20.00");
    assert_eq!(changed["note"], "für Bello");
    assert_eq!(changed["packed"], true);
    let zero = app
        .patch(
            &format!("/api/reminders/{}", subsets["id"]),
            json!({ "quantity": "0" }),
        )
        .await;
    assert_eq!(zero.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(zero.error_fields(), vec!["quantity"]);
    // In the steps of the drug's 10 ml Teilmenge.
    let off_step = app
        .patch(
            &format!("/api/reminders/{}", subsets["id"]),
            json!({ "quantity": "25" }),
        )
        .await;
    assert_eq!(
        off_step.json()["errors"],
        json!([{ "field": "quantity", "message": "item.subsetStep" }])
    );

    // The appointment counts what is still to bring.
    let appointment = app
        .get(&format!("/api/appointments/{appointment_id}"))
        .await
        .json();
    assert_eq!(appointment["reminder_count"], 2);

    let removed = app
        .delete(&format!("/api/reminders/{}", bottle["id"]))
        .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT);
    let left = app
        .get(&format!("/api/appointments/{appointment_id}/reminders"))
        .await
        .json();
    assert_eq!(left.as_array().map(Vec::len), Some(1));
    assert_eq!(left[0]["position"], 1);

    // Only what the picker offers can be reminded of.
    sqlx::query("UPDATE drug_packaging SET archived = true WHERE id = $1")
        .bind(drug.packaging_id)
        .execute(&pool)
        .await
        .expect("archive the bottle");
    let archived = app
        .post(
            &format!("/api/appointments/{appointment_id}/reminders"),
            json!({ "drug_packaging_id": drug.packaging_id }),
        )
        .await;
    assert_eq!(archived.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        archived.json()["errors"][0]["message"],
        "reminder.drugUnavailable"
    );
}

/// On the day the reminder becomes a position: on the visit's animal, dispensed from the lots
/// as if picked. Once only; beyond the stock it is refused and stays a reminder.
#[tokio::test]
async fn a_reminder_is_taken_into_a_position() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let drug = common::seed_drug(&pool).await;
    let lot = common::seed_lot(&pool, drug.packaging_id, 1, dec("100"), None).await;
    let (appointment_id, treatment_id, record_id) = visit(&pool, noon(0)).await;
    let reminder = remind(&app, appointment_id, drug.subset_packaging_id, "30").await;
    let too_much = remind(&app, appointment_id, drug.subset_packaging_id, "80").await;
    // Counted together (2026-12-14): with the 30 ml before it, the 80 ml want 110 of the 100.
    assert_eq!(too_much["stock_short"], true, "30 + 80 ml of 100");
    assert_eq!(amount(&too_much["needed"]), dec("110"));

    let taken = app
        .post(
            &format!("/api/reminders/{}/take", reminder["id"]),
            json!({}),
        )
        .await;
    assert_eq!(
        taken.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&taken.body)
    );
    let taken = taken.json();
    let lines = app
        .get(&format!("/api/treatments/{treatment_id}/items"))
        .await
        .json();
    assert_eq!(lines.as_array().map(Vec::len), Some(1));
    assert_eq!(taken["taken_item_id"], lines[0]["id"]);
    assert_eq!(lines[0]["patient_treatment_id"], record_id);
    assert_eq!(lines[0]["quantity"], "30.00");
    assert_eq!(common::lot_remaining(&pool, lot).await, dec("70"));

    let again = app
        .post(
            &format!("/api/reminders/{}/take", reminder["id"]),
            json!({}),
        )
        .await;
    assert_eq!(again.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        again.json()["errors"][0]["message"],
        "reminder.alreadyTaken"
    );

    // 80 ml are no longer there: refused with the picker's reason, nothing written.
    let reminders = app
        .get(&format!("/api/appointments/{appointment_id}/reminders"))
        .await
        .json();
    assert_eq!(reminders[1]["stock_short"], true);
    let short = app
        .post(
            &format!("/api/reminders/{}/take", too_much["id"]),
            json!({ "patient_treatment_id": record_id }),
        )
        .await;
    assert_eq!(short.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(short.json()["errors"][0]["message"], "item.stockShort");
    let after = app
        .get(&format!("/api/appointments/{appointment_id}/reminders"))
        .await
        .json();
    assert!(after[1]["taken_item_id"].is_null());
    assert_eq!(common::lot_remaining(&pool, lot).await, dec("70"));

    // The position removed again, the reminder is one again.
    app.delete(&format!("/api/treatment-items/{}", lines[0]["id"]))
        .await;
    let back = app
        .get(&format!("/api/appointments/{appointment_id}/reminders"))
        .await
        .json();
    assert!(back[0]["taken_item_id"].is_null());
    assert_eq!(common::lot_remaining(&pool, lot).await, dec("100"));
}

/// Released, the invoice no longer holds the positions (2026-11-22): a reminder still becomes
/// one, and the PDF then shows as outdated.
#[tokio::test]
async fn a_released_invoice_still_takes_a_reminder() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let drug = common::seed_drug(&pool).await;
    common::seed_lot(&pool, drug.packaging_id, 1, dec("100"), None).await;
    let service_id = common::seed_got_service(&pool).await;
    let (appointment_id, treatment_id, _) = visit(&pool, noon(0)).await;
    app.post(
        &format!("/api/treatments/{treatment_id}/items"),
        json!({ "kind": "service", "service_id": service_id, "quantity": "1" }),
    )
    .await;
    let invoice = app
        .post(
            &format!("/api/treatments/{treatment_id}/invoice"),
            json!({}),
        )
        .await
        .json();
    app.post(
        &format!("/api/invoices/{}/accept", invoice["id"]),
        json!({ "recipient_emails": [], "send_at": Utc::now(), "template": "Standard" }),
    )
    .await;
    let reminder = remind(&app, appointment_id, drug.subset_packaging_id, "10").await;

    let taken = app
        .post(
            &format!("/api/reminders/{}/take", reminder["id"]),
            json!({}),
        )
        .await;
    assert_eq!(
        taken.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&taken.body)
    );
}

/// The Packliste adds up a day's open reminders per drug, in base units, and checks them against
/// the shelf, and lists them visit by visit, in time order. Other days and reminders already
/// taken are not on it.
#[tokio::test]
async fn the_packing_list_adds_up_the_day() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let drug = common::seed_drug(&pool).await;
    common::seed_lot(&pool, drug.packaging_id, 1, dec("100"), None).await;
    let (late, ..) = visit(&pool, noon(0) + TimeDelta::hours(3)).await;
    let (early, ..) = visit(&pool, noon(0) - TimeDelta::hours(2)).await;
    let (tomorrow, ..) = visit(&pool, noon(1)).await;

    remind(&app, late, drug.subset_packaging_id, "40").await;
    remind(&app, early, drug.subset_packaging_id, "30").await;
    remind(&app, early, drug.packaging_id, "100").await;
    remind(&app, tomorrow, drug.packaging_id, "500").await;
    let taken = remind(&app, late, drug.subset_packaging_id, "10").await;
    app.post(&format!("/api/reminders/{}/take", taken["id"]), json!({}))
        .await;

    let today = Local::now().date_naive();
    let list = app
        .get(&format!("/api/packing-list?date={today}"))
        .await
        .json();
    assert_eq!(list["date"], today.to_string());

    // 40 + 30 + 100 ml need 170 ml; 90 are left after the one taken.
    let totals = list["totals"].as_array().expect("totals");
    assert_eq!(totals.len(), 1, "{totals:?}");
    assert_eq!(totals[0]["drug_packaging_id"], drug.packaging_id);
    assert_eq!(totals[0]["quantity"], "170.00");
    assert_eq!(totals[0]["size"], "100.00");
    assert_eq!(totals[0]["in_stock"], "90.00");
    assert_eq!(totals[0]["short"], true);

    let visits = list["appointments"].as_array().expect("appointments");
    let order: Vec<i64> = visits
        .iter()
        .map(|visit| visit["appointment_id"].as_i64().unwrap())
        .collect();
    assert_eq!(order, [early, late]);
    assert_eq!(visits[0]["reminders"].as_array().map(Vec::len), Some(2));
    assert_eq!(
        visits[1]["reminders"].as_array().map(Vec::len),
        Some(1),
        "the taken one is not on it"
    );
    assert!(!visits[0]["patients"].as_array().unwrap().is_empty());

    // Tomorrow's own list holds only tomorrow's five bottles, more than the shelf has.
    let tomorrow_list = app
        .get(&format!(
            "/api/packing-list?date={}",
            today + TimeDelta::days(1)
        ))
        .await
        .json();
    assert_eq!(tomorrow_list["totals"][0]["quantity"], "500.00");
    assert_eq!(tomorrow_list["totals"][0]["short"], true, "500 ml of 90");
}

/// The reminder of an appointment that has exactly one.
async fn only_reminder(app: &TestApp, appointment_id: i64) -> Value {
    let list = app
        .get(&format!("/api/appointments/{appointment_id}/reminders"))
        .await
        .json();
    assert_eq!(list.as_array().map(Vec::len), Some(1), "{list}");
    list[0].clone()
}

fn amount(value: &Value) -> Decimal {
    dec(value.as_str().expect("a decimal string"))
}

/// Mitbringen is counted across the coming visits (2026-12-14), the earliest first: two visits
/// wanting the shelf's whole stock each — the earlier one is covered, the later one is short.
/// A visit that is over takes nothing any more; an undated stub comes last.
#[tokio::test]
async fn the_stock_is_counted_across_the_coming_visits_earliest_first() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let drug = common::seed_drug(&pool).await;
    common::seed_lot(&pool, drug.packaging_id, 1, dec("20"), None).await;
    let (monday, _, _) = visit(&pool, noon(1)).await;
    let (tuesday, _, _) = visit(&pool, noon(2)).await;
    remind(&app, monday, drug.packaging_id, "20").await;
    remind(&app, tuesday, drug.packaging_id, "20").await;

    let first = only_reminder(&app, monday).await;
    assert_eq!(first["stock_short"], false, "{first}");
    assert_eq!(amount(&first["needed"]), dec("20"));
    let second = only_reminder(&app, tuesday).await;
    assert_eq!(second["stock_short"], true, "{second}");
    assert_eq!(amount(&second["needed"]), dec("40"));
    assert_eq!(amount(&second["in_stock"]), dec("20"));

    // Monday's visit moved behind Tuesday's: Tuesday comes first now, and is the one covered.
    sqlx::query("UPDATE appointment SET starts_at = $2 WHERE id = $1")
        .bind(monday)
        .bind(noon(3))
        .execute(&pool)
        .await
        .expect("moved");
    assert_eq!(only_reminder(&app, tuesday).await["stock_short"], false);
    assert_eq!(only_reminder(&app, monday).await["stock_short"], true);

    // A visit that is over wants nothing of the shelf any more; checked on its own, it fits.
    let (past, _, _) = visit(&pool, noon(-2)).await;
    remind(&app, past, drug.packaging_id, "20").await;
    assert_eq!(only_reminder(&app, past).await["stock_short"], false);
    assert_eq!(only_reminder(&app, tuesday).await["stock_short"], false);

    // A stub without a date waits behind every dated visit.
    let stub = app.post("/api/appointments", json!({})).await.id();
    remind(&app, stub, drug.packaging_id, "10").await;
    let undated = only_reminder(&app, stub).await;
    assert_eq!(undated["stock_short"], true, "{undated}");
    assert_eq!(amount(&undated["needed"]), dec("50"));
    assert_eq!(only_reminder(&app, tuesday).await["stock_short"], false);
}

/// The Termine list's chip says what is short (2026-12-14): the appointment carries the drugs to
/// bring the stock does not cover — counted with the visits before it — and not those it does.
#[tokio::test]
async fn an_appointment_names_what_the_stock_does_not_cover() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let drug = common::seed_drug(&pool).await;
    common::seed_lot(&pool, drug.packaging_id, 1, dec("20"), None).await;
    let (monday, _, _) = visit(&pool, noon(1)).await;
    let (tuesday, _, _) = visit(&pool, noon(2)).await;
    remind(&app, monday, drug.packaging_id, "20").await;
    remind(&app, tuesday, drug.packaging_id, "20").await;

    let covered = app.get(&format!("/api/appointments/{monday}")).await.json();
    assert_eq!(covered["short_reminders"], json!([]), "{covered}");
    let short = app
        .get(&format!("/api/appointments/{tuesday}"))
        .await
        .json();
    let missing = short["short_reminders"].as_array().expect("a list").clone();
    assert_eq!(missing.len(), 1, "{short}");
    assert!(
        missing[0]["name"]
            .as_str()
            .is_some_and(|name| !name.is_empty())
    );
    assert_eq!(amount(&missing[0]["quantity"]), dec("20"));
    assert_eq!(missing[0]["unit"], "ml");

    // The list says the same, for the chip.
    let listed = app.get("/api/appointments?when=upcoming").await.json();
    let row = listed
        .as_array()
        .expect("a list")
        .iter()
        .find(|row| row["id"] == tuesday)
        .expect("Tuesday's visit is listed")
        .clone();
    assert_eq!(row["short_reminders"].as_array().map(Vec::len), Some(1));
}

/// The dashboard's "Für Mitbringen bestellen" (2026-12-14): what the coming visits want more of
/// than the shelf holds, from the first visit it falls short for — and gone once a Wareneingang
/// covers it, together with the chip's warning.
#[tokio::test]
async fn what_to_order_for_mitbringen_is_on_the_dashboard_until_booked_in() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let drug = common::seed_drug(&pool).await;
    common::seed_lot(&pool, drug.packaging_id, 1, dec("20"), None).await;
    let (monday, _, _) = visit(&pool, noon(1)).await;
    let (tuesday, _, _) = visit(&pool, noon(2)).await;
    remind(&app, monday, drug.packaging_id, "20").await;
    remind(&app, tuesday, drug.packaging_id, "20").await;
    // Each visit is its animal's owner's, as the appointment says.
    let owner = |appointment: Value| appointment["customer_name"].clone();
    let monday_owner = owner(app.get(&format!("/api/appointments/{monday}")).await.json());
    let tuesday_owner = owner(
        app.get(&format!("/api/appointments/{tuesday}"))
            .await
            .json(),
    );
    assert!(tuesday_owner.is_string(), "a customer to name");

    let dashboard = app.get("/api/dashboard").await.json();
    let to_order = dashboard["reminders_to_order"]
        .as_array()
        .expect("a list")
        .clone();
    assert_eq!(to_order.len(), 1, "{dashboard}");
    assert_eq!(to_order[0]["drug_id"], drug.drug_id);
    assert_eq!(amount(&to_order[0]["in_stock"]), dec("20"));
    assert_eq!(amount(&to_order[0]["needed"]), dec("40"));
    assert_eq!(amount(&to_order[0]["missing"]), dec("20"));
    let first: DateTime<Utc> = to_order[0]["first_needed_at"]
        .as_str()
        .and_then(|at| at.parse().ok())
        .expect("a time");
    assert_eq!(
        first,
        noon(2),
        "Tuesday is the first visit it falls short for"
    );
    // Whom it is for: both visits, in the order the stock is counted — Monday covered, Tuesday
    // not — with the customer and the animals (2026-12-15).
    let visits = to_order[0]["visits"]
        .as_array()
        .expect("the visits")
        .clone();
    assert_eq!(visits.len(), 2, "{dashboard}");
    assert_eq!(visits[0]["appointment_id"], monday);
    assert_eq!(visits[0]["short"], false);
    assert_eq!(visits[0]["customer_name"], monday_owner);
    assert_eq!(visits[1]["appointment_id"], tuesday);
    assert_eq!(visits[1]["short"], true);
    assert_eq!(visits[1]["customer_name"], tuesday_owner);
    assert_eq!(visits[1]["patient_names"], json!(["Bello"]));
    assert_eq!(amount(&visits[1]["quantity"]), dec("20"));

    // A bottle booked in: enough for both, nothing to order, no chip to warn.
    let intake = app
        .post(
            &format!("/api/packagings/{}/stock-intakes", drug.packaging_id),
            json!({ "packages_received": 1, "batch_number": "CH-NACHSCHUB" }),
        )
        .await;
    assert!(
        intake.status.is_success(),
        "{}",
        String::from_utf8_lossy(&intake.body)
    );
    let dashboard = app.get("/api/dashboard").await.json();
    assert_eq!(dashboard["reminders_to_order"], json!([]), "{dashboard}");
    let appointment = app
        .get(&format!("/api/appointments/{tuesday}"))
        .await
        .json();
    assert_eq!(appointment["short_reminders"], json!([]));
}
