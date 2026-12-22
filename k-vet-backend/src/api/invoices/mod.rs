//! Invoices: creation from a treatment, PDF, acceptance with email, cancellation (T035),
//! and the bookkeeping hand-off — list, submit, bulk-submit, pending-PDF bundle (T068).
//!
//!   * [`lifecycle`] — every step an invoice takes, `created → accepted → sent → submitted`,
//!     or `cancelled`, and what each does to the stock
//!   * [`document`] — what the PDF says, and the rendering of it
//!   * [`files`] — the PDFs as downloads: one, its "Storniert" copy, the bookkeeper's ZIP
//!   * [`delivery`] — the mail: queueing it, and the queue's one way out
//!
//! Here is what all of them, and the dashboard, read: one invoice, and the list.

mod delivery;
mod document;
mod files;
mod lifecycle;

pub use delivery::*;
pub use files::*;
pub use lifecycle::*;

use std::collections::HashMap;

use crate::api::common::in_order;
use crate::api::mail_queue::QueuedEmail;
use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use utoipa::{IntoParams, ToSchema};

use crate::AppState;
use crate::api::{mail_queue, treatment_items, treatments};
use crate::domain::enums::InvoiceStatus;
use crate::error::{AppError, AppResult};

/// A practice writes a few hundred invoices a year, so one page is the whole list.
const LIST_LIMIT: i64 = 500;

#[derive(Debug, Serialize, ToSchema)]
pub struct Invoice {
    pub id: i64,
    pub treatment_id: i64,
    pub invoice_number: String,
    pub invoice_date: NaiveDate,
    pub status: InvoiceStatus,
    pub includes_finding: bool,
    /// "Bereits bezahlt": settled on the spot; no due date, no payment request on the PDF.
    pub paid: bool,
    pub note: Option<String>,
    pub pdf_attachment_id: Option<i64>,
    /// The addresses last asked for — what a retry uses. Not proof of delivery: see
    /// `sent_email_to`.
    pub email_recipients: Vec<String>,
    pub ts_accepted: Option<DateTime<Utc>>,
    pub ts_sent_email: Option<DateTime<Utc>>,
    /// Where the email of `ts_sent_email` actually went. Empty until a mail was accepted by the
    /// mail server; CC/BCC are unknown for invoices sent before this was recorded.
    pub sent_email_to: Vec<String>,
    pub sent_email_cc: Vec<String>,
    pub sent_email_bcc: Vec<String>,
    /// The email template that delivery was written with, by its configured name — recorded
    /// with it. Empty for invoices emailed before templates could be chosen.
    pub sent_email_template: Option<String>,
    /// The appointment's documents that went with that delivery, by file name (2026-12-20).
    pub sent_email_documents: Vec<String>,
    /// When the invoice was handed over on paper — the only trace a postal send leaves.
    pub ts_sent_post: Option<DateTime<Utc>>,
    /// The mail waiting in the queue for this invoice, or failing there; empty once it went out
    /// or when none was asked for.
    pub email_queue: Option<mail_queue::QueuedEmail>,
    pub ts_submitted: Option<DateTime<Utc>>,
    pub ts_cancelled: Option<DateTime<Utc>>,
    /// The cancelled invoice this one corrects (2026-12-20) — printed on its PDF, and whose
    /// "Storniert" copy can go with its mail.
    pub replaces: Option<ReplacedInvoice>,
    /// The invoice that corrects this one, once this one was cancelled and written anew.
    pub replaced_by_id: Option<i64>,
    /// When this cancelled invoice's "Storniert" copy reached the customer by e-mail — with
    /// the correction or on its own — and where.
    pub ts_cancellation_sent_email: Option<DateTime<Utc>>,
    pub cancellation_sent_to: Vec<String>,
    pub customer_id: Option<i64>,
    /// Display name of the customer, for lists.
    pub customer_name: String,
    pub patients: Vec<String>,
    pub total_gross: Decimal,
    pub created_at: DateTime<Utc>,
}

/// The cancelled invoice a correction replaces, as its form needs it.
#[derive(Debug, Serialize, ToSchema)]
pub struct ReplacedInvoice {
    pub id: i64,
    pub invoice_number: String,
    pub invoice_date: NaiveDate,
    /// It had gone out by e-mail: the customer has it, and should get its "Storniert" copy.
    pub ts_sent_email: Option<DateTime<Utc>>,
    /// Its "Storniert" copy went out already.
    pub ts_cancellation_sent_email: Option<DateTime<Utc>>,
}

