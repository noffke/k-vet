//! The landing dashboard (T072).
//!
//! Everything here is work the vet would otherwise have to go looking for (FR-036): the money
//! that has not arrived yet, what is still waiting for the bookkeeper, and which stock is about
//! to expire while it is still worth something.
//!
//! Three ways a treated animal never turns into paid work, and each is its own list because
//! each has its own remedy: the treatment was never billed, the invoice was never released, or
//! the invoice was released and never reached the customer.

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use utoipa::ToSchema;

use crate::AppState;
use crate::api::{appointments, invoices, mail_queue, treatment_items, treatments};
use crate::domain::enums::InvoiceStatus;
use crate::error::AppResult;

/// How many expiring lots the dashboard shows before it stops being a glance.
const EXPIRING_LOTS: i64 = 5;
/// The same for each money-at-risk list; the count says how many more there are.
const AT_RISK_ROWS: i64 = 5;

#[derive(Debug, Serialize, ToSchema)]
pub struct Dashboard {
    /// Sent invoices not yet handed over to bookkeeping.
    pub pending_invoice_count: i64,
    /// Treatments that were worked and billed to nobody.
    pub unbilled: AtRisk,
    /// Invoices written but never released.
    pub unreleased: AtRisk,
    /// Invoices released and not yet sent to the customer: a mail waiting for its time or for
    /// the queue's next run, one that failed on the way out, or none at all. Each entry says
    /// which through its `email_queue`; the failed ones come first.
    pub unsent: AtRisk,
    /// Invoices not yet at the customer whose PDF no longer shows the treatment — positions
    /// changed since it was made. All of them, oldest first: each needs its invoice updated.
    pub stale_pdfs: AtRisk,
    /// The lots expiring soonest that still hold stock.
    pub expiring_lots: Vec<ExpiringLot>,
    /// Drugs whose stock is below their Mindestbestand — all of them, the furthest below
    /// first: each is to be reordered.
    pub low_stock: Vec<LowStock>,
    /// Drugs the coming visits want to be brought, more than the shelf holds (migration 0048)
    /// — to be ordered; the most urgent first. Empty once a Wareneingang covers them.
    pub reminders_to_order: Vec<ToOrder>,
    /// Every invoice mail that failed on the way out — still being retried, or given up —
    /// oldest failure first, all of them: each needs a decision (retry, or remove and post).
    pub failed_mails: Vec<FailedMail>,
}

/// A failed invoice mail, with what the vet needs to recognise the invoice.
#[derive(Debug, Serialize, ToSchema)]
pub struct FailedMail {
    pub mail: mail_queue::QueuedEmail,
    /// The appointment the invoice belongs to is where it is resolved.
    pub treatment_id: i64,
    pub invoice_number: String,
    pub customer_name: String,
    pub patients: Vec<String>,
}

