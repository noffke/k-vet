//! Treatment lines — the billing positions of a treatment (T032).
//!
//! Every billing-relevant value is **pinned when the line is added**: name, price, VAT,
//! factor and GOT number are copied from the catalog and never re-read, so a later price
//! change cannot alter a documented treatment (data-model.md, FR-028).

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, Postgres, Transaction};
use utoipa::ToSchema;

use crate::AppState;
use crate::api::common::{MoveDirection, MoveRequest, double_option};
use crate::api::dispense::{self, Dispense};
use crate::api::travel_distance::{self, KmSource, TreatmentItemWithKm};
use crate::config::{Config, PharmacyConfig};
use crate::domain::enums::{DrugUnit, TreatmentItemKind};
use crate::domain::money::{self, DispensePricing};
use crate::domain::stock::{self, Dispensed, LotAllocation};
use crate::error::{AppError, AppResult, FieldError};

#[derive(Debug, Serialize, ToSchema)]
pub struct TreatmentItem {
    pub id: i64,
    pub treatment_id: i64,
    pub position: i32,
    pub kind: TreatmentItemKind,
    pub drug_packaging_id: Option<i64>,
    pub service_id: Option<i64>,
    /// The Patientenbehandlung this line belongs to, or null for a line that covers the
    /// visit rather than one animal — the Wegegeld of a house call for two of them.
    pub patient_treatment_id: Option<i64>,
    /// Copied from the catalog; the vet may override it per line.
    pub name: String,
    /// A drug line: what was dispensed, in the original pack's base unit (`unit`) — or, for a
    /// line billed before migration 0039 (`dispense` absent), how many of its packaging.
    pub quantity: Decimal,
    pub unit: Option<DrugUnit>,
    /// GOT factor in percent (100 = single rate).
    pub factor: Option<Decimal>,
    pub got_number: Option<String>,
    /// `true` when the number above is a position this line is only charged *analogously* to
    /// (§ 8 GOT), rather than the line's own GOT position. Read from the service, like
    /// `travel_expenses` — the number itself stays pinned, this only picks the label.
    pub got_analogous: bool,
    /// Per-unit **net** price, pinned at line entry — before the factor. On a drug line, one
    /// whole pack.
    pub price_net: Decimal,
    /// The net counterpart of `price_gross`: one unit, after the factor. What the line editor
    /// shows under the gross price the vet types.
    pub unit_net: Decimal,
    /// The customer-facing unit price: gross, **with the Steigerungssatz already applied**.
    ///
    /// This is the "Einzelpreis" of the invoice, and it has to be the figure that multiplies out
    /// to the line total — the bare catalogue fee would not (a GOT position at Faktor 150 % would
    /// print `28,11 € × 1 = 42,16 €`). Derived with `money::line_total` at quantity 1, so the
    /// rounding matches `line_gross` exactly for a quantity of one; at larger quantities the
    /// per-unit rounding may differ from `line_gross / quantity` by a cent, and `line_gross`
    /// is the authoritative amount.
    pub price_gross: Decimal,
    pub vat_percent: Decimal,
    /// Travel-expense lines: the kilometres the price was computed from.
    pub km: Option<Decimal>,
    pub km_multiplier: Option<Decimal>,
    /// `true` when the line's service bills travel expenses — the UI then asks for km.
    pub travel_expenses: bool,
    /// Ad-hoc Umwidmung: this dispense is outside the preparation's approval — an eye
    /// preparation used in an ear. Documentation only; it does not move the price.
    pub redesignation: bool,
    /// The drug is a euthanasia preparation: releasing the invoice sets this line's animal's
    /// date of death. Read from the drug, so the release page can say so beforehand.
    pub euthanasia: bool,
    /// `price_net × quantity × factor/100`, rounded to cents — **net**. On a drug line, the sum of
    /// its rows in `dispense`.
    pub line_net: Decimal,
    /// `line_net` plus VAT: what the customer pays for this line.
    pub line_gross: Decimal,
    /// A drug line: how its quantity is billed — whole packs and the rest as a Teilmenge, the two
    /// rows the invoice prints — and the rule it was entered by. Absent for a service, and for a
    /// line billed before migration 0039, whose quantity counts packagings.
    pub dispense: Option<Dispense>,
    /// Lots the dispense was booked against (drug lines).
    pub lots: Vec<ItemLot>,
    pub created_at: DateTime<Utc>,
}

impl TreatmentItem {
    /// `(net, vat_percent)` per printed row — what `money::vat_summary` adds up. A drug line
    /// prints a pack row and a Teilmenge row, each with its own VAT.
    pub fn billing_rows(&self) -> Vec<(Decimal, Decimal)> {
        match &self.dispense {
            Some(dispense) => dispense
                .parts()
                .map(|part| (part.line_net, self.vat_percent))
                .collect(),
            None => vec![(self.line_net, self.vat_percent)],
        }
    }
}

