//! Suppliers, manufacturers, drugs and the AMPreisV price computation (T052, T053).

// Integration tests may panic on unexpected results — that is how a test reports failure.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
use crate::common;

use axum::http::StatusCode;
use common::TestApp;
use serde_json::{Value, json};

/// A complete supplier and manufacturer, created through the API.
async fn address_book(app: &TestApp) -> (i64, i64) {
    let supplier = app.post_empty("/api/suppliers").await.id();
    app.patch(
        &format!("/api/suppliers/{supplier}"),
        json!({ "name": "Großhandel GmbH", "addr_street": "Lagerweg 2", "addr_zip": "10115",
                "addr_city": "Berlin" }),
    )
    .await;
    let manufacturer = app.post_empty("/api/manufacturers").await.id();
    app.patch(
        &format!("/api/manufacturers/{manufacturer}"),
        json!({ "name": "Pharma AG" }),
    )
    .await;
    (supplier, manufacturer)
}

/// A complete drug with an original packaging (100 ml at 10.00 EUR net, 19 % VAT).
async fn drug_with_original(app: &TestApp, supplier: i64, manufacturer: i64) -> (i64, i64) {
    let drug_id = app.post_empty("/api/drugs").await.id();
    app.patch(
        &format!("/api/drugs/{drug_id}"),
        json!({ "name": "Amoxicillin 100", "manufacturer_id": manufacturer, "vat_percent": "19.000" }),
    )
    .await;
    let packaging_id = app
        .post(
            &format!("/api/drugs/{drug_id}/packagings"),
            json!({ "kind": "original" }),
        )
        .await
        .id();
    app.patch(
        &format!("/api/packagings/{packaging_id}"),
        json!({ "unit": "ml", "quantity": "100", "list_price_net": "10.00",
                "supplier_id": supplier }),
    )
    .await;
    (drug_id, packaging_id)
}

fn packaging(packagings: &Value, id: i64) -> &Value {
    packagings
        .as_array()
        .and_then(|items| items.iter().find(|item| item["id"] == id))
        .expect("the packaging is listed")
}

#[tokio::test]
async fn address_book_entries_complete_with_their_name() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool).await;

    let created = app.post_empty("/api/suppliers").await;
    assert_eq!(created.json()["draft"], true);
    assert_eq!(created.json()["missing_fields"], json!(["name"]));

    let named = app
        .patch(
            &format!("/api/suppliers/{}", created.id()),
            json!({ "name": "Großhandel GmbH" }),
        )
        .await
        .json();
    assert_eq!(named["draft"], false);
    assert_eq!(named["has_address"], false, "the address stays optional");

    let addressed = app
        .patch(
            &format!("/api/suppliers/{}", created.id()),
            json!({ "addr_street": "Lagerweg 2", "addr_zip": "10115", "addr_city": "Berlin" }),
        )
        .await
        .json();
    assert_eq!(addressed["has_address"], true);
}

#[tokio::test]
async fn manufacturers_behave_like_suppliers_and_archive() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool).await;
    let id = app.post_empty("/api/manufacturers").await.id();
    app.patch(
        &format!("/api/manufacturers/{id}"),
        json!({ "name": "Pharma AG" }),
    )
    .await;

    app.post_empty(&format!("/api/manufacturers/{id}/archive"))
        .await;
    assert_eq!(
        app.get("/api/manufacturers")
            .await
            .json()
            .as_array()
            .map(Vec::len),
        Some(0),
        "archived entries are hidden by default"
    );
    app.post_empty(&format!("/api/manufacturers/{id}/unarchive"))
        .await;
    assert_eq!(
        app.get("/api/manufacturers")
            .await
            .json()
            .as_array()
            .map(Vec::len),
        Some(1)
    );
}