#[utoipa::path(
    get,
    operation_id = "getInvoice",
    path = "/api/invoices/{id}",
    tag = "invoices",
    params(("id" = i64, Path,)),
    responses((status = 200, body = Invoice), (status = 404))
)]
pub async fn detail(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> AppResult<Json<Invoice>> {
    load(&state.pool, id).await.map(Json)
}

/// What the invoice asks for: the sum on its PDF. One without — not rendered yet, or from before
/// the sum was kept and changed since — is worked out from the treatment's lines.
pub(super) async fn invoice_total(pool: &PgPool, invoice_id: i64) -> AppResult<Decimal> {
    let invoice = sqlx::query!(
        "SELECT treatment_id, total_gross FROM invoice WHERE id = $1",
        invoice_id
    )
    .fetch_optional(pool)
    .await?
    .ok_or(AppError::NotFound)?;
    if let Some(total) = invoice.total_gross {
        return Ok(total);
    }
    let mut connection = pool.acquire().await?;
    treatment_items::treatment_total_gross(&mut connection, invoice.treatment_id).await
}

/// Fills in the total of invoices made before it was kept (migration 0056), where the PDF still
/// shows the treatment as it is and the lines therefore give its sum. Run at the start; how many
/// it filled.
pub async fn fill_totals(pool: &PgPool) -> AppResult<u64> {
    let invoices = sqlx::query!(
        "SELECT id, treatment_id FROM invoice
          WHERE total_gross IS NULL AND invoice_pdf_out_of_date(id) = false
          ORDER BY id",
    )
    .fetch_all(pool)
    .await?;
    let mut filled = 0;
    for invoice in invoices {
        let mut transaction = pool.begin().await?;
        let total =
            treatment_items::treatment_total_gross(&mut transaction, invoice.treatment_id).await?;
        filled += sqlx::query!(
            "UPDATE invoice SET total_gross = $2
              WHERE id = $1 AND total_gross IS NULL AND invoice_pdf_out_of_date(id) = false",
            invoice.id,
            total,
        )
        .execute(&mut *transaction)
        .await?
        .rows_affected();
        transaction.commit().await?;
    }
    Ok(filled)
}

/// Loads one invoice with the display data lists and detail views need.
pub async fn load(pool: &PgPool, id: i64) -> AppResult<Invoice> {
    load_many(pool, &[id])
        .await?
        .pop()
        .ok_or(AppError::NotFound)
}

/// Those of `ids` that exist, in that order.
async fn load_many(pool: &PgPool, ids: &[i64]) -> AppResult<Vec<Invoice>> {
    let rows = sqlx::query!(
        r#"SELECT invoice.id AS "id!", invoice.treatment_id AS "treatment_id!", invoice.invoice_number AS "invoice_number!", invoice.invoice_date AS "invoice_date!",
                  invoice.status AS "status!: InvoiceStatus", invoice.includes_finding AS "includes_finding!",
                  invoice.paid AS "paid!",
                  invoice.note, invoice.pdf_attachment_id, invoice.email_recipients,
                  invoice.ts_accepted, invoice.ts_sent_email, invoice.ts_sent_post,
                  invoice.sent_email_to, invoice.sent_email_cc, invoice.sent_email_bcc,
                  invoice.sent_email_template, invoice.sent_email_documents AS "sent_email_documents!",
                  invoice.ts_submitted,
                  invoice.ts_cancelled, invoice.created_at AS "created_at!", invoice.total_gross,
                  invoice.ts_cancellation_sent_email, invoice.cancellation_sent_to AS "cancellation_sent_to!",
                  replaced.id AS "replaced_id?",
                  replaced.invoice_number AS "replaced_number?",
                  replaced.invoice_date AS "replaced_date?",
                  replaced.ts_sent_email AS "replaced_ts_sent_email?",
                  replaced.ts_cancellation_sent_email AS "replaced_ts_cancellation_sent_email?",
                  (SELECT other.id FROM invoice other
                    WHERE other.replaces_invoice_id = invoice.id) AS "replaced_by_id?"
           FROM invoice
           LEFT JOIN invoice replaced ON replaced.id = invoice.replaces_invoice_id
           WHERE invoice.id = ANY($1)"#,
        ids,
    )
    .fetch_all(pool)
    .await?;

    let treatment_ids: Vec<i64> = rows.iter().map(|row| row.treatment_id).collect();
    let parties = treatments::parties_of(pool, &treatment_ids).await?;
    let mut mails: HashMap<i64, QueuedEmail> =
        mail_queue::for_invoices(&mut *pool.acquire().await?, ids)
            .await?
            .into_iter()
            .map(|mail| (mail.invoice_id, mail))
            .collect();

    let mut invoices = Vec::with_capacity(rows.len());
    for row in rows {
        let total_gross = match row.total_gross {
            Some(total) => total,
            None => invoice_total(pool, row.id).await?,
        };
        // Several invoices may be of one treatment: a cancelled one and its correction.
        let parties = parties.get(&row.treatment_id).cloned().unwrap_or_default();
        invoices.push(Invoice {
            id: row.id,
            treatment_id: row.treatment_id,
            invoice_number: row.invoice_number,
            invoice_date: row.invoice_date,
            status: row.status,
            includes_finding: row.includes_finding,
            paid: row.paid,
            note: row.note,
            pdf_attachment_id: row.pdf_attachment_id,
            email_recipients: row.email_recipients.unwrap_or_default(),
            ts_accepted: row.ts_accepted,
            ts_sent_email: row.ts_sent_email,
            sent_email_to: row.sent_email_to.unwrap_or_default(),
            sent_email_cc: row.sent_email_cc.unwrap_or_default(),
            sent_email_bcc: row.sent_email_bcc.unwrap_or_default(),
            sent_email_template: row.sent_email_template,
            sent_email_documents: row.sent_email_documents,
            ts_sent_post: row.ts_sent_post,
            email_queue: mails.remove(&row.id),
            ts_submitted: row.ts_submitted,
            ts_cancelled: row.ts_cancelled,
            replaces: match (row.replaced_id, row.replaced_number, row.replaced_date) {
                (Some(id), Some(invoice_number), Some(invoice_date)) => Some(ReplacedInvoice {
                    id,
                    invoice_number,
                    invoice_date,
                    ts_sent_email: row.replaced_ts_sent_email,
                    ts_cancellation_sent_email: row.replaced_ts_cancellation_sent_email,
                }),
                _ => None,
            },
            replaced_by_id: row.replaced_by_id,
            ts_cancellation_sent_email: row.ts_cancellation_sent_email,
            cancellation_sent_to: row.cancellation_sent_to,
            customer_id: parties.customer_id,
            customer_name: parties.customer_name,
            patients: parties.patients,
            total_gross,
            created_at: row.created_at,
        });
    }
    Ok(in_order(ids, invoices, |invoice| invoice.id))
}

/// Filters of the invoice list. Cancelled invoices stay out unless asked for (FR-034).
#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct InvoiceQuery {
    /// Matches the invoice number or the customer's name.
    pub q: Option<String>,
    /// Only invoices waiting for the bookkeeper (sent, not yet submitted).
    pub pending: Option<bool>,
    /// Include cancelled invoices.
    pub cancelled: Option<bool>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[utoipa::path(
    get,
    operation_id = "listInvoices",
    path = "/api/invoices",
    tag = "invoices",
    params(InvoiceQuery),
    responses((status = 200, body = Vec<Invoice>))
)]
pub async fn list(
    State(state): State<AppState>,
    Query(query): Query<InvoiceQuery>,
) -> AppResult<Json<Vec<Invoice>>> {
    let search = query
        .q
        .as_ref()
        .map(|term| term.trim().to_owned())
        .filter(|term| !term.is_empty());
    let pattern = search.as_ref().map(|term| format!("%{term}%"));

    // Waiting-for-the-bookkeeper first; within a group the newest invoice date wins.
    let ids = sqlx::query_scalar!(
        r#"SELECT invoice.id
           FROM invoice
           WHERE (invoice.status <> 'cancelled' OR $1)
             AND (NOT $2 OR invoice.status = 'sent')
             AND ($3::text IS NULL
                  OR invoice.invoice_number ILIKE $3
                  OR EXISTS (
                       SELECT 1 FROM patient_treatment
                       JOIN patient ON patient.id = patient_treatment.patient_id
                       JOIN customer ON customer.id = patient.customer_id
                       WHERE patient_treatment.treatment_id = invoice.treatment_id
                         AND concat_ws(' ', customer.first_name, customer.last_name) ILIKE $3))
           ORDER BY (invoice.status = 'sent') DESC, invoice.invoice_date DESC, invoice.id DESC
           LIMIT $4 OFFSET $5"#,
        query.cancelled.unwrap_or(false),
        query.pending.unwrap_or(false),
        pattern.as_deref(),
        query.limit.unwrap_or(LIST_LIMIT).clamp(1, LIST_LIMIT),
        query.offset.unwrap_or(0).max(0),
    )
    .fetch_all(&state.pool)
    .await?;

    load_many(&state.pool, &ids).await.map(Json)
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/treatments/{id}/invoice", post(create_or_update))
        .route("/invoices", get(list))
        .route("/invoices/bulk-submit", post(bulk_submit))
        .route("/invoices/pending-pdfs", get(pending_pdfs))
        .route("/invoices/{id}", get(detail))
        .route("/invoices/{id}/pdf", get(pdf))
        .route("/invoices/{id}/accept", post(accept))
        .route("/invoices/{id}/send", post(send))
        .route("/invoices/{id}/send-cancellation", post(send_cancellation))
        .route("/invoices/{id}/mark-posted", post(mark_posted))
        .route("/invoices/{id}/cancel", post(cancel))
        .route("/invoices/{id}/submit", post(submit))
}