/// `(net, vat_percent)` of every printed row of these lines.
pub fn billing_rows(items: &[TreatmentItem]) -> Vec<(Decimal, Decimal)> {
    items.iter().flat_map(TreatmentItem::billing_rows).collect()
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ItemLot {
    pub lot_id: i64,
    pub quantity: Decimal,
    pub batch_number: Option<String>,
    pub expiration_date: Option<chrono::NaiveDate>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateTreatmentItem {
    pub kind: TreatmentItemKind,
    /// Required for `drug_packaging` lines.
    pub drug_packaging_id: Option<i64>,
    /// Required for `service` lines.
    pub service_id: Option<i64>,
    /// The animal the line belongs to; absent, the treatment's only animal when it has exactly
    /// one. Drug dispensing and treatment are attributed to a single animal, so every line
    /// needs one — except a line of a service marked "pro Termin" (`per_visit`: house-call fee,
    /// Wegegeld), which belongs to the whole visit and ignores this field.
    pub patient_treatment_id: Option<i64>,
    /// A drug: base units dispensed; left out, what the drug starts at (`DispenseRule::preset`).
    /// A service: one when left out.
    pub quantity: Option<Decimal>,
    /// Travel-expense lines: kilometres driven (one way).
    pub km: Option<Decimal>,
    /// Multiplier for adverse travel conditions (1–3).
    pub km_multiplier: Option<Decimal>,
    /// Ad-hoc Umwidmung; only meaningful on a drug line.
    #[serde(default)]
    pub redesignation: bool,
}

/// Which animal a new line belongs to — asked for. A line of a per-visit service belongs to
/// the visit whatever is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attribution {
    /// Nothing said: the treatment's only animal, when it has exactly one (FR-028).
    Default,
    /// The whole visit, because the line being copied was the visit's — a duplicate reproduces
    /// its source, including lines from before the service decided (migration 0024).
    Visit,
    /// That animal's record.
    Record(i64),
}

impl From<Option<i64>> for Attribution {
    /// The wire form: absent or an id.
    fn from(value: Option<i64>) -> Self {
        value.map_or(Attribution::Default, Attribution::Record)
    }
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct PatchTreatmentItem {
    pub quantity: Option<Decimal>,
    /// The unit price as the customer sees it: gross, after the factor — what `price_gross`
    /// reports. Stored as the net that comes closest (`money::net_for_gross`), so a gross no
    /// net in whole cents can give comes back a cent lower. Refused on a GOT position, whose
    /// price is the fee schedule's.
    pub price_gross: Option<Decimal>,
    /// A drug line: the gross price of one base unit of its rest (the Teilmenge row). Stored as
    /// the net of its Teilmenge that comes closest, so the steps stay what they were.
    pub subset_price_gross: Option<Decimal>,
    pub name: Option<String>,
    pub factor: Option<Decimal>,
    /// Moves the line to another animal. It lands at the end of the target's order; its
    /// dispensed lots follow, because they hang off the line. A line of a per-visit service
    /// stays the visit's, and every other line keeps an animal: `null` is refused for those.
    #[serde(default, deserialize_with = "double_option")]
    #[schema(value_type = Option<i64>)]
    pub patient_treatment_id: Option<Option<i64>>,
    #[serde(default, deserialize_with = "double_option")]
    pub km: Option<Option<Decimal>>,
    #[serde(default, deserialize_with = "double_option")]
    pub km_multiplier: Option<Option<Decimal>>,
    pub redesignation: Option<bool>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct LotSelection {
    pub lot_id: i64,
    pub quantity: Decimal,
}

/// Catalog values copied onto a new line.
pub struct CatalogLine {
    pub name: String,
    pub price_net: Decimal,
    pub vat_percent: Decimal,
    pub unit: Option<DrugUnit>,
    pub factor: Option<Decimal>,
    pub got_number: Option<String>,
    pub travel_expenses: bool,
    /// The service is marked "pro Termin": its line belongs to the visit, not to an animal.
    pub per_visit: bool,
    /// A drug: its original packaging and how it is priced when dispensed. Absent for a service,
    /// and for the copy of a line billed before migration 0039.
    pub dispense: Option<PinnedDispense>,
}

/// What a drug line pins about dispensing besides its pack price.
#[derive(Debug, Clone, Copy)]
pub struct PinnedDispense {
    /// The original packaging the line references.
    pub original_id: i64,
    pub pricing: DispensePricing,
}

/// Reads the current catalog values for a packaging or service.
///
/// Used when a line is added, when a template is applied and when a duplicate refreshes
/// its prices — the three places where pinning happens. A drug is always its original
/// packaging, whichever of its packagings is named: the line counts base units of it.
pub async fn catalog_line(
    connection: &mut PgConnection,
    kind: TreatmentItemKind,
    reference_id: i64,
    pharmacy: &PharmacyConfig,
) -> AppResult<CatalogLine> {
    match kind {
        TreatmentItemKind::DrugPackaging => {
            let drug = dispense::drug_dispense(connection, reference_id, pharmacy).await?;
            Ok(CatalogLine {
                // The quantity says how much, in the unit; the invoice's rows name the pack and
                // the Teilmenge.
                name: drug.name,
                price_net: drug.pricing.pack_price_net,
                vat_percent: drug.vat_percent,
                unit: drug.unit,
                factor: None,
                got_number: None,
                travel_expenses: false,
                per_visit: false,
                dispense: Some(PinnedDispense {
                    original_id: drug.original_id,
                    pricing: drug.pricing,
                }),
            })
        }
        TreatmentItemKind::Service => {
            let row = sqlx::query!(
                r#"SELECT name, net_price, vat_percent, factor, got_number, travel_expenses,
                          per_visit, draft
                   FROM service WHERE id = $1"#,
                reference_id,
            )
            .fetch_optional(&mut *connection)
            .await?
            .ok_or_else(|| AppError::field("service_id", "record.notFound"))?;

            if row.draft {
                return Err(AppError::field("service_id", "record.incomplete"));
            }
            let (Some(price), Some(vat)) = (row.net_price, row.vat_percent) else {
                return Err(AppError::field("service_id", "record.incomplete"));
            };
            Ok(CatalogLine {
                name: row.name.unwrap_or_default(),
                price_net: price,
                vat_percent: vat,
                unit: None,
                factor: row.factor,
                got_number: row.got_number,
                travel_expenses: row.travel_expenses,
                per_visit: row.per_visit,
                dispense: None,
            })
        }
    }
}

#[utoipa::path(
    get,
    operation_id = "listTreatmentItems",
    path = "/api/treatments/{id}/items",
    tag = "treatments",
    params(("id" = i64, Path,)),
    responses((status = 200, body = Vec<TreatmentItem>))
)]
pub async fn list(
    State(state): State<AppState>,
    Path(treatment_id): Path<i64>,
) -> AppResult<Json<Vec<TreatmentItem>>> {
    let mut connection = state.pool.acquire().await?;
    Ok(Json(load_items(&mut connection, treatment_id).await?))
}

#[utoipa::path(
    post,
    operation_id = "createTreatmentItem",
    path = "/api/treatments/{id}/items",
    tag = "treatments",
    params(("id" = i64, Path,)),
    request_body = CreateTreatmentItem,
    responses((status = 200, body = TreatmentItemWithKm), (status = 409), (status = 422))
)]
pub async fn create(
    State(state): State<AppState>,
    Path(treatment_id): Path<i64>,
    Json(body): Json<CreateTreatmentItem>,
) -> AppResult<Json<TreatmentItemWithKm>> {
    // A Wegegeld line without kilometres gets them looked up — before the transaction, since
    // Google may take seconds. A treatment that cannot take the line is refused first, so it
    // never costs a request.
    let travel = match (body.kind, body.service_id) {
        (TreatmentItemKind::Service, Some(service_id)) => {
            let mut connection = state.pool.acquire().await?;
            travel_distance::is_travel_service(&mut connection, service_id).await?
        }
        _ => false,
    };
    let suggestion = if travel && body.km.is_none() {
        let mut connection = state.pool.acquire().await?;
        crate::api::treatments::ensure_open(&mut connection, treatment_id).await?;
        drop(connection);
        travel_distance::suggest_km(&state, treatment_id).await?
    } else {
        None
    };
    let km = body
        .km
        .or_else(|| suggestion.as_ref().and_then(|suggestion| suggestion.km));

    let mut transaction = state.pool.begin().await?;
    crate::api::treatments::ensure_open(&mut transaction, treatment_id).await?;

    let reference_id = match body.kind {
        TreatmentItemKind::DrugPackaging => body
            .drug_packaging_id
            .ok_or_else(|| AppError::field("drug_packaging_id", "field.required"))?,
        TreatmentItemKind::Service => body
            .service_id
            .ok_or_else(|| AppError::field("service_id", "field.required"))?,
    };

    // A quantity typed for a drug has to fit its steps.
    let catalog = catalog_line(
        &mut transaction,
        body.kind,
        reference_id,
        &state.config.pharmacy,
    )
    .await?;
    if let (Some(quantity), Some(drug)) = (body.quantity, &catalog.dispense) {
        dispense::check(&drug.pricing, quantity)?;
    }

    let item_id = insert_item(
        &mut transaction,
        &state.config,
        NewLine {
            attribution: body.patient_treatment_id.into(),
            km,
            km_multiplier: body.km_multiplier,
            redesignation: body.redesignation,
            values: LineValues::Pinned(catalog),
            ..NewLine::new(treatment_id, body.kind, reference_id, body.quantity)
        },
    )
    .await?;
    // Kilometres typed or freshly from Google make the customer's previous visit count again.
    let fresh = suggestion
        .as_ref()
        .is_some_and(|suggestion| suggestion.source == Some(KmSource::Route));
    if travel && (body.km.is_some() || fresh) {
        travel_distance::clear_travel_mark(&mut transaction, treatment_id).await?;
    }

    transaction.commit().await?;
    let mut connection = state.pool.acquire().await?;
    Ok(Json(TreatmentItemWithKm {
        item: load_item(&mut connection, item_id).await?,
        km_suggestion: suggestion,
    }))
}