#[tokio::test]
async fn a_drug_completes_with_name_manufacturer_and_vat() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool).await;
    let (_, manufacturer) = address_book(&app).await;

    let created = app.post_empty("/api/drugs").await;
    assert_eq!(
        created.json()["missing_fields"],
        json!(["name", "manufacturer_id", "vat_percent"])
    );

    let complete = app
        .patch(
            &format!("/api/drugs/{}", created.id()),
            json!({ "name": "Amoxicillin 100", "manufacturer_id": manufacturer,
                    "vat_percent": "19.000", "narcotic": true, "refrigerate": true }),
        )
        .await
        .json();

    assert_eq!(complete["draft"], false);
    assert_eq!(complete["manufacturer_name"], "Pharma AG");
    assert_eq!(
        complete["narcotic"], true,
        "the flags are informational but stored"
    );
    assert_eq!(complete["refrigerate"], true);
    assert_eq!(complete["in_stock"], "0");
}

#[tokio::test]
async fn the_sales_price_of_an_original_packaging_is_computed_per_ampreisv() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool).await;
    let (supplier, manufacturer) = address_book(&app).await;
    let (drug_id, packaging_id) = drug_with_original(&app, supplier, manufacturer).await;

    let packagings = app
        .get(&format!("/api/drugs/{drug_id}/packagings"))
        .await
        .json();
    let original = packaging(&packagings, packaging_id);

    // § 3(3) band 8.68–12.14 → 48 %: 10.00 + 4.80 = 14.80 net, shown as 17.61 gross at 19 %.
    assert_eq!(original["sales_price_net"], "14.80");
    assert_eq!(original["sales_price_gross"], "17.61");
    assert_eq!(original["computed_price_net"], "14.80");
    assert_eq!(original["price_overridden"], false);
    assert_eq!(
        original["draft"], false,
        "computing the price completes the packaging"
    );
    assert_eq!(original["supplier_name"], "Großhandel GmbH");

    // issues.md 5: the drug list quotes that same gross price, so the vet can read a figure to a
    // customer on the phone without opening the drug.
    let drug = app.get(&format!("/api/drugs/{drug_id}")).await.json();
    assert_eq!(drug["original_price_gross"], "17.61");
}

/// A unit is one of the fixed list (migration 0051): a word outside it is refused and changes
/// nothing, rather than coming back as a unit nobody can pluralise.
#[tokio::test]
async fn a_packaging_takes_only_a_unit_of_the_list() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let (supplier, manufacturer) = address_book(&app).await;
    let (_, original) = drug_with_original(&app, supplier, manufacturer).await;

    let refused = app
        .patch(
            &format!("/api/packagings/{original}"),
            json!({ "unit": "Furlong" }),
        )
        .await;
    assert!(refused.status.is_client_error(), "{}", refused.status);
    let unit: Option<String> =
        sqlx::query_scalar("SELECT unit::text FROM drug_packaging WHERE id = $1")
            .bind(original)
            .fetch_one(&pool)
            .await
            .expect("the packaging");
    assert_eq!(unit.as_deref(), Some("ml"), "unchanged");

    let taken = app
        .patch(
            &format!("/api/packagings/{original}"),
            json!({ "unit": "tablet" }),
        )
        .await;
    assert_eq!(taken.status, StatusCode::OK);
    assert_eq!(taken.json()["unit"], "tablet");
}

#[tokio::test]
async fn a_subset_derives_its_list_price_and_carries_the_teilmengenzuschlag() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool).await;
    let (supplier, manufacturer) = address_book(&app).await;
    let (drug_id, _) = drug_with_original(&app, supplier, manufacturer).await;

    let subset_id = app
        .post(
            &format!("/api/drugs/{drug_id}/packagings"),
            json!({ "kind": "subset" }),
        )
        .await
        .id();
    let created = app
        .patch(
            &format!("/api/packagings/{subset_id}"),
            json!({ "unit": "ml", "quantity": "10" }),
        )
        .await;
    assert_eq!(
        created.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&created.body)
    );

    let packagings = app
        .get(&format!("/api/drugs/{drug_id}/packagings"))
        .await
        .json();
    let subset = packaging(&packagings, subset_id);

    // § 4: pro-rata basis 1.00 → +100 % → 2.00 net, shown as 2.38 gross.
    assert_eq!(
        subset["list_price_net"], "1.00",
        "derived pro rata, not typed"
    );
    assert_eq!(subset["sales_price_net"], "2.00");
    assert_eq!(subset["sales_price_gross"], "2.38");
    assert_eq!(subset["draft"], false, "a subset needs no supplier");
    assert!(subset["supplier_id"].is_null());
}