/// One money-at-risk list: the oldest few cases, and how many there are in all.
#[derive(Debug, Serialize, ToSchema)]
pub struct AtRisk {
    pub count: i64,
    pub entries: Vec<AtRiskEntry>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AtRiskEntry {
    /// Every case is resolved on the treatment page, so that is where a row leads.
    pub treatment_id: i64,
    /// Absent while no invoice exists.
    pub invoice_number: Option<String>,
    /// The invoice's date, or the visit's while there is no invoice.
    pub date: Option<NaiveDate>,
    pub customer_name: String,
    pub patients: Vec<String>,
    #[schema(value_type = String)]
    pub total_gross: Decimal,
    /// A released invoice's mail as the queue holds it: when it goes out, or how it failed.
    /// Without it, a mail scheduled on purpose looked just like one that never arrived, and
    /// that like one never queued at all. `None` where no mail is queued, and on the lists
    /// before release.
    pub email_queue: Option<mail_queue::QueuedEmail>,
}

/// A drug below its Mindestbestand (migration 0044).
#[derive(Debug, Serialize, ToSchema)]
pub struct LowStock {
    pub drug_id: i64,
    pub name: String,
    pub unit: Option<String>,
    /// What its lots hold together, in base units — the Apotheke's Bestand column, expired lots
    /// included until they are corrected.
    #[schema(value_type = String)]
    pub in_stock: Decimal,
    /// The Mindestbestand in original packagings, and the same in base units.
    pub min_stock_packs: i32,
    #[schema(value_type = String)]
    pub min_stock: Decimal,
}

/// A drug to order for Mitbringen: what the coming visits want of it, what is there, what is
/// missing — and from when.
#[derive(Debug, Serialize, ToSchema)]
pub struct ToOrder {
    pub drug_id: i64,
    pub name: String,
    pub unit: Option<String>,
    /// In base units, all lots together.
    #[schema(value_type = String)]
    pub in_stock: Decimal,
    /// What all the coming visits want of it together, in base units.
    #[schema(value_type = String)]
    pub needed: Decimal,
    #[schema(value_type = String)]
    pub missing: Decimal,
    /// The first visit the stock falls short for; absent when only undated stubs want it.
    pub first_needed_at: Option<DateTime<Utc>>,
    /// Every coming visit that wants it, in the order the stock is counted (2026-12-15): whose
    /// it is and how much — the order is for them, and there may be several.
    pub visits: Vec<ToOrderVisit>,
}

/// A coming visit wanting a drug to order: the appointment, whose it is, how much.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ToOrderVisit {
    pub appointment_id: i64,
    /// Absent for an undated stub, which is counted last.
    pub starts_at: Option<DateTime<Utc>>,
    pub customer_name: Option<String>,
    pub patient_names: Vec<String>,
    /// In the drug's base units.
    #[schema(value_type = String)]
    pub quantity: Decimal,
    /// The stock does not cover it, the visits before it counted first.
    pub short: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ExpiringLot {
    pub lot_id: i64,
    pub drug_id: i64,
    pub drug_name: String,
    pub batch_number: Option<String>,
    pub expiration_date: NaiveDate,
    /// Remaining base units, from the `lot_remaining` view.
    #[schema(value_type = String)]
    pub remaining: Decimal,
    pub unit: Option<String>,
}

#[utoipa::path(
    get,
    operation_id = "getDashboard",
    path = "/api/dashboard",
    tag = "dashboard",
    responses((status = 200, body = Dashboard))
)]
pub async fn get_dashboard(State(state): State<AppState>) -> AppResult<Json<Dashboard>> {
    let pending_invoice_count =
        sqlx::query_scalar!("SELECT count(*) FROM invoice WHERE status = 'sent'")
            .fetch_one(&state.pool)
            .await?
            .unwrap_or(0);

    // Undated lots cannot expire, and an empty lot is nothing left to lose.
    let rows = sqlx::query!(
        r#"SELECT lot.lot_id AS "lot_id!", lot.drug_id AS "drug_id!",
                  drug.name AS "drug_name?", lot.batch_number,
                  lot.expiration_date AS "expiration_date!", lot.remaining AS "remaining!",
                  packaging.unit
           FROM lot_remaining lot
           JOIN drug_packaging packaging ON packaging.id = lot.packaging_id
           JOIN drug ON drug.id = lot.drug_id
           WHERE lot.expiration_date IS NOT NULL
             AND lot.remaining > 0
             AND NOT drug.archived
           ORDER BY lot.expiration_date, lot.lot_id
           LIMIT $1"#,
        EXPIRING_LOTS,
    )
    .fetch_all(&state.pool)
    .await?;

    let expiring_lots = rows
        .into_iter()
        .map(|row| ExpiringLot {
            lot_id: row.lot_id,
            drug_id: row.drug_id,
            drug_name: row.drug_name.unwrap_or_default(),
            batch_number: row.batch_number,
            expiration_date: row.expiration_date,
            remaining: row.remaining,
            unit: row.unit,
        })
        .collect();

    Ok(Json(Dashboard {
        pending_invoice_count,
        unbilled: unbilled_treatments(&state.pool).await?,
        unreleased: invoices_at_risk(&state.pool, InvoiceStatus::Created).await?,
        unsent: unsent_invoices(&state.pool).await?,
        stale_pdfs: stale_pdfs(&state.pool).await?,
        expiring_lots,
        low_stock: low_stock(&state.pool).await?,
        reminders_to_order: reminders_to_order(&state.pool).await?,
        failed_mails: failed_mails(&state.pool).await?,
    }))
}