/// Where a new line's name, price and VAT come from.
pub enum LineValues {
    /// Read from the catalogue as it is now.
    Catalogue,
    /// Given: a duplicate copies them verbatim, a quote is taken over as quoted, or the caller
    /// has read the catalogue already.
    Pinned(CatalogLine),
}

/// A line to insert.
pub struct NewLine {
    pub treatment_id: i64,
    pub kind: TreatmentItemKind,
    /// The drug packaging or the service.
    pub reference_id: i64,
    /// Left out, what the drug starts at (one for a service).
    pub quantity: Option<Decimal>,
    pub attribution: Attribution,
    /// The Wegegeld line's; a line stores what it is given.
    pub km: Option<Decimal>,
    pub km_multiplier: Option<Decimal>,
    pub redesignation: bool,
    pub values: LineValues,
}

impl NewLine {
    /// A line priced from the catalogue, for the treatment's only animal.
    pub fn new(
        treatment_id: i64,
        kind: TreatmentItemKind,
        reference_id: i64,
        quantity: Option<Decimal>,
    ) -> Self {
        Self {
            treatment_id,
            kind,
            reference_id,
            quantity,
            attribution: Attribution::Default,
            km: None,
            km_multiplier: None,
            redesignation: false,
            values: LineValues::Catalogue,
        }
    }
}