#[tokio::test]
async fn changing_the_purchase_price_or_vat_moves_every_computed_price() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool).await;
    let (supplier, manufacturer) = address_book(&app).await;
    let (drug_id, packaging_id) = drug_with_original(&app, supplier, manufacturer).await;
    let subset_id = app
        .post(
            &format!("/api/drugs/{drug_id}/packagings"),
            json!({ "kind": "subset" }),
        )
        .await
        .id();
    app.patch(
        &format!("/api/packagings/{subset_id}"),
        json!({ "unit": "ml", "quantity": "10" }),
    )
    .await;

    // A new purchase price: 40.00 → § 3(3) 30 % → 52.00 net → 61.88 gross,
    // and the 10 ml subset follows to basis 4.00 → 8.00 net → 9.52 gross.
    app.patch(
        &format!("/api/packagings/{packaging_id}"),
        json!({ "list_price_net": "40.00" }),
    )
    .await;
    let packagings = app
        .get(&format!("/api/drugs/{drug_id}/packagings"))
        .await
        .json();
    // § 3(3) band 35.95–543.91 → 30 %: 40.00 + 12.00 = 52.00 net, 61.88 gross.
    assert_eq!(
        packaging(&packagings, packaging_id)["sales_price_net"],
        "52.00"
    );
    assert_eq!(
        packaging(&packagings, packaging_id)["sales_price_gross"],
        "61.88"
    );
    assert_eq!(packaging(&packagings, subset_id)["list_price_net"], "4.00");
    // § 4: basis 4.00 → +100 % → 8.00 net, 9.52 gross.
    assert_eq!(packaging(&packagings, subset_id)["sales_price_net"], "8.00");
    assert_eq!(
        packaging(&packagings, subset_id)["sales_price_gross"],
        "9.52"
    );

    // A VAT change moves what the customer pays, not what the practice earns. This is the
    // concrete pay-off of storing net: while prices were stored gross, dropping 19 % to 7 %
    // silently cut the margin, because the stored figure had the old rate baked into it.
    app.patch(
        &format!("/api/drugs/{drug_id}"),
        json!({ "vat_percent": "7.000" }),
    )
    .await;
    let packagings = app
        .get(&format!("/api/drugs/{drug_id}/packagings"))
        .await
        .json();
    assert_eq!(
        packaging(&packagings, packaging_id)["sales_price_net"],
        "52.00",
        "the AMPreisV net price is unaffected by the tax rate"
    );
    assert_eq!(
        packaging(&packagings, packaging_id)["sales_price_gross"],
        "55.64"
    );
    assert_eq!(packaging(&packagings, subset_id)["sales_price_net"], "8.00");
    assert_eq!(
        packaging(&packagings, subset_id)["sales_price_gross"],
        "8.56"
    );
}

