//! Wareneingänge kept while they are being entered (migration 0049, 2026-12-15).
//!
//! Nothing the vet enters may be lost: an intake is stored from the first field typed or the first
//! pack scanned, and a forgotten "Preis korrekt – hinzufügen" leaves it on the drug's page,
//! highlighted as incomplete, to be resumed or deleted. Booking it goes through the same
//! `lots::book_intake` as an intake booked directly, and deletes the draft in that transaction.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::AppState;
use crate::api::common::double_option;
use crate::api::lots::{self, CreateIntake, Lot};
use crate::api::suppliers::blank_to_null;
use crate::domain::enums::DrugUnit;
use crate::error::{AppError, AppResult};

/// A Wareneingang not booked yet: what was entered so far, and what booking still needs.
#[derive(Debug, Serialize, ToSchema)]
pub struct StockIntakeDraft {
    pub id: i64,
    /// The drug's original packaging the intake is for.
    pub packaging_id: i64,
    pub drug_id: i64,
    pub drug_name: Option<String>,
    pub unit: Option<DrugUnit>,
    /// What one package holds.
    pub packaging_quantity: Option<Decimal>,
    /// The packaging's list price now — what booking confirms unless another one was typed.
    pub current_list_price_net: Option<Decimal>,
    pub arrival_date: Option<NaiveDate>,
    pub packages_received: Option<i32>,
    pub batch_number: Option<String>,
    pub expiration_date: Option<NaiveDate>,
    /// The list price as typed; `null` confirms the current one.
    pub list_price_net: Option<Decimal>,
    /// What booking still needs: `packages_received`, and `list_price_net` when there is no
    /// price at all.
    pub missing_fields: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// The fields of an intake draft. Absent leaves a field as it is, `null` empties it — on
/// creation, absent and `null` alike leave it empty.
#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct PatchStockIntakeDraft {
    #[serde(default, deserialize_with = "double_option")]
    pub arrival_date: Option<Option<NaiveDate>>,
    #[serde(default, deserialize_with = "double_option")]
    pub packages_received: Option<Option<i32>>,
    #[serde(default, deserialize_with = "double_option")]
    pub batch_number: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub expiration_date: Option<Option<NaiveDate>>,
    #[serde(default, deserialize_with = "double_option")]
    pub list_price_net: Option<Option<Decimal>>,
}

impl PatchStockIntakeDraft {
    /// The same refusals as booking, at the field that was typed.
    fn check(&self) -> AppResult<()> {
        if self
            .packages_received
            .flatten()
            .is_some_and(|packages| packages <= 0)
        {
            return Err(AppError::field("packages_received", "value.mustBePositive"));
        }
        if self
            .list_price_net
            .flatten()
            .is_some_and(|price| price <= Decimal::ZERO)
        {
            return Err(AppError::field("list_price_net", "value.mustBePositive"));
        }
        Ok(())
    }
}

fn missing_fields(
    packages_received: Option<i32>,
    list_price_net: Option<Decimal>,
    current_list_price_net: Option<Decimal>,
) -> Vec<String> {
    let mut missing = Vec::new();
    if packages_received.is_none() {
        missing.push("packages_received".to_owned());
    }
    if list_price_net.or(current_list_price_net).is_none() {
        missing.push("list_price_net".to_owned());
    }
    missing
}