/// Inserts a line with its values pinned; shared by everything that adds one.
///
/// The drug's steps are checked where a quantity is typed (`dispense::check`), not here: a
/// Behandlungsgruppe, a quote or a duplicate carries a quantity that was checked then, and it is
/// still priced if the drug's Teilmengen have changed.
pub async fn insert_item(
    transaction: &mut Transaction<'_, Postgres>,
    config: &Config,
    line: NewLine,
) -> AppResult<i64> {
    let NewLine {
        treatment_id,
        kind,
        reference_id,
        quantity,
        attribution,
        km,
        km_multiplier,
        redesignation,
        values,
    } = line;
    let catalog = match values {
        LineValues::Pinned(values) => values,
        LineValues::Catalogue => {
            catalog_line(transaction, kind, reference_id, &config.pharmacy).await?
        }
    };
    let pricing = catalog.dispense.map(|dispense| dispense.pricing);
    let quantity = quantity.unwrap_or_else(|| {
        pricing
            .as_ref()
            .map_or(Decimal::ONE, money::dispense_preset)
    });
    if quantity <= Decimal::ZERO {
        return Err(AppError::field("quantity", "value.mustBePositive"));
    }

    // Drug dispensing and treatment are attributed to a single animal, so a line names one —
    // for a drug it is what ties a dispensed batch to the animal that received it. The visit's
    // own positions (house-call fee, Wegegeld) belong to no animal: their service says so
    // ("pro Termin"), and the animal asked for — the tab the vet picked it in — is ignored.
    // Unsaid, a treatment with exactly one animal preselects it (FR-028).
    let patient_treatment_id = match attribution {
        Attribution::Visit => None,
        _ if catalog.per_visit => None,
        Attribution::Record(id) => Some(validate_record(transaction, treatment_id, id).await?),
        Attribution::Default => sole_record(transaction, treatment_id).await?,
    };
    let per_visit = patient_treatment_id.is_none();
    // Only a per-visit service stands without one — or the copy of a service line that was the
    // visit's before the service decided.
    let visit_line = catalog.per_visit
        || (attribution == Attribution::Visit && kind == TreatmentItemKind::Service);
    if per_visit && !visit_line {
        return Err(AppError::field(
            "patient_treatment_id",
            "item.patientRequired",
        ));
    }

    // A travel-expense line is priced from the distance per GOT § 10; every other line
    // pins the catalog price (FR-023).
    let price_net = match (catalog.travel_expenses, km) {
        (true, Some(km)) => {
            travel_distance::travel_price(&config.travel_expenses, km, km_multiplier)
        }
        _ => catalog.price_net,
    };

    let position = next_position(transaction, treatment_id, patient_treatment_id).await?;

    let (packaging_id, service_id) = match kind {
        TreatmentItemKind::DrugPackaging => (
            Some(
                catalog
                    .dispense
                    .map_or(reference_id, |dispense| dispense.original_id),
            ),
            None,
        ),
        TreatmentItemKind::Service => (None, Some(reference_id)),
    };
    let subset = pricing.and_then(|pricing| pricing.subset);

    let item_id: i64 = sqlx::query_scalar!(
        r#"INSERT INTO treatment_item
               (treatment_id, position, kind, drug_packaging_id, service_id, patient_treatment_id,
                per_visit, name, quantity, unit, factor, got_number, price_net, vat_percent,
                km, km_multiplier, redesignation, pack_size, subset_size, subset_price_net,
                freely_divisible)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17,
                   $18, $19, $20, $21)
           RETURNING id"#,
        treatment_id,
        position,
        kind as TreatmentItemKind,
        packaging_id,
        service_id,
        patient_treatment_id,
        per_visit,
        catalog.name,
        quantity,
        catalog.unit as Option<DrugUnit>,
        catalog.factor,
        catalog.got_number,
        price_net,
        catalog.vat_percent,
        km,
        km_multiplier,
        redesignation,
        pricing.map(|pricing| pricing.pack_size),
        subset.map(|subset| subset.size),
        subset.map(|subset| subset.price_net),
        pricing.is_some_and(|pricing| pricing.freely_divisible),
    )
    .fetch_one(&mut **transaction)
    .await?;

    if let Some(packaging_id) = packaging_id {
        // Drug lines write draft dispense movements right away (FEFO).
        let dispensed = match pricing {
            Some(_) => Dispensed::BaseUnits(quantity),
            None => Dispensed::Packagings(quantity),
        };
        stock::rewrite_draft_dispenses(transaction, item_id, packaging_id, dispensed).await?;
    }
    Ok(item_id)
}