#[tokio::test]
async fn a_manual_price_wins_until_it_is_cleared() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool).await;
    let (supplier, manufacturer) = address_book(&app).await;
    let (drug_id, packaging_id) = drug_with_original(&app, supplier, manufacturer).await;

    let overridden = app
        .patch(
            &format!("/api/packagings/{packaging_id}"),
            json!({ "sales_price_net": "19.99" }),
        )
        .await
        .json();
    assert_eq!(overridden["sales_price_net"], "19.99");
    assert_eq!(overridden["price_overridden"], true);
    assert_eq!(
        overridden["computed_price_net"], "14.80",
        "the computed price stays visible next to the manual one"
    );

    // A later purchase-price change must not silently overwrite the vet's price.
    app.patch(
        &format!("/api/packagings/{packaging_id}"),
        json!({ "list_price_net": "40.00" }),
    )
    .await;
    let packagings = app
        .get(&format!("/api/drugs/{drug_id}/packagings"))
        .await
        .json();
    assert_eq!(
        packaging(&packagings, packaging_id)["sales_price_net"],
        "19.99"
    );
    assert_eq!(
        packaging(&packagings, packaging_id)["computed_price_net"],
        "52.00",
        "AMPreisV keeps computing alongside, so the vet can compare"
    );

    // Clearing the override hands the price back to AMPreisV.
    let restored = app
        .patch(
            &format!("/api/packagings/{packaging_id}"),
            json!({ "sales_price_net": null }),
        )
        .await
        .json();
    assert_eq!(restored["price_overridden"], false);
    assert_eq!(restored["sales_price_net"], "52.00");
    assert_eq!(restored["sales_price_gross"], "61.88");
}

#[tokio::test]
async fn a_drug_has_at_most_one_original_packaging() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool).await;
    let (supplier, manufacturer) = address_book(&app).await;
    let (drug_id, _) = drug_with_original(&app, supplier, manufacturer).await;

    let second = app
        .post(
            &format!("/api/drugs/{drug_id}/packagings"),
            json!({ "kind": "original" }),
        )
        .await;

    assert!(
        second.status == StatusCode::CONFLICT || second.status == StatusCode::UNPROCESSABLE_ENTITY,
        "the partial unique index rejects a second original, got {}",
        second.status
    );
}

#[tokio::test]
async fn the_price_preview_answers_before_anything_is_saved() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool).await;

    let original: Value = app
        .post(
            "/api/pricing/preview",
            json!({ "kind": "original", "list_price_net": "10.00", "vat_percent": "19.000" }),
        )
        .await
        .json();
    assert_eq!(original["basis_net"], "10.00");
    assert_eq!(original["surcharge"], "4.80");
    assert_eq!(original["gross"], "17.61");
    assert!(
        original["rule"]
            .as_str()
            .unwrap_or_default()
            .contains("§ 3"),
        "the preview names the rule it applied: {original:?}"
    );

    let subset: Value = app
        .post(
            "/api/pricing/preview",
            json!({ "kind": "subset", "list_price_net": "10.00", "vat_percent": "19.000",
                    "original_quantity": "100", "subset_quantity": "10" }),
        )
        .await
        .json();
    assert_eq!(subset["basis_net"], "1.00");
    assert_eq!(subset["gross"], "2.38");
    assert!(subset["rule"].as_str().unwrap_or_default().contains("§ 4"));
}

#[tokio::test]
async fn drugs_report_their_derived_stock() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let seeded = common::seed_drug(&pool).await;
    app.post(
        &format!("/api/packagings/{}/stock-intakes", seeded.packaging_id),
        json!({ "packages_received": 2 }),
    )
    .await;

    let drug = app
        .get(&format!("/api/drugs/{}", seeded.drug_id))
        .await
        .json();
    assert_eq!(
        drug["in_stock"], "200.00",
        "two 100 ml packages on the shelf"
    );
}

#[tokio::test]
async fn drugs_can_be_searched_by_name_manufacturer_and_approval_number() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool).await;
    let (supplier, manufacturer) = address_book(&app).await;
    let (drug_id, _) = drug_with_original(&app, supplier, manufacturer).await;
    app.patch(
        &format!("/api/drugs/{drug_id}"),
        json!({ "approval_number": "12345.00.00" }),
    )
    .await;

    for term in ["Amoxi", "Pharma", "12345"] {
        let found = app.get(&format!("/api/drugs?q={term}")).await.json();
        assert_eq!(
            found.as_array().map(Vec::len),
            Some(1),
            "searching for `{term}` finds the drug"
        );
    }
    assert_eq!(
        app.get("/api/drugs?q=Nichtvorhanden")
            .await
            .json()
            .as_array()
            .map(Vec::len),
        Some(0)
    );
}