/// Row shape shared by the queries below.
struct Row {
    id: i64,
    packaging_id: i64,
    drug_id: i64,
    drug_name: Option<String>,
    unit: Option<DrugUnit>,
    packaging_quantity: Option<Decimal>,
    current_list_price_net: Option<Decimal>,
    arrival_date: Option<NaiveDate>,
    packages_received: Option<i32>,
    batch_number: Option<String>,
    expiration_date: Option<NaiveDate>,
    list_price_net: Option<Decimal>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<Row> for StockIntakeDraft {
    fn from(row: Row) -> Self {
        Self {
            missing_fields: missing_fields(
                row.packages_received,
                row.list_price_net,
                row.current_list_price_net,
            ),
            id: row.id,
            packaging_id: row.packaging_id,
            drug_id: row.drug_id,
            drug_name: row.drug_name,
            unit: row.unit,
            packaging_quantity: row.packaging_quantity,
            current_list_price_net: row.current_list_price_net,
            arrival_date: row.arrival_date,
            packages_received: row.packages_received,
            batch_number: row.batch_number,
            expiration_date: row.expiration_date,
            list_price_net: row.list_price_net,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

async fn load(pool: &sqlx::PgPool, id: i64) -> AppResult<StockIntakeDraft> {
    let row = sqlx::query_as!(
        Row,
        r#"SELECT draft.id, draft.packaging_id, packaging.drug_id, drug.name AS drug_name,
                  packaging.unit AS "unit: DrugUnit", packaging.quantity AS packaging_quantity,
                  packaging.list_price_net AS current_list_price_net,
                  draft.arrival_date, draft.packages_received, draft.batch_number,
                  draft.expiration_date, draft.list_price_net,
                  draft.created_at, draft.updated_at
           FROM stock_intake_draft draft
           JOIN drug_packaging packaging ON packaging.id = draft.packaging_id
           JOIN drug ON drug.id = packaging.drug_id
           WHERE draft.id = $1"#,
        id,
    )
    .fetch_optional(pool)
    .await?
    .ok_or(AppError::NotFound)?;
    Ok(row.into())
}

#[utoipa::path(
    post,
    path = "/api/packagings/{id}/intake-drafts",
    operation_id = "createIntakeDraft",
    params(("id" = i64, Path, description = "The drug's original packaging")),
    request_body = PatchStockIntakeDraft,
    responses(
        (status = 200, body = StockIntakeDraft),
        (status = 422, description = "Not an original packaging, or a value below zero")
    ),
    tag = "pharmacy"
)]
pub async fn create(
    State(state): State<AppState>,
    Path(packaging_id): Path<i64>,
    Json(body): Json<PatchStockIntakeDraft>,
) -> AppResult<Json<StockIntakeDraft>> {
    body.check()?;
    let original = sqlx::query_scalar!(
        "SELECT EXISTS (SELECT 1 FROM drug_packaging WHERE id = $1 AND kind = 'original') AS \"original!\"",
        packaging_id,
    )
    .fetch_one(&state.pool)
    .await?;
    if !original {
        return Err(AppError::field("packaging_id", "lot.originalPackagingOnly"));
    }
    let id: i64 = sqlx::query_scalar!(
        r#"INSERT INTO stock_intake_draft
               (packaging_id, arrival_date, packages_received, batch_number, expiration_date,
                list_price_net)
           VALUES ($1, $2, $3, $4, $5, $6)
           RETURNING id"#,
        packaging_id,
        body.arrival_date.flatten(),
        body.packages_received.flatten(),
        blank_to_null(&body.batch_number),
        body.expiration_date.flatten(),
        body.list_price_net.flatten(),
    )
    .fetch_one(&state.pool)
    .await?;
    Ok(Json(load(&state.pool, id).await?))
}

#[utoipa::path(
    get,
    path = "/api/drugs/{id}/intake-drafts",
    operation_id = "listIntakeDrafts",
    params(("id" = i64, Path, description = "Drug id")),
    responses((status = 200, body = Vec<StockIntakeDraft>)),
    tag = "pharmacy"
)]
pub async fn list(
    State(state): State<AppState>,
    Path(drug_id): Path<i64>,
) -> AppResult<Json<Vec<StockIntakeDraft>>> {
    let rows = sqlx::query_as!(
        Row,
        r#"SELECT draft.id, draft.packaging_id, packaging.drug_id, drug.name AS drug_name,
                  packaging.unit AS "unit: DrugUnit", packaging.quantity AS packaging_quantity,
                  packaging.list_price_net AS current_list_price_net,
                  draft.arrival_date, draft.packages_received, draft.batch_number,
                  draft.expiration_date, draft.list_price_net,
                  draft.created_at, draft.updated_at
           FROM stock_intake_draft draft
           JOIN drug_packaging packaging ON packaging.id = draft.packaging_id
           JOIN drug ON drug.id = packaging.drug_id
           WHERE packaging.drug_id = $1
           ORDER BY draft.created_at, draft.id"#,
        drug_id,
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

#[utoipa::path(
    get,
    path = "/api/intake-drafts/{id}",
    operation_id = "getIntakeDraft",
    params(("id" = i64, Path, description = "Intake draft id")),
    responses((status = 200, body = StockIntakeDraft), (status = 404)),
    tag = "pharmacy"
)]
pub async fn get_one(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> AppResult<Json<StockIntakeDraft>> {
    Ok(Json(load(&state.pool, id).await?))
}

#[utoipa::path(
    patch,
    path = "/api/intake-drafts/{id}",
    operation_id = "patchIntakeDraft",
    params(("id" = i64, Path, description = "Intake draft id")),
    request_body = PatchStockIntakeDraft,
    responses(
        (status = 200, body = StockIntakeDraft),
        (status = 404),
        (status = 422, description = "A value below zero")
    ),
    tag = "pharmacy"
)]
pub async fn patch(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<PatchStockIntakeDraft>,
) -> AppResult<Json<StockIntakeDraft>> {
    body.check()?;
    let updated = sqlx::query!(
        r#"UPDATE stock_intake_draft SET
               arrival_date      = CASE WHEN $2 THEN $3 ELSE arrival_date END,
               packages_received = CASE WHEN $4 THEN $5 ELSE packages_received END,
               batch_number      = CASE WHEN $6 THEN $7 ELSE batch_number END,
               expiration_date   = CASE WHEN $8 THEN $9 ELSE expiration_date END,
               list_price_net    = CASE WHEN $10 THEN $11 ELSE list_price_net END
           WHERE id = $1"#,
        id,
        body.arrival_date.is_some(),
        body.arrival_date.flatten(),
        body.packages_received.is_some(),
        body.packages_received.flatten(),
        body.batch_number.is_some(),
        blank_to_null(&body.batch_number),
        body.expiration_date.is_some(),
        body.expiration_date.flatten(),
        body.list_price_net.is_some(),
        body.list_price_net.flatten(),
    )
    .execute(&state.pool)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(AppError::NotFound);
    }
    Ok(Json(load(&state.pool, id).await?))
}