#[utoipa::path(
    patch,
    operation_id = "patchTreatmentItem",
    path = "/api/treatment-items/{id}",
    tag = "treatments",
    params(("id" = i64, Path,)),
    request_body = PatchTreatmentItem,
    responses((status = 200, body = TreatmentItem), (status = 409), (status = 422))
)]
pub async fn patch(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<PatchTreatmentItem>,
) -> AppResult<Json<TreatmentItem>> {
    let mut transaction = state.pool.begin().await?;

    // Postgres refuses FOR UPDATE across the nullable side of an outer join, so the
    // travel flag is read separately.
    let current = sqlx::query!(
        r#"SELECT treatment_id, kind AS "kind: TreatmentItemKind", drug_packaging_id, quantity,
                  patient_treatment_id, per_visit, position, km, km_multiplier, service_id,
                  vat_percent, factor, price_net, pack_size, subset_size, subset_price_net,
                  freely_divisible
           FROM treatment_item WHERE id = $1 FOR UPDATE"#,
        id,
    )
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or(AppError::NotFound)?;

    if let Some(quantity) = body.quantity
        && quantity <= Decimal::ZERO
    {
        return Err(AppError::field("quantity", "value.mustBePositive"));
    }
    // A drug line takes the quantities its pinned rule allows: whole packs, the Teilmenge's
    // steps, or any amount for a drug that is "beliebig teilbar".
    let pricing = dispense::pinned(
        current.pack_size,
        current.price_net,
        current.subset_size,
        current.subset_price_net,
        current.freely_divisible,
    );
    if let (Some(quantity), Some(pricing)) = (body.quantity, &pricing)
        && quantity != current.quantity
    {
        dispense::check(pricing, quantity)?;
    }
    // The Teilmenge's price, typed per base unit: stored for the Teilmenge as pinned, so its
    // size — the step — stays.
    let subset_price_net = match body.subset_price_gross {
        None => None,
        Some(gross) if gross < Decimal::ZERO => {
            return Err(AppError::field(
                "subset_price_gross",
                "value.mustNotBeNegative",
            ));
        }
        Some(gross) => {
            let subset = pricing.and_then(|pricing| pricing.subset).ok_or_else(|| {
                AppError::BadRequest("this line has no Teilmenge to price".to_owned())
            })?;
            Some(money::net_for_gross(
                gross * subset.size,
                current.vat_percent,
                None,
            ))
        }
    };
    // A line moves between animals, never between an animal and the visit: which of the two it
    // belongs to was decided by its service when it was added (the database holds it, too).
    match body.patient_treatment_id {
        Some(Some(_)) if current.per_visit => {
            return Err(AppError::field("patient_treatment_id", "item.perVisit"));
        }
        Some(Some(record_id)) => {
            validate_record(&mut transaction, current.treatment_id, record_id).await?;
        }
        Some(None) if !current.per_visit => {
            return Err(AppError::field(
                "patient_treatment_id",
                "item.patientRequired",
            ));
        }
        _ => {}
    }

    // Moving a line to another animal takes it out of one order and puts it at the end of
    // the other's, so the positions on both sides stay 1..n.
    let moved_to = match body.patient_treatment_id {
        Some(target) if target != current.patient_treatment_id => {
            close_position_gap(
                &mut transaction,
                current.treatment_id,
                current.patient_treatment_id,
                current.position,
            )
            .await?;
            Some(next_position(&mut transaction, current.treatment_id, target).await?)
        }
        _ => None,
    };

    let (travel_service, got_position) = match current.service_id {
        Some(service_id) => sqlx::query!(
            r#"SELECT travel_expenses, type = 'got' AS "got!" FROM service WHERE id = $1"#,
            service_id
        )
        .fetch_optional(&mut *transaction)
        .await?
        .map_or((false, false), |service| {
            (service.travel_expenses, service.got)
        }),
        None => (false, false),
    };

    // A GOT position costs what the fee schedule says; the factor (Steigerungssatz) is how the
    // vet adjusts it, never the price itself. A § 8 analogy is a self-defined service, priced
    // by the practice, and stays editable.
    if got_position && body.price_gross.is_some() {
        return Err(AppError::field("price_gross", "item.gotPriceFixed"));
    }
    if let Some(gross) = body.price_gross
        && gross < Decimal::ZERO
    {
        return Err(AppError::field("price_gross", "value.mustNotBeNegative"));
    }

    // Re-price a travel line whenever its distance or multiplier changes.
    let travel_price = if travel_service {
        // `double_option`: absent keeps what is stored, an explicit null clears it.
        let km = body.km.unwrap_or(current.km);
        let multiplier = body.km_multiplier.unwrap_or(current.km_multiplier);
        km.map(|km| travel_distance::travel_price(&state.config.travel_expenses, km, multiplier))
    } else {
        None
    };
    // An explicit price still wins over the computed one. It is typed gross for the factor the
    // line will have once this request is applied.
    let factor = body.factor.or(current.factor);
    let price_net = body
        .price_gross
        .map(|gross| money::net_for_gross(gross, current.vat_percent, factor))
        .or(travel_price);

    sqlx::query!(
        r#"UPDATE treatment_item SET
               quantity      = COALESCE($2, quantity),
               price_net   = COALESCE($3, price_net),
               name          = COALESCE($4, name),
               factor        = CASE WHEN $5 THEN $6 ELSE factor END,
               patient_treatment_id = CASE WHEN $7 THEN $8 ELSE patient_treatment_id END,
               position      = COALESCE($14, position),
               km            = CASE WHEN $9 THEN $10 ELSE km END,
               km_multiplier = CASE WHEN $11 THEN $12 ELSE km_multiplier END,
               redesignation = COALESCE($13, redesignation),
               subset_price_net = COALESCE($15, subset_price_net)
           WHERE id = $1"#,
        id,
        body.quantity,
        price_net,
        body.name,
        body.factor.is_some(),
        body.factor,
        body.patient_treatment_id.is_some(),
        body.patient_treatment_id.flatten(),
        body.km.is_some(),
        body.km.flatten(),
        body.km_multiplier.is_some(),
        body.km_multiplier.flatten(),
        body.redesignation,
        moved_to,
        subset_price_net,
    )
    .execute(&mut *transaction)
    .await?;

    // Kilometres the vet typed make the customer's previous visit count again.
    if travel_service && matches!(body.km, Some(Some(_))) {
        travel_distance::clear_travel_mark(&mut transaction, current.treatment_id).await?;
    }

    // A changed quantity re-derives the draft dispense allocation.
    if let (Some(quantity), Some(packaging_id)) = (body.quantity, current.drug_packaging_id)
        && quantity != current.quantity
    {
        let dispensed = Dispensed::of_line(quantity, current.pack_size);
        stock::rewrite_draft_dispenses(&mut transaction, id, packaging_id, dispensed).await?;
    }

    transaction.commit().await?;
    let mut connection = state.pool.acquire().await?;
    load_item(&mut connection, id).await.map(Json)
}

#[utoipa::path(
    delete,
    operation_id = "deleteTreatmentItem",
    path = "/api/treatment-items/{id}",
    tag = "treatments",
    params(("id" = i64, Path,)),
    responses((status = 204), (status = 409))
)]
pub async fn delete(State(state): State<AppState>, Path(id): Path<i64>) -> AppResult<StatusCode> {
    let mut transaction = state.pool.begin().await?;
    let treatment_id =
        sqlx::query_scalar!("SELECT treatment_id FROM treatment_item WHERE id = $1", id)
            .fetch_optional(&mut *transaction)
            .await?
            .ok_or(AppError::NotFound)?;

    // Draft movements go with the line (the FK cascades, this is explicit for clarity).
    stock::remove_draft_dispenses(&mut transaction, id).await?;
    sqlx::query!("DELETE FROM treatment_item WHERE id = $1", id)
        .execute(&mut *transaction)
        .await?;
    close_position_gaps(&mut transaction, treatment_id).await?;

    transaction.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct BulkDeleteItems {
    /// The lines to remove. All of them must belong to the treatment in the path.
    pub item_ids: Vec<i64>,
}

#[utoipa::path(
    post,
    operation_id = "bulkDeleteTreatmentItems",
    path = "/api/treatments/{id}/items/bulk-delete",
    tag = "treatments",
    params(("id" = i64, Path,)),
    request_body = BulkDeleteItems,
    responses(
        (status = 200, description = "The lines that remain", body = Vec<TreatmentItem>),
        (status = 409, description = "The treatment's invoice is accepted"),
        (status = 422, description = "A line does not belong to this treatment")
    )
)]
pub async fn bulk_delete(
    State(state): State<AppState>,
    Path(treatment_id): Path<i64>,
    Json(body): Json<BulkDeleteItems>,
) -> AppResult<Json<Vec<TreatmentItem>>> {
    let mut transaction = state.pool.begin().await?;

    // Undoing a Behandlungsgruppe is the caller for this, and it hands back ids it read a
    // moment ago — so an id from elsewhere is a bug worth reporting, not a silent no-op.
    let found = sqlx::query_scalar!(
        "SELECT count(*) FROM treatment_item WHERE treatment_id = $1 AND id = ANY($2)",
        treatment_id,
        &body.item_ids,
    )
    .fetch_one(&mut *transaction)
    .await?
    .unwrap_or(0);
    if found != i64::try_from(body.item_ids.len()).unwrap_or(i64::MAX) {
        return Err(AppError::field("item_ids", "record.notFound"));
    }

    delete_lines(&mut transaction, treatment_id, &body.item_ids).await?;

    transaction.commit().await?;
    let mut connection = state.pool.acquire().await?;
    Ok(Json(load_items(&mut connection, treatment_id).await?))
}