/// A drug is marked as a euthanasia preparation on its own page; the mark is what a release
/// reads to set the date of death (tests/invoices.rs).
#[tokio::test]
async fn a_drug_can_be_marked_as_a_euthanasia_preparation() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool).await;
    let (supplier, manufacturer) = address_book(&app).await;
    let (drug_id, _) = drug_with_original(&app, supplier, manufacturer).await;

    let drug = app.get(&format!("/api/drugs/{drug_id}")).await.json();
    assert_eq!(drug["euthanasia"], false);
    let marked = app
        .patch(
            &format!("/api/drugs/{drug_id}"),
            json!({ "euthanasia": true }),
        )
        .await
        .json();
    assert_eq!(marked["euthanasia"], true);
    let unmarked = app
        .patch(
            &format!("/api/drugs/{drug_id}"),
            json!({ "euthanasia": false }),
        )
        .await
        .json();
    assert_eq!(unmarked["euthanasia"], false);
}

/// An antibiotic is marked on the drug's page — informational, it changes nothing else.
#[tokio::test]
async fn a_drug_can_be_marked_as_an_antibiotic() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool).await;
    let (supplier, manufacturer) = address_book(&app).await;
    let (drug_id, _) = drug_with_original(&app, supplier, manufacturer).await;

    let drug = app.get(&format!("/api/drugs/{drug_id}")).await.json();
    assert_eq!(drug["antibiotic"], false);
    let marked = app
        .patch(
            &format!("/api/drugs/{drug_id}"),
            json!({ "antibiotic": true }),
        )
        .await
        .json();
    assert_eq!(marked["antibiotic"], true);
    assert_eq!(
        marked["original_price_gross"], drug["original_price_gross"],
        "the mark moves no price"
    );
    let reloaded = app.get(&format!("/api/drugs/{drug_id}")).await.json();
    assert_eq!(reloaded["antibiotic"], true);
}

/// Marking a drug as a Humanpräparat switches it to § 3 Abs. 1 Satz 2 and reprices the catalogue.
#[tokio::test]
async fn a_human_preparation_switches_the_ampreisv_rule() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool).await;
    let (supplier, manufacturer) = address_book(&app).await;
    let (drug_id, packaging_id) = drug_with_original(&app, supplier, manufacturer).await;

    // Listed at 10,00 €: the veterinary bands give 48 % → 14,80 € net.
    let before = app
        .get(&format!("/api/drugs/{drug_id}/packagings"))
        .await
        .json();
    assert_eq!(packaging(&before, packaging_id)["sales_price_net"], "14.80");

    let flagged = app
        .patch(
            &format!("/api/drugs/{drug_id}"),
            json!({ "human_drug": true }),
        )
        .await
        .json();
    assert_eq!(flagged["human_drug"], true);

    // § 3 Abs. 1 Satz 2: 3 % + 8,10 € → 8,40 € surcharge → 18,40 € net.
    let after = app
        .get(&format!("/api/drugs/{drug_id}/packagings"))
        .await
        .json();
    assert_eq!(
        packaging(&after, packaging_id)["sales_price_net"],
        "18.40",
        "the whole catalogue reprices when the flag flips",
    );
}