/// What to order for Mitbringen: every drug for which a coming visit finds the shelf short,
/// counted with the visits before it (`open_reminder_need`) — the first one short for first.
async fn reminders_to_order(pool: &PgPool) -> AppResult<Vec<ToOrder>> {
    let rows = sqlx::query!(
        r#"WITH need AS MATERIALIZED (SELECT * FROM open_reminder_need($1)),
           visits AS (
               SELECT need.drug_id, appointment.id AS appointment_id, appointment.starts_at,
                      NULLIF(concat_ws(' ', customer.first_name, customer.last_name), '')
                          AS customer_name,
                      ARRAY(SELECT patient.name FROM treatment
                            JOIN patient_treatment
                                 ON patient_treatment.treatment_id = treatment.id
                            JOIN patient ON patient.id = patient_treatment.patient_id
                            WHERE treatment.appointment_id = appointment.id
                              AND patient.name IS NOT NULL
                            ORDER BY patient.name) AS patient_names,
                      SUM(reminder.quantity) AS quantity,
                      bool_or(need.short) AS short
               FROM need
               JOIN appointment_reminder reminder ON reminder.id = need.reminder_id
               JOIN appointment ON appointment.id = reminder.appointment_id
               LEFT JOIN customer ON customer.id = appointment.customer_id
               GROUP BY need.drug_id, appointment.id, customer.id
           )
           SELECT drug.id, COALESCE(drug.name, '') AS "name!", MAX(original.unit) AS unit,
                  MAX(need.in_stock) AS "in_stock!", MAX(need.needed) AS "needed!",
                  MIN(appointment.starts_at) FILTER (WHERE need.short) AS first_needed_at,
                  COALESCE((SELECT jsonb_agg(jsonb_build_object(
                                       'appointment_id', visits.appointment_id,
                                       'starts_at', visits.starts_at,
                                       'customer_name', visits.customer_name,
                                       'patient_names', to_jsonb(visits.patient_names),
                                       'quantity', visits.quantity::text,
                                       'short', visits.short)
                                     ORDER BY visits.starts_at NULLS LAST, visits.appointment_id)
                            FROM visits WHERE visits.drug_id = drug.id), '[]'::jsonb)
                      AS "visits!: sqlx::types::Json<Vec<ToOrderVisit>>"
           FROM need
           JOIN drug ON drug.id = need.drug_id
           LEFT JOIN drug_packaging original
                  ON original.drug_id = drug.id AND original.kind = 'original'
           JOIN appointment_reminder reminder ON reminder.id = need.reminder_id
           JOIN appointment ON appointment.id = reminder.appointment_id
           GROUP BY drug.id, drug.name
           HAVING bool_or(need.short)
           ORDER BY MIN(appointment.starts_at) FILTER (WHERE need.short) NULLS LAST,
                    drug.name"#,
        appointments::start_of_today(),
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| ToOrder {
            drug_id: row.id,
            name: row.name,
            unit: row.unit,
            in_stock: row.in_stock,
            needed: row.needed,
            missing: row.needed - row.in_stock,
            first_needed_at: row.first_needed_at,
            visits: row.visits.0,
        })
        .collect())
}

/// Drugs below their Mindestbestand, the furthest below first (by share of the minimum).
async fn low_stock(pool: &PgPool) -> AppResult<Vec<LowStock>> {
    let rows = sqlx::query!(
        r#"WITH stock AS (
               SELECT drug_id, SUM(remaining) AS remaining FROM lot_remaining GROUP BY drug_id
           )
           SELECT drug.id, COALESCE(drug.name, '') AS "name!", original.unit,
                  drug.min_stock_packs AS "min_stock_packs!",
                  (drug.min_stock_packs * original.quantity) AS "min_stock!",
                  COALESCE(stock.remaining, 0) AS "in_stock!"
           FROM drug
           JOIN drug_packaging original
                ON original.drug_id = drug.id AND original.kind = 'original'
           LEFT JOIN stock ON stock.drug_id = drug.id
           WHERE drug.min_stock_packs IS NOT NULL AND NOT drug.archived
             AND original.quantity IS NOT NULL
             AND COALESCE(stock.remaining, 0) < drug.min_stock_packs * original.quantity
           ORDER BY COALESCE(stock.remaining, 0) / (drug.min_stock_packs * original.quantity),
                    drug.name"#,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| LowStock {
            drug_id: row.id,
            name: row.name,
            unit: row.unit,
            in_stock: row.in_stock,
            min_stock_packs: row.min_stock_packs,
            min_stock: row.min_stock,
        })
        .collect())
}

/// The failed invoice mails, each with its invoice's number, customer and animals.
async fn failed_mails(pool: &PgPool) -> AppResult<Vec<FailedMail>> {
    let failed = mail_queue::failed(&mut *pool.acquire().await?).await?;
    let mut entries = Vec::with_capacity(failed.len());
    for mail in failed {
        let invoice = invoices::load(pool, mail.invoice_id).await?;
        entries.push(FailedMail {
            treatment_id: invoice.treatment_id,
            invoice_number: invoice.invoice_number,
            customer_name: invoice.customer_name,
            patients: invoice.patients,
            mail,
        });
    }
    Ok(entries)
}