/// Deletes lines of one treatment as removing them by hand would: their draft dispenses first,
/// then the lines, then the positions closed up. Also how an animal leaves a visit with its
/// lines.
pub(crate) async fn delete_lines(
    transaction: &mut Transaction<'_, Postgres>,
    treatment_id: i64,
    item_ids: &[i64],
) -> AppResult<()> {
    // The draft dispenses are what put the drugs back on the shelf; a group's lines are
    // dispensed FEFO when it is applied, so removing them without this loses stock.
    for item_id in item_ids {
        stock::remove_draft_dispenses(transaction, *item_id).await?;
    }
    sqlx::query!(
        "DELETE FROM treatment_item WHERE treatment_id = $1 AND id = ANY($2)",
        treatment_id,
        item_ids,
    )
    .execute(&mut **transaction)
    .await?;
    close_position_gaps(transaction, treatment_id).await
}

/// Renumbers a treatment's lines back to 1..n, **per animal**.
///
/// Positions are unique and ordered within one animal's group (`UNIQUE (treatment_id,
/// patient_treatment_id, position)`, and `reorder` moves lines inside a group), so closing a
/// gap has to partition the same way — otherwise deleting one animal's line walks every other
/// animal's positions down with it. The index is `DEFERRABLE INITIALLY DEFERRED`, so the
/// intermediate collisions this update passes through are checked only at commit.
async fn close_position_gaps(
    transaction: &mut Transaction<'_, Postgres>,
    treatment_id: i64,
) -> AppResult<()> {
    sqlx::query!(
        "UPDATE treatment_item AS item
         SET position = ranked.rank
         FROM (SELECT id,
                      (row_number() OVER (PARTITION BY treatment_id, patient_treatment_id
                                          ORDER BY position))::int AS rank
               FROM treatment_item
               WHERE treatment_id = $1) AS ranked
         WHERE item.id = ranked.id AND item.position <> ranked.rank",
        treatment_id,
    )
    .execute(&mut **transaction)
    .await?;
    Ok(())
}

#[utoipa::path(
    post,
    operation_id = "moveTreatmentItem",
    path = "/api/treatment-items/{id}/move",
    tag = "treatments",
    params(("id" = i64, Path,)),
    request_body = MoveRequest,
    responses((status = 200, body = Vec<TreatmentItem>))
)]
pub async fn move_item(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<MoveRequest>,
) -> AppResult<Json<Vec<TreatmentItem>>> {
    let mut transaction = state.pool.begin().await?;
    let current = sqlx::query!(
        "SELECT treatment_id, patient_treatment_id, position FROM treatment_item WHERE id = $1",
        id
    )
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or(AppError::NotFound)?;

    reorder(
        &mut transaction,
        current.treatment_id,
        current.patient_treatment_id,
        id,
        current.position,
        body.direction,
    )
    .await?;

    transaction.commit().await?;
    let mut connection = state.pool.acquire().await?;
    Ok(Json(
        load_items(&mut connection, current.treatment_id).await?,
    ))
}

/// Moves a line one step up or down, or to the top or bottom (FR-029).
///
/// Within its own animal: the treatment page shows one group per animal, and the top of a
/// group is not the top of the invoice. The `UNIQUE (treatment_id, patient_treatment_id,
/// position)` constraint is `DEFERRABLE INITIALLY DEFERRED`, so positions may collide inside
/// the transaction and are checked once at commit.
async fn reorder(
    transaction: &mut Transaction<'_, Postgres>,
    treatment_id: i64,
    patient_treatment_id: Option<i64>,
    id: i64,
    position: i32,
    direction: MoveDirection,
) -> AppResult<()> {
    let max_position: i32 = sqlx::query_scalar!(
        "SELECT COALESCE(MAX(position), 0) FROM treatment_item
          WHERE treatment_id = $1 AND patient_treatment_id IS NOT DISTINCT FROM $2",
        treatment_id,
        patient_treatment_id,
    )
    .fetch_one(&mut **transaction)
    .await?
    .unwrap_or(0);

    match direction {
        MoveDirection::Up | MoveDirection::Down => {
            let target = if direction == MoveDirection::Up {
                position - 1
            } else {
                position + 1
            };
            if target < 1 || target > max_position {
                return Ok(());
            }
            // Swap with the neighbour.
            sqlx::query!(
                "UPDATE treatment_item SET position = $1
                 WHERE treatment_id = $2 AND patient_treatment_id IS NOT DISTINCT FROM $3
                   AND position = $4",
                position,
                treatment_id,
                patient_treatment_id,
                target,
            )
            .execute(&mut **transaction)
            .await?;
            sqlx::query!(
                "UPDATE treatment_item SET position = $1 WHERE id = $2",
                target,
                id
            )
            .execute(&mut **transaction)
            .await?;
        }
        MoveDirection::Top => {
            if position == 1 {
                return Ok(());
            }
            sqlx::query!(
                "UPDATE treatment_item SET position = position + 1
                 WHERE treatment_id = $1 AND patient_treatment_id IS NOT DISTINCT FROM $2
                   AND position < $3",
                treatment_id,
                patient_treatment_id,
                position,
            )
            .execute(&mut **transaction)
            .await?;
            sqlx::query!("UPDATE treatment_item SET position = 1 WHERE id = $1", id)
                .execute(&mut **transaction)
                .await?;
        }
        MoveDirection::Bottom => {
            if position == max_position {
                return Ok(());
            }
            sqlx::query!(
                "UPDATE treatment_item SET position = position - 1
                 WHERE treatment_id = $1 AND patient_treatment_id IS NOT DISTINCT FROM $2
                   AND position > $3",
                treatment_id,
                patient_treatment_id,
                position,
            )
            .execute(&mut **transaction)
            .await?;
            sqlx::query!(
                "UPDATE treatment_item SET position = $1 WHERE id = $2",
                max_position,
                id
            )
            .execute(&mut **transaction)
            .await?;
        }
    }
    Ok(())
}

