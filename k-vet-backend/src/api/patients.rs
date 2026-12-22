//! Patients: the practice's animal index, with photo, files and warnings (T044).

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sqlx::types::Json as Jsonb;
use utoipa::ToSchema;

use crate::AppState;
use crate::api::attachments;
use crate::api::common::{ListQuery, double_option, ensure_deletable, in_order, in_use};
use crate::api::treatments;
use crate::domain::draft::{missing_fields, recompute_draft};
use crate::domain::enums::InvoiceStatus;
use crate::domain::rich_text::RichText;
use crate::error::{AppError, AppResult};

#[derive(Debug, Serialize, ToSchema)]
pub struct Patient {
    pub id: i64,
    pub customer_id: Option<i64>,
    /// Customer name, so lists and pickers can show the owner.
    pub customer_name: Option<String>,
    pub name: Option<String>,
    /// `female`, `male` or `unknown`.
    pub sex: Option<String>,
    pub species: Option<String>,
    pub race: Option<String>,
    pub colour: Option<String>,
    /// Weight in kilograms, one decimal. A single current value: each weighing replaces the
    /// last, so there is no history.
    pub weight_kg: Option<Decimal>,
    pub date_of_birth: Option<NaiveDate>,
    pub photo_attachment_id: Option<i64>,
    pub date_of_death: Option<NaiveDate>,
    pub chip_number: Option<String>,
    pub eu_passport_number: Option<String>,
    pub warning_remark: Option<String>,
    pub neutered: bool,
    pub insured: bool,
    pub archived: bool,
    pub draft: bool,
    pub missing_fields: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct CreatePatient {
    /// Pre-selects the owner when the patient is created from a customer page.
    pub customer_id: Option<i64>,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct PatchPatient {
    #[serde(default, deserialize_with = "double_option")]
    pub customer_id: Option<Option<i64>>,
    #[serde(default, deserialize_with = "double_option")]
    pub name: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub sex: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub species: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub race: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub colour: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub weight_kg: Option<Option<Decimal>>,
    #[serde(default, deserialize_with = "double_option")]
    pub date_of_birth: Option<Option<NaiveDate>>,
    #[serde(default, deserialize_with = "double_option")]
    pub photo_attachment_id: Option<Option<i64>>,
    #[serde(default, deserialize_with = "double_option")]
    pub date_of_death: Option<Option<NaiveDate>>,
    #[serde(default, deserialize_with = "double_option")]
    pub chip_number: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub eu_passport_number: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub warning_remark: Option<Option<String>>,
    pub neutered: Option<bool>,
    pub insured: Option<bool>,
}

/// Files a customer brought along, kept per patient with the date they refer to.
#[derive(Debug, Serialize, ToSchema)]
pub struct PatientFile {
    pub id: i64,
    pub orig_name: String,
    pub mime_type: String,
    pub size_bytes: i64,
    pub reference_date: Option<NaiveDate>,
    pub note: Option<String>,
    pub has_thumbnail: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct PatchPatientFile {
    #[serde(default, deserialize_with = "double_option")]
    pub reference_date: Option<Option<NaiveDate>>,
    #[serde(default, deserialize_with = "double_option")]
    pub note: Option<Option<String>>,
}

#[utoipa::path(
    get,
    path = "/api/patients",
    operation_id = "listPatients",
    tag = "patients",
    params(ListQuery, ("customer_id" = Option<i64>, Query, description = "Only this customer's animals")),
    responses((status = 200, body = Vec<Patient>))
)]
pub async fn list(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
    Query(filter): Query<PatientFilter>,
) -> AppResult<Json<Vec<Patient>>> {
    let ids = sqlx::query_scalar!(
        r#"SELECT patient.id
           FROM patient
           LEFT JOIN customer ON customer.id = patient.customer_id
           WHERE ($2 OR NOT patient.archived)
             AND ($3::bigint IS NULL OR patient.customer_id = $3)
             AND ($1::text IS NULL
                  OR patient.name ILIKE '%' || $1 || '%'
                  OR patient.chip_number ILIKE '%' || $1 || '%'
                  OR customer.last_name ILIKE '%' || $1 || '%')
           ORDER BY patient.name NULLS LAST, patient.id
           LIMIT $4 OFFSET $5"#,
        query.search(),
        query.include_archived(),
        filter.customer_id,
        query.limit(),
        query.offset(),
    )
    .fetch_all(&state.pool)
    .await?;

    load_many(&state.pool, &ids).await.map(Json)
}

#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PatientFilter {
    pub customer_id: Option<i64>,
}