/// Treatments that carry positions and no live invoice — worked and billed to nobody.
///
/// Only visits before today count. A treatment being written up right now has positions and no
/// invoice yet by definition, and a dashboard that shouts about the work in hand teaches the
/// vet to ignore it.
async fn unbilled_treatments(pool: &PgPool) -> AppResult<AtRisk> {
    let count = sqlx::query_scalar!(
        "SELECT count(*)
         FROM treatment
         JOIN appointment ON appointment.id = treatment.appointment_id
         WHERE appointment.starts_at < date_trunc('day', now())
           AND EXISTS (
                 SELECT 1 FROM treatment_item WHERE treatment_item.treatment_id = treatment.id)
           AND NOT EXISTS (
                 SELECT 1 FROM invoice
                 WHERE invoice.treatment_id = treatment.id AND invoice.status <> 'cancelled')",
    )
    .fetch_one(pool)
    .await?
    .unwrap_or(0);

    let rows = sqlx::query!(
        r#"SELECT treatment.id, appointment.starts_at::date AS "visit_date?"
           FROM treatment
           JOIN appointment ON appointment.id = treatment.appointment_id
           WHERE appointment.starts_at < date_trunc('day', now())
             AND EXISTS (
                   SELECT 1 FROM treatment_item WHERE treatment_item.treatment_id = treatment.id)
             AND NOT EXISTS (
                   SELECT 1 FROM invoice
                   WHERE invoice.treatment_id = treatment.id AND invoice.status <> 'cancelled')
           ORDER BY appointment.starts_at, treatment.id
           LIMIT $1"#,
        AT_RISK_ROWS,
    )
    .fetch_all(pool)
    .await?;

    let mut connection = pool.acquire().await?;
    let mut entries = Vec::with_capacity(rows.len());
    for row in rows {
        let parties = treatments::parties(pool, row.id).await?;
        entries.push(AtRiskEntry {
            treatment_id: row.id,
            invoice_number: None,
            date: row.visit_date,
            customer_name: parties.customer_name,
            patients: parties.patients,
            total_gross: treatment_items::treatment_total_gross(&mut connection, row.id).await?,
            email_queue: None,
        });
    }

    Ok(AtRisk { count, entries })
}

/// Written or released invoices whose PDF is out of date. Once one has reached the customer, the
/// PDF is what they have — the treatment page still says so, but there is nothing to update.
async fn stale_pdfs(pool: &PgPool) -> AppResult<AtRisk> {
    let ids = sqlx::query_scalar!(
        r#"SELECT id FROM invoice
           WHERE status IN ('created', 'accepted') AND invoice_pdf_out_of_date(id)
           ORDER BY invoice_date, id"#,
    )
    .fetch_all(pool)
    .await?;
    let mut entries = Vec::with_capacity(ids.len());
    for id in ids {
        entries.push(at_risk_entry(invoices::load(pool, id).await?));
    }
    Ok(AtRisk {
        count: i64::try_from(entries.len()).unwrap_or(i64::MAX),
        entries,
    })
}

/// Invoices stuck in one stage, oldest first — the longer one sits there the worse it is.
async fn invoices_at_risk(pool: &PgPool, status: InvoiceStatus) -> AppResult<AtRisk> {
    let count = sqlx::query_scalar!(
        r#"SELECT count(*) FROM invoice WHERE status = $1"#,
        status as InvoiceStatus,
    )
    .fetch_one(pool)
    .await?
    .unwrap_or(0);

    let ids = sqlx::query_scalar!(
        r#"SELECT id FROM invoice WHERE status = $1
           ORDER BY invoice_date, id
           LIMIT $2"#,
        status as InvoiceStatus,
        AT_RISK_ROWS,
    )
    .fetch_all(pool)
    .await?;

    let mut entries = Vec::with_capacity(ids.len());
    for id in ids {
        entries.push(at_risk_entry(invoices::load(pool, id).await?));
    }

    Ok(AtRisk { count, entries })
}

/// Released invoices not yet sent. The ones whose mail failed come first, so a real failure is
/// never below the cut behind invoices that are only waiting for their time; then oldest first.
async fn unsent_invoices(pool: &PgPool) -> AppResult<AtRisk> {
    let count = sqlx::query_scalar!(r#"SELECT count(*) FROM invoice WHERE status = 'accepted'"#,)
        .fetch_one(pool)
        .await?
        .unwrap_or(0);

    let ids = sqlx::query_scalar!(
        r#"SELECT id FROM invoice
           WHERE status = 'accepted'
           ORDER BY EXISTS (SELECT 1 FROM mail_queue
                            WHERE mail_queue.invoice_id = invoice.id
                              AND mail_queue.last_error IS NOT NULL) DESC,
                    invoice_date, id
           LIMIT $1"#,
        AT_RISK_ROWS,
    )
    .fetch_all(pool)
    .await?;

    let mut entries = Vec::with_capacity(ids.len());
    for id in ids {
        entries.push(at_risk_entry(invoices::load(pool, id).await?));
    }

    Ok(AtRisk { count, entries })
}

fn at_risk_entry(invoice: invoices::Invoice) -> AtRiskEntry {
    AtRiskEntry {
        treatment_id: invoice.treatment_id,
        invoice_number: Some(invoice.invoice_number),
        date: Some(invoice.invoice_date),
        customer_name: invoice.customer_name,
        patients: invoice.patients,
        total_gross: invoice.total_gross,
        // The page tells waiting, scheduled and failed apart from it, as the appointment does;
        // a failed one is also on the failed-mail card, where it is retried or removed.
        email_queue: invoice.email_queue,
    }
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/dashboard", get(get_dashboard))
}