/// The configured floor lifts a cheap human Teilmenge to its share of the pack.
///
/// This is the switch's whole purpose, exercised through the real API rather than the pure
/// function, so the config actually reaches the price.
#[tokio::test]
async fn the_configured_floor_lifts_a_cheap_human_teilmenge() {
    let db = common::database().await;
    let pool = db.pool();
    for (floor, expected) in [(false, "1.00"), (true, "4.57")] {
        let app = TestApp::with_config(pool.clone(), |config| {
            config.pharmacy.subset_never_below_proportional = floor;
        })
        .await;
        let (supplier, manufacturer) = address_book(&app).await;
        let drug = app.post("/api/drugs", json!({})).await.json();
        let drug_id = drug["id"].as_i64().expect("drug id");
        app.patch(
            &format!("/api/drugs/{drug_id}"),
            json!({
                "name": format!("Humanpräparat {floor}"),
                "manufacturer_id": manufacturer,
                "vat_percent": "19.000",
                "human_drug": true,
            }),
        )
        .await;

        let original = app
            .post(
                &format!("/api/drugs/{drug_id}/packagings"),
                json!({ "kind": "original" }),
            )
            .await
            .json();
        app.patch(
            &format!("/api/packagings/{}", original["id"]),
            json!({ "unit": "ml", "quantity": "10", "list_price_net": "1.00",
                    "supplier_id": supplier }),
        )
        .await;

        let subset = app
            .post(
                &format!("/api/drugs/{drug_id}/packagings"),
                json!({ "kind": "subset" }),
            )
            .await
            .json();
        let subset_id = subset["id"].as_i64().expect("subset id");
        app.patch(
            &format!("/api/packagings/{subset_id}"),
            json!({ "unit": "ml", "quantity": "5" }),
        )
        .await;

        let packagings = app
            .get(&format!("/api/drugs/{drug_id}/packagings"))
            .await
            .json();
        // The pack itself is 9,13 € either way — § 3 Abs. 1 Satz 2, not the veterinary bands.
        assert_eq!(
            packaging(&packagings, original["id"].as_i64().expect("id"))["sales_price_net"],
            "9.13",
        );
        assert_eq!(
            packaging(&packagings, subset_id)["sales_price_net"],
            expected,
            "with the floor {floor}, 5 ml of a 10 ml pack listed at 1,00 €",
        );
    }
}

/// A Mindestbestand is an amount in the drug's unit (migrations 0044, 0050): optional, cleared
/// with `null`, more than nothing — and a consumable "Ohne Bestand" has none.
#[tokio::test]
async fn a_drug_has_an_optional_minimum_stock_in_its_unit() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let drug = common::seed_drug(&pool).await;
    let uri = format!("/api/drugs/{}", drug.drug_id);
    let errors = |response: common::TestResponse| response.json()["errors"].clone();

    // Not a whole pack (100 ml) and not a whole Teilmenge (10 ml): what the vet counts.
    let set = app.patch(&uri, json!({ "min_stock": "25.5" })).await;
    assert_eq!(set.status, StatusCode::OK);
    assert_eq!(set.json()["min_stock"], "25.50");
    for bad in ["0", "-5"] {
        assert_eq!(
            errors(app.patch(&uri, json!({ "min_stock": bad })).await),
            json!([{ "field": "min_stock", "message": "value.mustBePositive" }])
        );
    }

    // No stock kept, no minimum to fall below — either way round.
    app.delete(&format!("/api/packagings/{}", drug.subset_packaging_id))
        .await;
    assert_eq!(
        errors(app.patch(&uri, json!({ "without_stock": true })).await),
        json!([{ "field": "min_stock", "message": "drug.minStockWithoutStock" }])
    );
    let cleared = app.patch(&uri, json!({ "min_stock": null })).await;
    assert_eq!(cleared.json()["min_stock"], Value::Null);
    assert_eq!(
        app.patch(&uri, json!({ "without_stock": true }))
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(
        errors(app.patch(&uri, json!({ "min_stock": "20" })).await),
        json!([{ "field": "min_stock", "message": "drug.minStockWithoutStock" }])
    );
}