#[utoipa::path(
    post,
    path = "/api/patients",
    operation_id = "createPatient",
    tag = "patients",
    request_body = CreatePatient,
    responses((status = 200, description = "An empty draft, ready for auto-save", body = Patient))
)]
pub async fn create(
    State(state): State<AppState>,
    Json(body): Json<CreatePatient>,
) -> AppResult<Json<Patient>> {
    if let Some(customer_id) = body.customer_id {
        ensure_customer_complete(&mut *state.pool.acquire().await?, customer_id).await?;
    }
    let id: i64 = sqlx::query_scalar!(
        "INSERT INTO patient (customer_id) VALUES ($1) RETURNING id",
        body.customer_id,
    )
    .fetch_one(&state.pool)
    .await?;
    Ok(Json(load(&state.pool, id).await?))
}

#[utoipa::path(
    get,
    path = "/api/patients/{id}",
    operation_id = "getPatient",
    tag = "patients",
    params(("id" = i64, Path,)),
    responses((status = 200, body = Patient), (status = 404))
)]
pub async fn detail(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> AppResult<Json<Patient>> {
    Ok(Json(load(&state.pool, id).await?))
}

#[utoipa::path(
    patch,
    path = "/api/patients/{id}",
    operation_id = "patchPatient",
    tag = "patients",
    params(("id" = i64, Path,)),
    request_body = PatchPatient,
    responses((status = 200, body = Patient), (status = 404), (status = 422))
)]
pub async fn patch(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<PatchPatient>,
) -> AppResult<Json<Patient>> {
    // The column is NUMERIC(5,1), so Postgres would silently round a second decimal away. The
    // form never sends one — it rounds as the vet types, like every other number field — so this
    // guards the API against a client that would otherwise have its value quietly changed.
    if let Some(Some(weight)) = body.weight_kg {
        if weight.scale() > 1 {
            return Err(AppError::field("weight_kg", "value.tooPrecise"));
        }
        if weight <= Decimal::ZERO {
            return Err(AppError::field("weight_kg", "value.mustBePositive"));
        }
    }

    let mut transaction = state.pool.begin().await?;

    let current = sqlx::query!(
        "SELECT customer_id, name, sex, species, date_of_death, archived, draft
         FROM patient WHERE id = $1 FOR UPDATE",
        id,
    )
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or(AppError::NotFound)?;

    if let Some(Some(customer_id)) = body.customer_id
        && Some(customer_id) != current.customer_id
    {
        ensure_customer_complete(&mut transaction, customer_id).await?;
    }

    if let Some(Some(sex)) = &body.sex
        && !["female", "male", "unknown"].contains(&sex.as_str())
    {
        return Err(AppError::field("sex", "patient.sex.invalid"));
    }

    let text_present = |patched: &Option<Option<String>>, stored: &Option<String>| match patched {
        Some(value) => value.as_ref().is_some_and(|text| !text.trim().is_empty()),
        None => stored.is_some(),
    };
    let customer_present = match &body.customer_id {
        Some(value) => value.is_some(),
        None => current.customer_id.is_some(),
    };
    let draft = recompute_draft(
        current.draft,
        &[
            ("customer_id", customer_present),
            ("name", text_present(&body.name, &current.name)),
            ("sex", text_present(&body.sex, &current.sex)),
            ("species", text_present(&body.species, &current.species)),
        ],
    )?;

    // A recorded date of death archives the patient (FR-009).
    let date_of_death = match body.date_of_death {
        Some(value) => value,
        None => current.date_of_death,
    };
    let archived = current.archived || date_of_death.is_some();

    sqlx::query!(
        r#"UPDATE patient SET
               customer_id         = CASE WHEN $2  THEN $3  ELSE customer_id END,
               name                = CASE WHEN $4  THEN $5  ELSE name END,
               sex                 = CASE WHEN $6  THEN $7  ELSE sex END,
               species             = CASE WHEN $8  THEN $9  ELSE species END,
               race                = CASE WHEN $10 THEN $11 ELSE race END,
               colour              = CASE WHEN $12 THEN $13 ELSE colour END,
               date_of_birth       = CASE WHEN $14 THEN $15 ELSE date_of_birth END,
               photo_attachment_id = CASE WHEN $16 THEN $17 ELSE photo_attachment_id END,
               date_of_death       = CASE WHEN $18 THEN $19 ELSE date_of_death END,
               chip_number         = CASE WHEN $20 THEN $21 ELSE chip_number END,
               eu_passport_number  = CASE WHEN $22 THEN $23 ELSE eu_passport_number END,
               warning_remark      = CASE WHEN $24 THEN $25 ELSE warning_remark END,
               weight_kg           = CASE WHEN $26 THEN $27 ELSE weight_kg END,
               neutered            = COALESCE($28, neutered),
               insured             = COALESCE($29, insured),
               archived            = $30,
               draft               = $31
           WHERE id = $1"#,
        id,
        body.customer_id.is_some(),
        body.customer_id.flatten(),
        body.name.is_some(),
        blank_to_null(&body.name),
        body.sex.is_some(),
        blank_to_null(&body.sex),
        body.species.is_some(),
        blank_to_null(&body.species),
        body.race.is_some(),
        blank_to_null(&body.race),
        body.colour.is_some(),
        blank_to_null(&body.colour),
        body.date_of_birth.is_some(),
        body.date_of_birth.flatten(),
        body.photo_attachment_id.is_some(),
        body.photo_attachment_id.flatten(),
        body.date_of_death.is_some(),
        body.date_of_death.flatten(),
        body.chip_number.is_some(),
        blank_to_null(&body.chip_number),
        body.eu_passport_number.is_some(),
        blank_to_null(&body.eu_passport_number),
        body.warning_remark.is_some(),
        blank_to_null(&body.warning_remark),
        body.weight_kg.is_some(),
        body.weight_kg.flatten(),
        body.neutered,
        body.insured,
        archived,
        draft,
    )
    .execute(&mut *transaction)
    .await?;

    // Just become an animal a visit can have — complete, alive, its customer's — it goes onto
    // that customer's visits still waiting for one, when it is their only animal: entered on a
    // new customer's page after their appointment was made, it is the animal that comes.
    let customer_id = match body.customer_id {
        Some(value) => value,
        None => current.customer_id,
    };
    let became_eligible =
        !draft && !archived && (current.draft || customer_id != current.customer_id);
    if became_eligible && let Some(customer_id) = customer_id {
        treatments::attach_only_animal_to_open_visits(&mut transaction, customer_id).await?;
    }

    transaction.commit().await?;
    Ok(Json(load(&state.pool, id).await?))
}