#[utoipa::path(
    delete,
    path = "/api/intake-drafts/{id}",
    operation_id = "deleteIntakeDraft",
    params(("id" = i64, Path, description = "Intake draft id")),
    responses((status = 204), (status = 404)),
    tag = "pharmacy"
)]
pub async fn delete(State(state): State<AppState>, Path(id): Path<i64>) -> AppResult<StatusCode> {
    let deleted = sqlx::query!("DELETE FROM stock_intake_draft WHERE id = $1", id)
        .execute(&state.pool)
        .await?;
    if deleted.rows_affected() == 0 {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Books the intake as a lot — with the list price typed, else the current one, which booking
/// confirms — and deletes the draft, both or neither.
#[utoipa::path(
    post,
    path = "/api/intake-drafts/{id}/book",
    operation_id = "bookIntakeDraft",
    params(("id" = i64, Path, description = "Intake draft id")),
    responses(
        (status = 200, body = Lot, description = "The lot booked; the draft is gone"),
        (status = 404),
        (status = 422, description = "Packages or a list price missing, or the packaging incomplete")
    ),
    tag = "pharmacy"
)]
pub async fn book(State(state): State<AppState>, Path(id): Path<i64>) -> AppResult<Json<Lot>> {
    let mut transaction = state.pool.begin().await?;
    let draft = sqlx::query!(
        r#"SELECT packaging_id, arrival_date, packages_received, batch_number, expiration_date,
                  list_price_net
           FROM stock_intake_draft WHERE id = $1 FOR UPDATE"#,
        id,
    )
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or(AppError::NotFound)?;
    let packages_received = draft
        .packages_received
        .ok_or_else(|| AppError::field("packages_received", "field.required"))?;

    let lot_id = lots::book_intake(
        &mut transaction,
        &state.config.pharmacy,
        draft.packaging_id,
        &CreateIntake {
            arrival_date: draft.arrival_date,
            packages_received,
            batch_number: draft.batch_number,
            expiration_date: draft.expiration_date,
            list_price_net: draft.list_price_net,
        },
    )
    .await?;
    sqlx::query!("DELETE FROM stock_intake_draft WHERE id = $1", id)
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;
    Ok(Json(lots::load_lot(&state.pool, lot_id).await?))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/packagings/{id}/intake-drafts", post(create))
        .route("/drugs/{id}/intake-drafts", get(list))
        .route(
            "/intake-drafts/{id}",
            get(get_one).patch(patch).delete(delete),
        )
        .route("/intake-drafts/{id}/book", post(book))
}