#[utoipa::path(
    post,
    operation_id = "setTreatmentItemLots",
    path = "/api/treatment-items/{id}/lots",
    tag = "treatments",
    params(("id" = i64, Path,)),
    request_body = Vec<LotSelection>,
    responses((status = 200, body = TreatmentItem), (status = 409), (status = 422))
)]
pub async fn set_lots(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(selections): Json<Vec<LotSelection>>,
) -> AppResult<Json<TreatmentItem>> {
    let mut transaction = state.pool.begin().await?;
    let current = sqlx::query!(
        "SELECT treatment_id, drug_packaging_id, quantity, pack_size
         FROM treatment_item WHERE id = $1",
        id
    )
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or(AppError::NotFound)?;

    let packaging_id = current
        .drug_packaging_id
        .ok_or_else(|| AppError::BadRequest("only drug lines have lots".to_owned()))?;
    let target = stock::stock_target(&mut *transaction, packaging_id)
        .await?
        .ok_or_else(|| AppError::field("drug_packaging_id", "lot.noOriginalPackaging"))?;

    // Lot quantities are base units (ml, pieces), as a line counts them since migration 0039.
    let needed = Dispensed::of_line(current.quantity, current.pack_size).base_units(&target);
    if selections
        .iter()
        .any(|selection| selection.quantity <= Decimal::ZERO)
    {
        return Err(AppError::field("quantity", "value.mustBePositive"));
    }
    let selected: Decimal = selections.iter().map(|selection| selection.quantity).sum();
    if selected != needed {
        return Err(AppError::Validation(vec![FieldError::new(
            "quantity",
            "item.lotQuantityMismatch",
        )]));
    }
    // Every chosen lot must belong to the drug's original packaging.
    for selection in &selections {
        let belongs: Option<bool> = sqlx::query_scalar!(
            "SELECT EXISTS (SELECT 1 FROM drug_stock_lot WHERE id = $1 AND packaging_id = $2)",
            selection.lot_id,
            target.packaging_id,
        )
        .fetch_one(&mut *transaction)
        .await?;
        if !belongs.unwrap_or(false) {
            return Err(AppError::field("lot_id", "lot.notForThisPackaging"));
        }
    }

    let allocations: Vec<LotAllocation> = selections
        .into_iter()
        .map(|selection| LotAllocation {
            lot_id: selection.lot_id,
            quantity: selection.quantity,
        })
        .collect();
    stock::rewrite_draft_dispenses_with_lots(&mut transaction, id, &allocations).await?;

    transaction.commit().await?;
    let mut connection = state.pool.acquire().await?;
    load_item(&mut connection, id).await.map(Json)
}

/// Rejects a patient that does not belong to the treatment.
async fn validate_record(
    connection: &mut PgConnection,
    treatment_id: i64,
    patient_treatment_id: i64,
) -> AppResult<i64> {
    let exists: Option<bool> = sqlx::query_scalar!(
        "SELECT EXISTS (
             SELECT 1 FROM patient_treatment WHERE treatment_id = $1 AND id = $2
         )",
        treatment_id,
        patient_treatment_id,
    )
    .fetch_one(&mut *connection)
    .await?;
    if exists.unwrap_or(false) {
        Ok(patient_treatment_id)
    } else {
        Err(AppError::field(
            "patient_treatment_id",
            "item.patientNotInTreatment",
        ))
    }
}

/// The treatment's only animal record, when it has exactly one — what a new line defaults to
/// when nothing is said. An explicit "no animal" (`Attribution::Visit`) never comes here.
async fn sole_record(connection: &mut PgConnection, treatment_id: i64) -> AppResult<Option<i64>> {
    let records = sqlx::query_scalar!(
        "SELECT id FROM patient_treatment WHERE treatment_id = $1",
        treatment_id,
    )
    .fetch_all(&mut *connection)
    .await?;
    Ok(match records.as_slice() {
        [only] => Some(*only),
        _ => None,
    })
}

/// The next free position within one owner — an animal's record, or the treatment itself.
async fn next_position(
    connection: &mut PgConnection,
    treatment_id: i64,
    patient_treatment_id: Option<i64>,
) -> AppResult<i32> {
    Ok(sqlx::query_scalar!(
        "SELECT COALESCE(MAX(position), 0) + 1 FROM treatment_item
          WHERE treatment_id = $1 AND patient_treatment_id IS NOT DISTINCT FROM $2",
        treatment_id,
        patient_treatment_id,
    )
    .fetch_one(&mut *connection)
    .await?
    .unwrap_or(1))
}