/// The customer comes first (decided 2026-11-17): an animal is only made for, or moved to, a
/// customer who is complete — address and all — as the customer's page and the appointment's
/// "Neues Tier …" only offer it then. A customer never becomes incomplete again, so an animal
/// once there stays valid.
async fn ensure_customer_complete(
    connection: &mut sqlx::PgConnection,
    customer_id: i64,
) -> AppResult<()> {
    let draft: Option<bool> =
        sqlx::query_scalar!("SELECT draft FROM customer WHERE id = $1", customer_id)
            .fetch_optional(&mut *connection)
            .await?;
    match draft {
        None => Err(AppError::field("customer_id", "record.notFound")),
        Some(true) => Err(AppError::field("customer_id", "patient.customerIncomplete")),
        Some(false) => Ok(()),
    }
}

fn blank_to_null(value: &Option<Option<String>>) -> Option<String> {
    value
        .clone()
        .flatten()
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

#[utoipa::path(
    post,
    path = "/api/patients/{id}/archive",
    operation_id = "archivePatient",
    tag = "patients",
    params(("id" = i64, Path,)),
    responses((status = 200, body = Patient))
)]
pub async fn archive(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> AppResult<Json<Patient>> {
    set_archived(&state, id, true).await
}

#[utoipa::path(
    post,
    path = "/api/patients/{id}/unarchive",
    operation_id = "unarchivePatient",
    tag = "patients",
    params(("id" = i64, Path,)),
    responses(
        (status = 200, body = Patient),
        (status = 409, description = "A deceased patient stays archived")
    )
)]
pub async fn unarchive(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> AppResult<Json<Patient>> {
    let deceased: Option<NaiveDate> =
        sqlx::query_scalar!("SELECT date_of_death FROM patient WHERE id = $1", id)
            .fetch_optional(&state.pool)
            .await?
            .ok_or(AppError::NotFound)?;
    if deceased.is_some() {
        return Err(AppError::Conflict(
            "a patient with a date of death stays archived".to_owned(),
        ));
    }
    set_archived(&state, id, false).await
}

async fn set_archived(state: &AppState, id: i64, archived: bool) -> AppResult<Json<Patient>> {
    let updated = sqlx::query!(
        "UPDATE patient SET archived = $2 WHERE id = $1",
        id,
        archived
    )
    .execute(&state.pool)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(AppError::NotFound);
    }
    Ok(Json(load(&state.pool, id).await?))
}

