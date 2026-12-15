//! Wareneingänge kept while they are being entered (migration 0049, 2026-12-15): nothing typed
//! is lost, the drug's page lists what is unfinished, and booking one is booking an intake.

// Integration tests may panic on unexpected results — that is how a test reports failure.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
use crate::common;

use axum::http::StatusCode;
use common::TestApp;
use serde_json::{Value, json};

fn ok(response: &common::TestResponse) {
    assert_eq!(
        response.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&response.body)
    );
}

fn ids(list: &Value) -> Vec<i64> {
    list.as_array()
        .expect("a list")
        .iter()
        .map(|draft| draft["id"].as_i64().expect("an id"))
        .collect()
}

/// A batch typed and nothing else is kept, says what booking still needs, and is listed on its
/// drug's page — the current list price counts, so only the package count is missing.
#[tokio::test]
async fn an_intake_is_kept_from_the_first_field_and_says_what_is_missing() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let drug = common::seed_drug(&pool).await;

    let created = app
        .post(
            &format!("/api/packagings/{}/intake-drafts", drug.packaging_id),
            json!({ "batch_number": "CH-HALB" }),
        )
        .await;
    ok(&created);
    let draft = created.json();
    assert_eq!(draft["batch_number"], "CH-HALB");
    assert_eq!(draft["drug_id"], drug.drug_id);
    assert_eq!(draft["current_list_price_net"], "10.00");
    assert_eq!(draft["missing_fields"], json!(["packages_received"]));
    let id = draft["id"].as_i64().expect("an id");

    let patched = app
        .patch(
            &format!("/api/intake-drafts/{id}"),
            json!({ "packages_received": 2, "expiration_date": "2028-06-30" }),
        )
        .await;
    ok(&patched);
    let patched = patched.json();
    assert_eq!(patched["packages_received"], 2);
    assert_eq!(patched["batch_number"], "CH-HALB", "absent fields stay");
    assert_eq!(patched["missing_fields"], json!([]));

    // Emptied, the count is missing again; a value below one is refused at the field.
    let emptied = app
        .patch(
            &format!("/api/intake-drafts/{id}"),
            json!({ "packages_received": null }),
        )
        .await
        .json();
    assert_eq!(emptied["missing_fields"], json!(["packages_received"]));
    let refused = app
        .patch(
            &format!("/api/intake-drafts/{id}"),
            json!({ "packages_received": 0 }),
        )
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        refused
            .error_fields()
            .contains(&"packages_received".to_owned())
    );

    let listed = app
        .get(&format!("/api/drugs/{}/intake-drafts", drug.drug_id))
        .await;
    ok(&listed);
    assert_eq!(ids(&listed.json()), vec![id]);
    // Not stock: no lot, nothing remaining.
    let lots = app
        .get(&format!("/api/lots?drug_id={}&empty=true", drug.drug_id))
        .await
        .json();
    assert_eq!(lots, json!([]));
}

/// Booking makes the lot with everything entered — a typed list price moves the packaging's
/// price and the AMPreisV prices, as a direct intake does — and the draft is gone.
#[tokio::test]
async fn booking_a_draft_books_the_intake_and_removes_the_draft() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let drug = common::seed_drug(&pool).await;

    let id = app
        .post(
            &format!("/api/packagings/{}/intake-drafts", drug.packaging_id),
            json!({
                "arrival_date": "2026-12-14",
                "packages_received": 3,
                "batch_number": "CH-FERTIG",
                "expiration_date": "2029-01-31",
                "list_price_net": "12.00"
            }),
        )
        .await
        .json()["id"]
        .as_i64()
        .expect("an id");

    let lot = app
        .post(&format!("/api/intake-drafts/{id}/book"), json!({}))
        .await;
    ok(&lot);
    let lot = lot.json();
    assert_eq!(lot["packages_received"], 3);
    assert_eq!(lot["initial_quantity"], "300.00");
    assert_eq!(lot["batch_number"], "CH-FERTIG");
    assert_eq!(lot["expiration_date"], "2029-01-31");
    assert_eq!(lot["arrival_date"], "2026-12-14");

    let packagings = app
        .get(&format!("/api/drugs/{}/packagings", drug.drug_id))
        .await
        .json();
    let original = packagings
        .as_array()
        .and_then(|list| list.iter().find(|p| p["id"] == drug.packaging_id))
        .expect("the original");
    assert_eq!(original["list_price_net"], "12.00");
    assert_eq!(original["sales_price_net"], original["computed_price_net"]);

    assert_eq!(
        app.get(&format!("/api/intake-drafts/{id}")).await.status,
        StatusCode::NOT_FOUND
    );
    let listed = app
        .get(&format!("/api/drugs/{}/intake-drafts", drug.drug_id))
        .await
        .json();
    assert_eq!(listed, json!([]));
}

/// Without a package count there is nothing to book: refused, and nothing written — the draft
/// stays as it was. Without a typed price the current one is confirmed.
#[tokio::test]
async fn a_draft_without_packages_is_not_booked_and_the_current_price_stands() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let drug = common::seed_drug(&pool).await;
    let id = app
        .post(
            &format!("/api/packagings/{}/intake-drafts", drug.packaging_id),
            json!({ "batch_number": "CH-OHNE" }),
        )
        .await
        .json()["id"]
        .as_i64()
        .expect("an id");

    let refused = app
        .post(&format!("/api/intake-drafts/{id}/book"), json!({}))
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        refused
            .error_fields()
            .contains(&"packages_received".to_owned())
    );
    let lots = app
        .get(&format!("/api/lots?drug_id={}&empty=true", drug.drug_id))
        .await
        .json();
    assert_eq!(lots, json!([]));
    ok(&app.get(&format!("/api/intake-drafts/{id}")).await);

    app.patch(
        &format!("/api/intake-drafts/{id}"),
        json!({ "packages_received": 1 }),
    )
    .await;
    ok(&app
        .post(&format!("/api/intake-drafts/{id}/book"), json!({}))
        .await);
    let packagings = app
        .get(&format!("/api/drugs/{}/packagings", drug.drug_id))
        .await
        .json();
    let original = packagings
        .as_array()
        .and_then(|list| list.iter().find(|p| p["id"] == drug.packaging_id))
        .expect("the original");
    assert_eq!(original["list_price_net"], "10.00");
}

/// A draft is deleted on request, only an original takes one, and a packaging deleted takes its
/// drafts along.
#[tokio::test]
async fn drafts_are_deleted_and_only_originals_take_them() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let drug = common::seed_drug(&pool).await;
    let create = |packaging_id: i64| {
        let app = &app;
        async move {
            app.post(
                &format!("/api/packagings/{packaging_id}/intake-drafts"),
                json!({ "batch_number": "CH-WEG" }),
            )
            .await
        }
    };

    let id = create(drug.packaging_id).await.json()["id"]
        .as_i64()
        .expect("an id");
    assert_eq!(
        app.delete(&format!("/api/intake-drafts/{id}")).await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        app.delete(&format!("/api/intake-drafts/{id}")).await.status,
        StatusCode::NOT_FOUND
    );

    let subset = create(drug.subset_packaging_id).await;
    assert_eq!(subset.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(subset.error_fields().contains(&"packaging_id".to_owned()));

    create(drug.packaging_id).await;
    sqlx::query("DELETE FROM drug_packaging WHERE id = $1")
        .bind(drug.packaging_id)
        .execute(&pool)
        .await
        .expect("the packaging goes");
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM stock_intake_draft")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(left, 0);
}