/// Closes the hole a line leaves when it moves to another owner or is deleted.
async fn close_position_gap(
    connection: &mut PgConnection,
    treatment_id: i64,
    patient_treatment_id: Option<i64>,
    position: i32,
) -> AppResult<()> {
    sqlx::query!(
        "UPDATE treatment_item SET position = position - 1
          WHERE treatment_id = $1 AND patient_treatment_id IS NOT DISTINCT FROM $2
            AND position > $3",
        treatment_id,
        patient_treatment_id,
        position,
    )
    .execute(&mut *connection)
    .await?;
    Ok(())
}

pub(crate) async fn load_item(connection: &mut PgConnection, id: i64) -> AppResult<TreatmentItem> {
    let treatment_id: i64 =
        sqlx::query_scalar!("SELECT treatment_id FROM treatment_item WHERE id = $1", id)
            .fetch_optional(&mut *connection)
            .await?
            .ok_or(AppError::NotFound)?;
    let items = load_items(connection, treatment_id).await?;
    items
        .into_iter()
        .find(|item| item.id == id)
        .ok_or(AppError::NotFound)
}

/// Loads a treatment's lines in position order, each with its booked lots.
pub async fn load_items(
    connection: &mut PgConnection,
    treatment_id: i64,
) -> AppResult<Vec<TreatmentItem>> {
    let rows = sqlx::query!(
        r#"SELECT item.id, item.treatment_id, item.position,
                  item.kind AS "kind: TreatmentItemKind", item.drug_packaging_id,
                  item.service_id, item.patient_treatment_id, item.name, item.quantity,
                  item.unit AS "unit: DrugUnit",
                  item.factor, item.got_number, item.price_net, item.vat_percent, item.km,
                  item.redesignation,
                  item.km_multiplier, item.created_at,
                  item.pack_size, item.subset_size, item.subset_price_net, item.freely_divisible,
                  COALESCE(service.travel_expenses, false) AS "travel_expenses!",
                  COALESCE(service.type = 'self_defined' AND item.got_number IS NOT NULL, false)
                      AS "got_analogous!",
                  COALESCE(drug.euthanasia, false) AS "euthanasia!"
           FROM treatment_item item
           LEFT JOIN service ON service.id = item.service_id
           LEFT JOIN drug_packaging packaging ON packaging.id = item.drug_packaging_id
           LEFT JOIN drug ON drug.id = packaging.drug_id
           WHERE item.treatment_id = $1 ORDER BY item.position"#,
        treatment_id,
    )
    .fetch_all(&mut *connection)
    .await?;

    // Only the dispenses that are still in effect: a reversed one belongs to a cancelled
    // invoice and is history, not part of this line's current allocation.
    let lots = sqlx::query!(
        r#"SELECT movement.treatment_item_id, movement.lot_id, movement.quantity,
                  lot.batch_number, lot.expiration_date
           FROM drug_stock_movement movement
           JOIN drug_stock_lot lot ON lot.id = movement.lot_id
           JOIN treatment_item item ON item.id = movement.treatment_item_id
           WHERE item.treatment_id = $1
             AND movement.kind = 'dispense'
             AND NOT EXISTS (
                 SELECT 1 FROM drug_stock_movement reversal
                 WHERE reversal.reverses_movement_id = movement.id
             )
           ORDER BY movement.id"#,
        treatment_id,
    )
    .fetch_all(&mut *connection)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| {
            let pricing = dispense::pinned(
                row.pack_size,
                row.price_net,
                row.subset_size,
                row.subset_price_net,
                row.freely_divisible,
            );
            let price = money::price_line(
                row.price_net,
                row.quantity,
                row.factor,
                row.vat_percent,
                pricing.as_ref(),
            );
            TreatmentItem {
                line_net: price.line_net,
                line_gross: price.line_gross,
                dispense: pricing
                    .as_ref()
                    .zip(price.dispensed.as_ref())
                    .map(|(pricing, rows)| Dispense::new(pricing, rows)),
                price_gross: price.price_gross,
                unit_net: price.unit_net,
                redesignation: row.redesignation,
                euthanasia: row.euthanasia,
                lots: lots
                    .iter()
                    .filter(|lot| lot.treatment_item_id == Some(row.id))
                    .map(|lot| ItemLot {
                        lot_id: lot.lot_id,
                        // Dispenses are stored negative; the UI shows the dispensed amount.
                        quantity: -lot.quantity,
                        batch_number: lot.batch_number.clone(),
                        expiration_date: lot.expiration_date,
                    })
                    .collect(),
                id: row.id,
                treatment_id: row.treatment_id,
                position: row.position,
                kind: row.kind,
                drug_packaging_id: row.drug_packaging_id,
                service_id: row.service_id,
                patient_treatment_id: row.patient_treatment_id,
                name: row.name,
                quantity: row.quantity,
                unit: row.unit,
                factor: row.factor,
                got_number: row.got_number,
                price_net: row.price_net,
                vat_percent: row.vat_percent,
                km: row.km,
                km_multiplier: row.km_multiplier,
                travel_expenses: row.travel_expenses,
                got_analogous: row.got_analogous,
                created_at: row.created_at,
            }
        })
        .collect())
}

/// What a treatment's lines add up to, gross — the one place that answer is computed, so the
/// treatment page, the invoice and the dashboard cannot disagree about it.
pub async fn treatment_total_gross(
    connection: &mut PgConnection,
    treatment_id: i64,
) -> AppResult<Decimal> {
    let items = load_items(connection, treatment_id).await?;
    let groups = money::vat_summary(&billing_rows(&items));
    Ok(money::total_gross(&groups))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/treatment-items/{id}",
            axum::routing::patch(patch).delete(delete),
        )
        .route("/treatment-items/{id}/move", post(move_item))
        .route("/treatment-items/{id}/lots", post(set_lots))
}