#[utoipa::path(
    get,
    path = "/api/patients/{id}/files",
    operation_id = "listPatientFiles",
    tag = "patients",
    params(("id" = i64, Path,)),
    responses((status = 200, body = Vec<PatientFile>))
)]
pub async fn list_files(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> AppResult<Json<Vec<PatientFile>>> {
    let files = sqlx::query_as!(
        PatientFile,
        r#"SELECT id, orig_name, mime_type, size_bytes, reference_date, note, has_thumbnail,
                  created_at
           FROM attachment
           WHERE patient_id = $1 AND kind = 'patient_file'
           ORDER BY COALESCE(reference_date, created_at::date) DESC, id DESC"#,
        id,
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(files))
}

/// One visit this animal was part of, as the patient page lists them.
#[derive(Debug, Serialize, ToSchema)]
pub struct PatientTreatmentSummary {
    /// The `patient_treatment` record — the animal's tab the list opens.
    pub id: i64,
    pub treatment_id: i64,
    /// The visit's appointment, whose page holds the animal's record as one of its tabs.
    pub appointment_id: i64,
    /// The visit's date; the record has none of its own.
    pub starts_at: Option<DateTime<Utc>>,
    /// The reason as plain text, formatting dropped — the list shows it on one line.
    pub treatment_reason: Option<String>,
    /// The visit's invoice, when it has one that was not cancelled.
    pub invoice_number: Option<String>,
    pub invoice_status: Option<InvoiceStatus>,
}

#[utoipa::path(
    get,
    path = "/api/patients/{id}/treatments",
    operation_id = "listPatientTreatmentsOfPatient",
    tag = "patients",
    params(("id" = i64, Path,)),
    responses((status = 200, description = "Newest visit first", body = Vec<PatientTreatmentSummary>))
)]
pub async fn list_treatments(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> AppResult<Json<Vec<PatientTreatmentSummary>>> {
    // A cancelled invoice is history, not what this visit was billed under — the same rule the
    // treatment page applies (`api::invoices`), so the two cannot disagree about it.
    let rows = sqlx::query!(
        r#"SELECT record.id, record.treatment_id,
                  record.treatment_reason AS "treatment_reason: Jsonb<RichText>",
                  appointment.id AS appointment_id, appointment.starts_at,
                  invoice.invoice_number AS "invoice_number?",
                  invoice.status AS "invoice_status?: InvoiceStatus"
           FROM patient_treatment record
           JOIN treatment ON treatment.id = record.treatment_id
           JOIN appointment ON appointment.id = treatment.appointment_id
           LEFT JOIN invoice ON invoice.treatment_id = record.treatment_id
                            AND invoice.status <> 'cancelled'
           WHERE record.patient_id = $1
           ORDER BY appointment.starts_at DESC NULLS LAST, record.id DESC"#,
        id,
    )
    .fetch_all(&state.pool)
    .await?;

    Ok(Json(
        rows.into_iter()
            .map(|row| PatientTreatmentSummary {
                id: row.id,
                treatment_id: row.treatment_id,
                appointment_id: row.appointment_id,
                starts_at: row.starts_at,
                treatment_reason: row.treatment_reason.map(|document| document.plain_text()),
                invoice_number: row.invoice_number,
                invoice_status: row.invoice_status,
            })
            .collect(),
    ))
}

#[utoipa::path(
    patch,
    path = "/api/patient-files/{id}",
    operation_id = "patchPatientFile",
    tag = "patients",
    params(("id" = i64, Path,)),
    request_body = PatchPatientFile,
    responses((status = 200, body = PatientFile), (status = 404))
)]
pub async fn patch_file(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<PatchPatientFile>,
) -> AppResult<Json<PatientFile>> {
    let file = sqlx::query_as!(
        PatientFile,
        r#"UPDATE attachment SET
               reference_date = CASE WHEN $2 THEN $3 ELSE reference_date END,
               note           = CASE WHEN $4 THEN $5 ELSE note END
           WHERE id = $1 AND kind = 'patient_file'
           RETURNING id, orig_name, mime_type, size_bytes, reference_date, note, has_thumbnail,
                     created_at"#,
        id,
        body.reference_date.is_some(),
        body.reference_date.flatten(),
        body.note.is_some(),
        body.note.clone().flatten(),
    )
    .fetch_optional(&state.pool)
    .await?
    .ok_or(AppError::NotFound)?;
    Ok(Json(file))
}