/// "Kein Medikament" (migration 0045, 2026-11-21): not an Arzneimittel, so the AMPreisV prices
/// none of it. The vet types the pack's net price and the gross follows from the VAT rate; a
/// Teilmenge is allowed and proposed as its share of that price, without the § 4 mark-up; and a
/// changed list price moves nothing. Turned off, the AMPreisV is back.
#[tokio::test]
async fn a_product_that_is_no_medicine_is_priced_by_hand_and_its_teilmenge_pro_rata() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool).await;
    let (supplier, manufacturer) = address_book(&app).await;
    let (drug_id, packaging_id) = drug_with_original(&app, supplier, manufacturer).await;
    let packagings_uri = format!("/api/drugs/{drug_id}/packagings");

    let marked = app
        .patch(
            &format!("/api/drugs/{drug_id}"),
            json!({ "not_a_medicine": true }),
        )
        .await;
    assert_eq!(marked.status, StatusCode::OK);
    assert_eq!(marked.json()["not_a_medicine"], true);
    let packagings = app.get(&packagings_uri).await.json();
    assert!(
        packaging(&packagings, packaging_id)["computed_price_net"].is_null(),
        "no AMPreisV figure beside the pack's price"
    );

    // The net price as typed, the gross derived: 10,00 € + 19 % = 11,90 €.
    app.patch(
        &format!("/api/packagings/{packaging_id}"),
        json!({ "sales_price_net": "10.00" }),
    )
    .await;
    app.patch(
        &format!("/api/packagings/{packaging_id}"),
        json!({ "list_price_net": "20.00" }),
    )
    .await;
    let packagings = app.get(&packagings_uri).await.json();
    let pack = packaging(&packagings, packaging_id);
    assert_eq!(
        pack["sales_price_net"], "10.00",
        "the list price moves nothing"
    );
    assert_eq!(pack["sales_price_gross"], "11.90");

    // A Teilmenge is allowed, and proposed as its share of the pack: 10 ml of 100 ml = 1,00 €.
    let subset_id = app
        .post(&packagings_uri, json!({ "kind": "subset" }))
        .await
        .id();
    let created = app
        .patch(
            &format!("/api/packagings/{subset_id}"),
            json!({ "quantity": "10" }),
        )
        .await;
    assert_eq!(
        created.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&created.body)
    );
    let packagings = app.get(&packagings_uri).await.json();
    let subset = packaging(&packagings, subset_id);
    assert_eq!(subset["sales_price_net"], "1.00");
    assert_eq!(subset["sales_price_gross"], "1.19");
    assert_eq!(subset["computed_price_net"], "1.00");
    assert_eq!(subset["list_price_net"], "2.00", "still derived pro rata");
    assert_eq!(subset["price_overridden"], false);
    assert_eq!(subset["draft"], false);

    // Typed over, it stays; reset, the share is back.
    app.patch(
        &format!("/api/packagings/{subset_id}"),
        json!({ "sales_price_net": "1.50" }),
    )
    .await;
    let packagings = app.get(&packagings_uri).await.json();
    assert_eq!(packaging(&packagings, subset_id)["sales_price_net"], "1.50");
    assert_eq!(packaging(&packagings, subset_id)["price_overridden"], true);
    app.patch(
        &format!("/api/packagings/{subset_id}"),
        json!({ "sales_price_net": null }),
    )
    .await;
    let packagings = app.get(&packagings_uri).await.json();
    assert_eq!(packaging(&packagings, subset_id)["sales_price_net"], "1.00");

    // A new pack price moves the proposal with it: 12,00 € → 1,20 € for 10 ml.
    app.patch(
        &format!("/api/packagings/{packaging_id}"),
        json!({ "sales_price_net": "12.00" }),
    )
    .await;
    let packagings = app.get(&packagings_uri).await.json();
    assert_eq!(packaging(&packagings, subset_id)["sales_price_net"], "1.20");

    // A medicine after all: the AMPreisV prices the Teilmenge again — 2,00 € listed for 10 ml,
    // plus 100 % — while the pack keeps the price the vet typed.
    app.patch(
        &format!("/api/drugs/{drug_id}"),
        json!({ "not_a_medicine": false }),
    )
    .await;
    let packagings = app.get(&packagings_uri).await.json();
    assert_eq!(packaging(&packagings, subset_id)["sales_price_net"], "4.00");
    assert!(!packaging(&packagings, packaging_id)["computed_price_net"].is_null());
    assert_eq!(
        packaging(&packagings, packaging_id)["sales_price_net"],
        "12.00"
    );
}