pub async fn load(pool: &sqlx::PgPool, id: i64) -> AppResult<Patient> {
    load_many(pool, &[id])
        .await?
        .pop()
        .ok_or(AppError::NotFound)
}

/// Those of `ids` that exist, in that order.
async fn load_many(pool: &sqlx::PgPool, ids: &[i64]) -> AppResult<Vec<Patient>> {
    let rows = sqlx::query!(
        r#"SELECT patient.id AS "id!", patient.customer_id, patient.name, patient.sex, patient.species,
                  patient.race, patient.colour, patient.weight_kg, patient.date_of_birth,
                  patient.photo_attachment_id, patient.date_of_death, patient.chip_number,
                  patient.eu_passport_number, patient.warning_remark, patient.neutered AS "neutered!",
                  patient.insured AS "insured!", patient.archived AS "archived!", patient.draft AS "draft!", patient.created_at AS "created_at!",
                  patient.updated_at AS "updated_at!",
                  customer.first_name AS "customer_first_name?",
                  customer.last_name AS "customer_last_name?"
           FROM patient
           LEFT JOIN customer ON customer.id = patient.customer_id
           WHERE patient.id = ANY($1)"#,
        ids,
    )
    .fetch_all(pool)
    .await?;

    let patients = rows
        .into_iter()
        .map(|row| {
            let customer_name = match (&row.customer_first_name, &row.customer_last_name) {
                (None, None) => None,
                (first, last) => Some(
                    [first.clone(), last.clone()]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join(" "),
                ),
            };

            let missing_fields = missing_fields(&[
                ("customer_id", row.customer_id.is_some()),
                ("name", row.name.is_some()),
                ("sex", row.sex.is_some()),
                ("species", row.species.is_some()),
            ])
            .into_iter()
            .map(str::to_owned)
            .collect();

            Patient {
                id: row.id,
                customer_id: row.customer_id,
                customer_name,
                name: row.name,
                sex: row.sex,
                species: row.species,
                race: row.race,
                colour: row.colour,
                weight_kg: row.weight_kg,
                date_of_birth: row.date_of_birth,
                photo_attachment_id: row.photo_attachment_id,
                date_of_death: row.date_of_death,
                chip_number: row.chip_number,
                eu_passport_number: row.eu_passport_number,
                warning_remark: row.warning_remark,
                neutered: row.neutered,
                insured: row.insured,
                archived: row.archived,
                draft: row.draft,
                missing_fields,
                created_at: row.created_at,
                updated_at: row.updated_at,
            }
        })
        .collect();
    Ok(in_order(ids, patients, |patient| patient.id))
}

#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct RaceFilter {
    /// Only the races recorded for this Tierart; absent means all of them.
    pub species: Option<String>,
}

#[utoipa::path(
    get,
    path = "/api/patients/races",
    operation_id = "listRaces",
    tag = "patients",
    params(RaceFilter),
    responses((status = 200, description = "Races already recorded, alphabetical", body = Vec<String>))
)]
pub async fn races(
    State(state): State<AppState>,
    Query(filter): Query<RaceFilter>,
) -> AppResult<Json<Vec<String>>> {
    // An editable select of what the practice has already seen. Scoped by Tierart, because
    // the breeds of a dog are no help while entering a rabbit.
    let species = filter
        .species
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let races = sqlx::query_scalar!(
        "SELECT DISTINCT race FROM patient
          WHERE race IS NOT NULL AND race <> ''
            AND ($1::text IS NULL OR lower(species) = lower($1))
          ORDER BY race",
        species,
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(races.into_iter().flatten().collect()))
}

/// Deletes an incomplete animal, with its files (the monthly sweep removes their bytes).
#[utoipa::path(
    delete,
    path = "/api/patients/{id}",
    operation_id = "deletePatient",
    tag = "patients",
    params(("id" = i64, Path,)),
    responses(
        (status = 204, description = "Deleted"),
        (status = 409, description = "Complete (archive it instead), or still in use")
    )
)]
pub async fn delete(State(state): State<AppState>, Path(id): Path<i64>) -> AppResult<StatusCode> {
    let mut transaction = state.pool.begin().await?;
    let draft = sqlx::query_scalar!("SELECT draft FROM patient WHERE id = $1 FOR UPDATE", id)
        .fetch_optional(&mut *transaction)
        .await?;
    ensure_deletable(draft)?;
    // Their rows go with the record (ON DELETE CASCADE); the bytes on the disk do not.
    let files = sqlx::query_scalar!(
        "SELECT sha256 FROM attachment
          WHERE patient_id = $1",
        id,
    )
    .fetch_all(&mut *transaction)
    .await?;
    sqlx::query!("DELETE FROM patient WHERE id = $1", id)
        .execute(&mut *transaction)
        .await
        .map_err(in_use)?;
    transaction.commit().await.map_err(in_use)?;
    attachments::remove_unused_files(&state.pool, &state.files, &files).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/patients/races", get(races))
        .route("/patients", get(list).post(create))
        .route("/patients/{id}", get(detail).patch(patch).delete(delete))
        .route("/patients/{id}/archive", post(archive))
        .route("/patients/{id}/unarchive", post(unarchive))
        .route("/patients/{id}/files", get(list_files))
        .route("/patients/{id}/treatments", get(list_treatments))
        .route("/patient-files/{id}", axum::routing::patch(patch_file))
}
