//! Invoices: creation from a treatment, PDF, acceptance with email, cancellation (T035),
//! and the bookkeeping hand-off — list, submit, bulk-submit, pending-PDF bundle (T068).
//!
//! Lifecycle rules that must hold (FR-030…FR-035):
//!   * an invoice is only ever created or updated **from a treatment**
//!   * updating a `created` invoice keeps its number; updating a released one cancels it
//!     first — its number is burned and never reissued
//!   * accepting freezes the treatment's dispense movements; cancelling writes linked
//!     compensating corrections
//!   * `created → accepted → sent → submitted`: the customer gets the invoice before the
//!     bookkeeper does, whether by email or on paper
//!   * every lifecycle step is stamped with a timestamp as the audit trail

use std::io::{Cursor, Write};

use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Local, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sqlx::types::Json as Jsonb;
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use utoipa::{IntoParams, ToSchema};
use zip::CompressionMethod;
use zip::write::{SimpleFileOptions, ZipWriter};

use crate::AppState;
use crate::api::{mail_queue, treatment_items, treatments};
use crate::domain::enums::{InvoiceStatus, MailKind, PackagingKind, Salutation};
use crate::domain::files::BytesSource;
use crate::domain::invoice_number::{NumberPattern, allocate_number, validate_pattern};
use crate::domain::rich_text::RichText;
use crate::domain::{giro, money, stock};
use crate::error::{AppError, AppResult};
use crate::mail::{
    InvoiceMail, MailAttachment, MailFailure, OutgoingInvoice, TemplateProblem, greeting,
};
use crate::pdf::{
    self, CustomerAddress, InvoiceBlock, InvoiceDocument, InvoiceLine, PatientGroup, PracticeBlock,
    date_de, money_de, number_de, percent_de, unit_price_de,
};

/// Retries when a rendered number collides with a historical one (pattern flip-flop).
const NUMBER_ALLOCATION_ATTEMPTS: usize = 5;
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

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct CreateInvoice {
    /// Prints the treatment's finding on the invoice.
    #[serde(default)]
    pub includes_finding: bool,
    pub note: Option<String>,
    /// "Bereits bezahlt": paid on the spot, in cash. The invoice has no due date, and its PDF
    /// says it was settled instead of asking for a transfer.
    #[serde(default)]
    pub paid: bool,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct AcceptInvoice {
    /// Customer email addresses the PDF is sent to.
    #[serde(default)]
    pub recipient_emails: Vec<String>,
    /// When the mail may go out: the queue takes it with its first run at or after this. "Send
    /// now" is now; a time already past means the next run, so a browser clock that lags the
    /// server's never fails a send. Ignored when no address is given.
    pub send_at: DateTime<Utc>,
    /// The email template, by its configured name (`GET /api/email-templates`). It must be
    /// configured and its file in place when an address is given; ignored otherwise.
    pub template: String,
    /// "Per Post" (2026-12-18): released and recorded as handed over on paper in one step, as
    /// `mark-posted` does. The addresses, `send_at` and `template` are then ignored and nothing
    /// is queued.
    #[serde(default)]
    pub by_post: bool,
    /// Documents of the appointment that go with the invoice PDF — lab results, say
    /// (2026-12-20): attachment ids of the animals' files of this visit. Ignored without an
    /// address.
    #[serde(default)]
    pub attachment_ids: Vec<i64>,
    /// The "Storniert" copy of the invoice this one replaces goes with the mail (2026-12-20).
    /// Ignored for an invoice that replaces none.
    #[serde(default)]
    pub with_replaced: bool,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SendInvoice {
    /// Where this send goes. Replaces the stored recipients, so a mistyped address can be
    /// corrected and an invoice accepted without one can still be emailed.
    #[serde(default)]
    pub recipient_emails: Vec<String>,
    /// When the mail may go out — as for releasing.
    pub send_at: DateTime<Utc>,
    /// The email template, by its configured name — as for releasing.
    pub template: String,
    /// Documents of the appointment that go with the invoice PDF — as for releasing.
    #[serde(default)]
    pub attachment_ids: Vec<i64>,
    /// The "Storniert" copy of the invoice this one replaces — as for releasing.
    #[serde(default)]
    pub with_replaced: bool,
}

/// Where a cancelled invoice's Storno goes, and when.
#[derive(Debug, Deserialize, ToSchema)]
pub struct SendCancellation {
    #[serde(default)]
    pub recipient_emails: Vec<String>,
    /// As for releasing: a time already past means the next run of the queue.
    pub send_at: DateTime<Utc>,
}

/// Which PDF of an invoice.
#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct PdfQuery {
    /// A cancelled invoice is served stamped "Storniert", as the customer gets it; this asks
    /// for the PDF as it first went out.
    #[serde(default)]
    pub original: bool,
}

#[utoipa::path(
    post,
    operation_id = "createInvoice",
    path = "/api/treatments/{id}/invoice",
    tag = "invoices",
    params(("id" = i64, Path,)),
    request_body = CreateInvoice,
    responses(
        (status = 200, description = "Invoice in status `created`", body = Invoice),
        (status = 422, description = "The treatment cannot be billed yet")
    )
)]
pub async fn create_or_update(
    State(state): State<AppState>,
    Path(treatment_id): Path<i64>,
    Json(body): Json<CreateInvoice>,
) -> AppResult<Json<Invoice>> {
    let pattern = validate_pattern(&state.config.invoice.number_pattern)
        .map_err(|error| AppError::internal("invoice number pattern", error))?;

    let mut transaction = state.pool.begin().await?;
    // Before every branch: an update prints the lines as they are now, and there may be none left.
    ensure_billable(&mut transaction, treatment_id).await?;
    ensure_travel_has_km(&mut transaction, treatment_id).await?;

    let existing = sqlx::query!(
        r#"SELECT id, invoice_number, invoice_date, status AS "status: InvoiceStatus"
           FROM invoice WHERE treatment_id = $1 AND status <> 'cancelled' FOR UPDATE"#,
        treatment_id,
    )
    .fetch_optional(&mut *transaction)
    .await?;

    let mut cancelled = None;
    let invoice_id = match existing {
        // A `created` invoice keeps its number and date (FR-032).
        Some(current) if current.status == InvoiceStatus::Created => {
            // Without its PDF until the new one is there: the old one says something else now.
            sqlx::query!(
                "UPDATE invoice SET includes_finding = $2, note = $3, paid = $4, due_date = $5,
                                    pdf_attachment_id = NULL, pdf_snapshot = NULL,
                                    total_gross = NULL
                 WHERE id = $1",
                current.id,
                body.includes_finding,
                body.note,
                body.paid,
                due_date(
                    current.invoice_date,
                    state.config.invoice.payment_terms_days,
                    body.paid
                ),
            )
            .execute(&mut *transaction)
            .await?;
            current.id
        }
        // A released invoice is cancelled first; its number is burned. The stock stays: the
        // lines still hold what was dispensed, changes since already booked against it
        // (`stock::rewrite_draft_dispenses`) — so an invoice can be corrected any number of
        // times without the shelf drifting.
        Some(current) => {
            cancel_in_transaction(&mut transaction, current.id, treatment_id, Stock::Keep).await?;
            cancelled = Some(current.id);
            insert_invoice(
                &mut transaction,
                &pattern,
                treatment_id,
                &body,
                state.config.invoice.payment_terms_days,
            )
            .await?
        }
        None => {
            insert_invoice(
                &mut transaction,
                &pattern,
                treatment_id,
                &body,
                state.config.invoice.payment_terms_days,
            )
            .await?
        }
    };
    // A new invoice after a released one was cancelled — by this update or by a Storno before
    // it — is its correction, and says so (2026-12-20). The latest such one, once.
    sqlx::query!(
        "UPDATE invoice SET replaces_invoice_id = (
             SELECT old.id FROM invoice old
              WHERE old.treatment_id = $2 AND old.id <> $1
                AND old.status = 'cancelled' AND old.ts_accepted IS NOT NULL
                AND NOT EXISTS (SELECT 1 FROM invoice other
                                 WHERE other.replaces_invoice_id = old.id)
              ORDER BY old.ts_cancelled DESC NULLS LAST, old.id DESC
              LIMIT 1)
          WHERE id = $1 AND replaces_invoice_id IS NULL",
        invoice_id,
        treatment_id,
    )
    .execute(&mut *transaction)
    .await?;

    let (document, total) = build_document(&mut transaction, &state, invoice_id).await?;
    // What the PDF will show, taken from the same reads as the document (migration 0034): the
    // treatment page compares it with the treatment as it is now.
    let snapshot = sqlx::query_scalar!(
        r#"SELECT print_snapshot(treatment_id, includes_finding) AS "snapshot!"
             FROM invoice WHERE id = $1"#,
        invoice_id,
    )
    .fetch_one(&mut *transaction)
    .await?;
    transaction.commit().await?;

    // Rendering and storing the PDF happens outside the transaction: it touches the
    // filesystem, and a failed render must not roll back a legitimate invoice number. The invoice
    // is then without a PDF, cannot be released, and updating it tries again.
    attach_pdf(&state, invoice_id, document, total, snapshot).await?;
    if let Some(cancelled) = cancelled {
        stamp_after_cancelling(&state, cancelled).await;
    }

    load(&state.pool, invoice_id).await.map(Json)
}

/// Refuses a treatment there is nothing to bill for, or nobody to bill.
async fn ensure_billable(
    transaction: &mut Transaction<'_, Postgres>,
    treatment_id: i64,
) -> AppResult<()> {
    // Billing needs at least one line and a patient (the invoice's customer).
    let lines: i64 = sqlx::query_scalar!(
        "SELECT count(*) FROM treatment_item WHERE treatment_id = $1",
        treatment_id
    )
    .fetch_one(&mut **transaction)
    .await?
    .unwrap_or(0);
    if lines == 0 {
        return Err(AppError::field("items", "invoice.noLines"));
    }
    let patients: i64 = sqlx::query_scalar!(
        "SELECT count(*) FROM patient_treatment WHERE treatment_id = $1",
        treatment_id
    )
    .fetch_one(&mut **transaction)
    .await?
    .unwrap_or(0);
    if patients == 0 {
        return Err(AppError::field("patients", "invoice.noPatient"));
    }
    Ok(())
}

/// A Wegegeld line is priced from its kilometres; without them it would bill the bare catalogue
/// price, so there is no invoice until they are entered. Zero counts as entered.
async fn ensure_travel_has_km(
    transaction: &mut Transaction<'_, Postgres>,
    treatment_id: i64,
) -> AppResult<()> {
    let missing = sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM treatment_item item
               JOIN service ON service.id = item.service_id
               WHERE item.treatment_id = $1 AND service.travel_expenses AND item.km IS NULL
           ) AS "missing!""#,
        treatment_id,
    )
    .fetch_one(&mut **transaction)
    .await?;
    if missing {
        return Err(AppError::field("items", "invoice.travelWithoutKm"));
    }
    Ok(())
}

/// When the invoice is due: the configured term after its date, or never for one already paid.
/// Pinned rather than derived on read: changing the configured term later must not move the
/// due date of an invoice that has already gone out.
fn due_date(invoice_date: NaiveDate, payment_terms_days: i64, paid: bool) -> Option<NaiveDate> {
    if paid {
        return None;
    }
    Some(
        invoice_date
            .checked_add_signed(chrono::Duration::days(payment_terms_days))
            .unwrap_or(invoice_date),
    )
}

/// Allocates a number and inserts the invoice, retrying on a number collision.
async fn insert_invoice(
    transaction: &mut Transaction<'_, Postgres>,
    pattern: &NumberPattern,
    treatment_id: i64,
    body: &CreateInvoice,
    payment_terms_days: i64,
) -> AppResult<i64> {
    // The invoice date is set now, and anew on every replacement invoice (FR-030).
    let invoice_date = Local::now().date_naive();
    let due_date = due_date(invoice_date, payment_terms_days, body.paid);

    for attempt in 1..=NUMBER_ALLOCATION_ATTEMPTS {
        let number = allocate_number(&mut **transaction, pattern, invoice_date).await?;
        let inserted = sqlx::query_scalar!(
            "INSERT INTO invoice (treatment_id, invoice_number, invoice_date, due_date,
                                  includes_finding, note, paid)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (invoice_number) DO NOTHING
             RETURNING id",
            treatment_id,
            number,
            invoice_date,
            due_date,
            body.includes_finding,
            body.note,
            body.paid,
        )
        .fetch_optional(&mut **transaction)
        .await?;

        match inserted {
            Some(id) => return Ok(id),
            None => tracing::warn!(
                number,
                attempt,
                "invoice number already used — allocating the next one"
            ),
        }
    }
    Err(AppError::Internal(
        "could not allocate a free invoice number".to_owned(),
    ))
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

#[utoipa::path(
    get,
    operation_id = "invoicePdf",
    path = "/api/invoices/{id}/pdf",
    tag = "invoices",
    params(("id" = i64, Path,), PdfQuery),
    responses((status = 200, description = "The invoice PDF — for a cancelled invoice its \"Storniert\" copy, unless the original is asked for"), (status = 404))
)]
pub async fn pdf(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Query(query): Query<PdfQuery>,
) -> AppResult<Response> {
    let row = sqlx::query!(
        r#"SELECT invoice.invoice_number, invoice.status AS "status: InvoiceStatus",
                  attachment.sha256 AS "sha256?"
           FROM invoice
           LEFT JOIN attachment ON attachment.id = invoice.pdf_attachment_id
           WHERE invoice.id = $1"#,
        id,
    )
    .fetch_optional(&state.pool)
    .await?
    .ok_or(AppError::NotFound)?;

    // A cancelled invoice is shown as the customer gets it: stamped (2026-12-20). The one copy
    // is made on first use and kept.
    let (bytes, name) = if row.status == InvoiceStatus::Cancelled && !query.original {
        let mut transaction = state.pool.begin().await?;
        let bytes = cancelled_pdf(&state, &mut transaction, id)
            .await?
            .ok_or(AppError::NotFound)?;
        transaction.commit().await?;
        (
            bytes,
            format!("Rechnung-{}-storniert.pdf", row.invoice_number),
        )
    } else {
        let sha256 = row.sha256.ok_or(AppError::NotFound)?;
        (
            tokio::fs::read(state.files.content_path(&sha256)).await?,
            format!("Rechnung-{}.pdf", row.invoice_number),
        )
    };

    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/pdf".to_owned()),
            (
                header::CONTENT_DISPOSITION,
                format!("inline; filename=\"{name}\""),
            ),
        ],
        bytes,
    )
        .into_response())
}

/// The "Storniert" copy of a cancelled invoice's PDF (2026-12-20): stored once, so what is
/// downloaded, what is mailed and what can be looked at later are one and the same file. Made
/// on first use from the PDF that went out — by cancelling, or, for an invoice cancelled before
/// this existed, by the first download or mail — and kept. `None` when the invoice is not
/// cancelled or has no PDF.
///
/// Works in the caller's transaction and locks the invoice row: the mail queue's run holds that
/// lock already when it mails a Storno, and two first uses at once make one copy, not two.
pub async fn cancelled_pdf(
    state: &AppState,
    transaction: &mut Transaction<'_, Postgres>,
    invoice_id: i64,
) -> AppResult<Option<Vec<u8>>> {
    let row = sqlx::query!(
        r#"SELECT invoice.invoice_number, invoice.status AS "status: InvoiceStatus",
                  invoice.pdf_attachment_id, invoice.cancelled_pdf_attachment_id
           FROM invoice WHERE invoice.id = $1 FOR UPDATE"#,
        invoice_id,
    )
    .fetch_optional(&mut **transaction)
    .await?
    .ok_or(AppError::NotFound)?;
    if row.status != InvoiceStatus::Cancelled {
        return Ok(None);
    }

    if let Some(stamped) = row.cancelled_pdf_attachment_id {
        let sha256 = sqlx::query_scalar!("SELECT sha256 FROM attachment WHERE id = $1", stamped)
            .fetch_one(&mut **transaction)
            .await?;
        match tokio::fs::read(state.files.content_path(&sha256)).await {
            Ok(bytes) => return Ok(Some(bytes)),
            // Gone from the disk: made again from the original, which is the same document.
            Err(error) => tracing::warn!(
                invoice_id,
                %error,
                "the stored \"Storniert\" copy cannot be read — stamping the original again"
            ),
        }
    }

    let Some(original) = row.pdf_attachment_id else {
        return Ok(None);
    };
    let sha256 = sqlx::query_scalar!("SELECT sha256 FROM attachment WHERE id = $1", original)
        .fetch_one(&mut **transaction)
        .await?;
    let original = tokio::fs::read(state.files.content_path(&sha256))
        .await
        .map_err(|error| AppError::internal("reading the invoice PDF", error))?;
    // Typesetting is CPU-bound — keep it off the async worker threads.
    let stamped = tokio::task::spawn_blocking(move || pdf::stamp_cancelled(&original))
        .await
        .map_err(|error| AppError::internal("joining the stamping task", error))??;

    let stored = state
        .files
        .store(BytesSource::new(stamped.clone()), u64::MAX)
        .await?;
    let attachment_id = sqlx::query_scalar!(
        r#"INSERT INTO attachment (sha256, mime_type, size_bytes, orig_name, kind)
           VALUES ($1, 'application/pdf', $2, $3, 'referenced')
           RETURNING id"#,
        stored.sha256,
        stored.size_bytes,
        format!("Rechnung-{}-storniert.pdf", row.invoice_number),
    )
    .fetch_one(&mut **transaction)
    .await?;
    sqlx::query!(
        "UPDATE invoice SET cancelled_pdf_attachment_id = $2 WHERE id = $1",
        invoice_id,
        attachment_id,
    )
    .execute(&mut **transaction)
    .await?;
    Ok(Some(stamped))
}

/// Makes the "Storniert" copy right after a cancellation, outside its transaction: a stamp that
/// fails must not undo the cancellation, and the next download or mail tries again.
async fn stamp_after_cancelling(state: &AppState, invoice_id: i64) {
    let stamped = async {
        let mut transaction = state.pool.begin().await?;
        cancelled_pdf(state, &mut transaction, invoice_id).await?;
        transaction.commit().await?;
        AppResult::Ok(())
    }
    .await;
    if let Err(error) = stamped {
        tracing::warn!(invoice_id, %error, "the \"Storniert\" copy could not be made yet");
    }
}

#[utoipa::path(
    post,
    operation_id = "acceptInvoice",
    path = "/api/invoices/{id}/accept",
    tag = "invoices",
    params(("id" = i64, Path,)),
    request_body = AcceptInvoice,
    responses(
        (status = 200, description = "Accepted; a mail to the recipients is queued", body = Invoice),
        (status = 409, description = "Only a created invoice can be accepted"),
        (status = 422, description = "The PDF is missing or no longer shows the treatment, a Wegegeld line has no kilometres, or the lots no longer hold what a Storno gave back")
    )
)]
pub async fn accept(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<AcceptInvoice>,
) -> AppResult<Json<Invoice>> {
    let mut transaction = state.pool.begin().await?;
    let current = sqlx::query!(
        r#"SELECT invoice.status AS "status: InvoiceStatus", appointment.starts_at,
                  invoice.treatment_id, invoice.replaces_invoice_id
           FROM invoice
           JOIN treatment ON treatment.id = invoice.treatment_id
           JOIN appointment ON appointment.id = treatment.appointment_id
           WHERE invoice.id = $1
           FOR UPDATE OF invoice"#,
        id
    )
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or(AppError::NotFound)?;

    if current.status != InvoiceStatus::Created {
        return Err(AppError::Conflict(
            "only a created invoice can be accepted".to_owned(),
        ));
    }
    // Lines stay editable until here, so a Wegegeld line may have come after the invoice.
    ensure_travel_has_km(&mut transaction, current.treatment_id).await?;
    // The PDF is what goes out: a position added since would leave the shelf without being on
    // any invoice. NULL is an invoice without a PDF.
    let outdated = sqlx::query_scalar!("SELECT invoice_pdf_out_of_date($1)", id)
        .fetch_one(&mut *transaction)
        .await?;
    if outdated != Some(false) {
        return Err(AppError::field("pdf", "invoice.pdfStale"));
    }

    // After a Storno the positions bill drugs the shelf got back: they leave it again now.
    stock::book_given_back(&mut transaction, current.treatment_id).await?;
    // Acceptance is the freeze point: from here the treatment's dispenses are append-only — a
    // later change reverses them and books new drafts (FR-020).
    stock::freeze_treatment(&mut transaction, current.treatment_id).await?;
    // By post, no address: it is on paper the customer gets it.
    let recipients = if body.by_post {
        Vec::new()
    } else {
        clean_recipients(body.recipient_emails)
    };
    sqlx::query!(
        "UPDATE invoice
         SET status = 'accepted', ts_accepted = now(), email_recipients = $2
         WHERE id = $1",
        id,
        &recipients,
    )
    .execute(&mut *transaction)
    .await?;
    if body.by_post {
        // Released first, then posted — the same two steps as releasing and pressing "Per Post
        // versendet", in one transaction.
        mark_posted_in(&mut transaction, id).await?;
    }
    // Released and queued together, or neither. The mail goes out with the queue's next run;
    // a failure there stays on the queue row and shows on the dashboard (FR-031).
    if !recipients.is_empty() {
        usable_template(&state, &body.template)?;
        let documents = appointment_documents(&mut transaction, id, &body.attachment_ids).await?;
        mail_queue::queue(
            &mut transaction,
            id,
            mail_queue::Outgoing {
                kind: MailKind::Invoice,
                recipients: &recipients,
                send_after: body.send_at,
                template: Some(&body.template),
                documents: &documents,
                with_replaced: body.with_replaced && current.replaces_invoice_id.is_some(),
            },
        )
        .await?;
    }

    // A euthanasia drug on a line ends that animal's record: its date of death is the day of the
    // appointment, in the practice's time zone as the invoice prints it, and — as entering a
    // date of death by hand does — it is archived. A date already entered is the vet's and
    // stays; releasing again after an update finds it set and changes nothing. Cancelling does
    // not undo it: the animal died.
    if let Some(starts_at) = current.starts_at {
        sqlx::query!(
            "UPDATE patient SET date_of_death = $2, archived = true
              WHERE date_of_death IS NULL
                AND id IN (SELECT record.patient_id
                             FROM invoice
                             JOIN treatment_item item ON item.treatment_id = invoice.treatment_id
                             JOIN patient_treatment record ON record.id = item.patient_treatment_id
                             JOIN drug_packaging packaging ON packaging.id = item.drug_packaging_id
                             JOIN drug ON drug.id = packaging.drug_id
                            WHERE invoice.id = $1 AND drug.euthanasia)",
            id,
            starts_at.with_timezone(&Local).date_naive(),
        )
        .execute(&mut *transaction)
        .await?;
    }
    transaction.commit().await?;

    load(&state.pool, id).await.map(Json)
}

/// Refuses a template the mail could not go out with: one not configured, or whose file is not
/// in the templates folder — the form shows it disabled, but the folder may change meanwhile.
fn usable_template(state: &AppState, name: &str) -> AppResult<()> {
    match state.mailer.resolve(Some(name)) {
        Ok(_) => Ok(()),
        Err(TemplateProblem::Unknown(_)) => {
            Err(AppError::field("template", "invoice.unknownTemplate"))
        }
        Err(TemplateProblem::Missing { .. }) => {
            Err(AppError::field("template", "invoice.templateMissing"))
        }
    }
}

/// The documents asked to go with the invoice's mail, each one a file of the invoice's
/// appointment — of one of its animals' records (`treatment_file`) — and nothing else: not
/// another customer's lab result, not an animal's general file. Anything else is refused.
async fn appointment_documents(
    connection: &mut PgConnection,
    invoice_id: i64,
    requested: &[i64],
) -> AppResult<Vec<i64>> {
    let mut wanted = requested.to_vec();
    wanted.sort_unstable();
    wanted.dedup();
    if wanted.is_empty() {
        return Ok(wanted);
    }
    let found = sqlx::query_scalar!(
        "SELECT attachment.id
           FROM attachment
           JOIN patient_treatment ON patient_treatment.id = attachment.patient_treatment_id
           JOIN invoice ON invoice.treatment_id = patient_treatment.treatment_id
          WHERE invoice.id = $1 AND attachment.kind = 'treatment_file'
            AND attachment.id = ANY($2)
          ORDER BY attachment.id",
        invoice_id,
        &wanted,
    )
    .fetch_all(connection)
    .await?;
    if found != wanted {
        return Err(AppError::field("attachment_ids", "invoice.unknownDocument"));
    }
    Ok(found)
}

/// The addresses asked for, trimmed, without the empty ones.
fn clean_recipients(recipients: Vec<String>) -> Vec<String> {
    recipients
        .into_iter()
        .map(|email| email.trim().to_owned())
        .filter(|email| !email.is_empty())
        .collect()
}

#[utoipa::path(
    post,
    operation_id = "sendInvoice",
    path = "/api/invoices/{id}/send",
    tag = "invoices",
    params(("id" = i64, Path,)),
    request_body = SendInvoice,
    responses(
        (status = 200, description = "Queued; the mail goes out with the queue's next run", body = Invoice),
        (status = 409, description = "The invoice is not released, or is cancelled"),
        (status = 422, description = "No recipient was given")
    )
)]
pub async fn send(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<SendInvoice>,
) -> AppResult<Json<Invoice>> {
    let mut transaction = state.pool.begin().await?;
    let current = sqlx::query!(
        r#"SELECT status AS "status: InvoiceStatus", replaces_invoice_id
           FROM invoice WHERE id = $1 FOR UPDATE"#,
        id
    )
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or(AppError::NotFound)?;

    // A sent invoice may be sent again — that is when a resend is usually wanted.
    if matches!(
        current.status,
        InvoiceStatus::Created | InvoiceStatus::Cancelled
    ) {
        return Err(AppError::Conflict(
            "only a released invoice can be emailed".to_owned(),
        ));
    }

    let recipients = clean_recipients(body.recipient_emails);
    if recipients.is_empty() {
        return Err(AppError::field("recipient_emails", "field.required"));
    }

    sqlx::query!(
        "UPDATE invoice SET email_recipients = $2 WHERE id = $1",
        id,
        &recipients,
    )
    .execute(&mut *transaction)
    .await?;
    // Queued, not sent: the queue's next run delivers it, and a failure is kept there, on the
    // invoice and on the dashboard, rather than lost in a response. A mail already waiting —
    // or failing — for this invoice is replaced by this one.
    usable_template(&state, &body.template)?;
    let documents = appointment_documents(&mut transaction, id, &body.attachment_ids).await?;
    mail_queue::queue(
        &mut transaction,
        id,
        mail_queue::Outgoing {
            kind: MailKind::Invoice,
            recipients: &recipients,
            send_after: body.send_at,
            template: Some(&body.template),
            documents: &documents,
            with_replaced: body.with_replaced && current.replaces_invoice_id.is_some(),
        },
    )
    .await?;
    transaction.commit().await?;

    load(&state.pool, id).await.map(Json)
}

#[utoipa::path(
    post,
    operation_id = "sendInvoiceCancellation",
    path = "/api/invoices/{id}/send-cancellation",
    tag = "invoices",
    params(("id" = i64, Path,)),
    request_body = SendCancellation,
    responses(
        (status = 200, description = "The Storno mail is queued", body = Invoice),
        (status = 409, description = "Only a cancelled invoice that went out by e-mail and was not corrected"),
        (status = 422, description = "No address, or the Storno template's file is missing")
    )
)]
/// The Storno of a cancelled invoice that had gone out by e-mail and is not corrected — a
/// correction carries it itself (2026-12-20): its "Storniert" copy goes to the customer, with
/// the Storno template, through the queue like any invoice mail.
pub async fn send_cancellation(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<SendCancellation>,
) -> AppResult<Json<Invoice>> {
    let mut transaction = state.pool.begin().await?;
    let current = sqlx::query!(
        r#"SELECT status AS "status: InvoiceStatus", ts_sent_email,
                  EXISTS (SELECT 1 FROM invoice other WHERE other.replaces_invoice_id = invoice.id)
                      AS "replaced!"
           FROM invoice WHERE id = $1 FOR UPDATE"#,
        id
    )
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or(AppError::NotFound)?;
    if current.status != InvoiceStatus::Cancelled
        || current.ts_sent_email.is_none()
        || current.replaced
    {
        return Err(AppError::Conflict(
            "only a cancelled invoice that went out by e-mail and was not corrected".to_owned(),
        ));
    }

    let recipients = clean_recipients(body.recipient_emails);
    if recipients.is_empty() {
        return Err(AppError::field("recipient_emails", "field.required"));
    }
    if !state.mailer.cancellation_template().available {
        return Err(AppError::field("template", "invoice.templateMissing"));
    }
    mail_queue::queue(
        &mut transaction,
        id,
        mail_queue::Outgoing {
            kind: MailKind::Cancellation,
            recipients: &recipients,
            send_after: body.send_at,
            template: None,
            documents: &[],
            with_replaced: false,
        },
    )
    .await?;
    transaction.commit().await?;

    load(&state.pool, id).await.map(Json)
}

#[utoipa::path(
    post,
    operation_id = "markInvoicePosted",
    path = "/api/invoices/{id}/mark-posted",
    tag = "invoices",
    params(("id" = i64, Path,)),
    responses(
        (status = 200, description = "Recorded as handed over on paper", body = Invoice),
        (status = 409, description = "Only a released, unsent invoice can be marked as posted")
    )
)]
pub async fn mark_posted(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> AppResult<Json<Invoice>> {
    // Nothing else can observe a letter going into a postbox, so the vet says so here.
    let mut transaction = state.pool.begin().await?;
    let posted = mark_posted_in(&mut transaction, id).await?;
    transaction.commit().await?;

    if !posted {
        // Distinguish "no such invoice" from "wrong stage" — the UI shows different things.
        load(&state.pool, id).await?;
        return Err(AppError::Conflict(
            "only a released invoice that has not been sent can be marked as posted".to_owned(),
        ));
    }

    load(&state.pool, id).await.map(Json)
}

/// Records a released, unsent invoice as handed over on paper, and drops a mail still waiting
/// for it — on paper it has arrived, and the mail would only bring it a second time. False when
/// the invoice is not at that stage.
async fn mark_posted_in(transaction: &mut PgConnection, id: i64) -> AppResult<bool> {
    let updated = sqlx::query_scalar!(
        "UPDATE invoice SET status = 'sent', ts_sent_post = now()
         WHERE id = $1 AND status = 'accepted'
         RETURNING id",
        id,
    )
    .fetch_optional(&mut *transaction)
    .await?;
    if updated.is_some() {
        mail_queue::drop_for_invoice(transaction, id).await?;
    }
    Ok(updated.is_some())
}

#[utoipa::path(
    post,
    operation_id = "cancelInvoice",
    path = "/api/invoices/{id}/cancel",
    tag = "invoices",
    params(("id" = i64, Path,)),
    responses(
        (status = 200, body = Invoice),
        (status = 409, description = "The invoice is already cancelled")
    )
)]
pub async fn cancel(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> AppResult<Json<Invoice>> {
    let mut transaction = state.pool.begin().await?;
    let current = sqlx::query!(
        r#"SELECT status AS "status: InvoiceStatus", treatment_id FROM invoice WHERE id = $1
           FOR UPDATE"#,
        id,
    )
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or(AppError::NotFound)?;

    if current.status == InvoiceStatus::Cancelled {
        return Err(AppError::Conflict(
            "the invoice is already cancelled".to_owned(),
        ));
    }

    cancel_in_transaction(&mut transaction, id, current.treatment_id, Stock::GiveBack).await?;
    transaction.commit().await?;
    stamp_after_cancelling(&state, id).await;

    load(&state.pool, id).await.map(Json)
}

/// What cancelling does to the treatment's stock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stock {
    /// A Storno: the dispenses go back on the shelf by compensating corrections.
    GiveBack,
    /// An update: the invoice is replaced, the treatment's dispenses stand.
    Keep,
}

/// Cancels an invoice; a Storno also compensates its frozen dispenses.
async fn cancel_in_transaction(
    transaction: &mut Transaction<'_, Postgres>,
    invoice_id: i64,
    treatment_id: i64,
    stock: Stock,
) -> AppResult<()> {
    let status = sqlx::query_scalar!(
        r#"SELECT status AS "status: InvoiceStatus" FROM invoice WHERE id = $1"#,
        invoice_id
    )
    .fetch_one(&mut **transaction)
    .await?;

    // An invoice that never went out corrects nothing: its link passes on to the next one.
    sqlx::query!(
        "UPDATE invoice
            SET status = 'cancelled', ts_cancelled = now(),
                replaces_invoice_id = CASE WHEN status = 'created' THEN NULL
                                           ELSE replaces_invoice_id END
          WHERE id = $1",
        invoice_id
    )
    .execute(&mut **transaction)
    .await?;
    // A cancelled invoice must not reach the customer — not even from the queue.
    mail_queue::drop_for_invoice(transaction, invoice_id).await?;

    // A created invoice booked nothing — unless it corrects a released one: that one's dispenses
    // stood when it was replaced, and with this one gone no invoice is left to hold them.
    if stock == Stock::GiveBack
        && (matches!(
            status,
            InvoiceStatus::Accepted | InvoiceStatus::Sent | InvoiceStatus::Submitted
        ) || stock::holds_booked_stock(transaction, treatment_id).await?)
    {
        let reversed = stock::reverse_treatment_dispenses(transaction, treatment_id).await?;
        tracing::info!(
            invoice_id,
            reversed,
            "invoice cancelled, dispenses compensated"
        );
    }
    Ok(())
}

/// One queued mail, as the queue's run hands it to [`deliver`].
pub struct Delivery<'a> {
    pub kind: MailKind,
    pub recipients: &'a [String],
    /// The invoice template by name; a Storno has its own.
    pub template: Option<&'a str>,
    /// The appointment's documents that go with an invoice mail.
    pub documents: &'a [i64],
    /// The "Storniert" copy of the invoice this one corrects goes with it.
    pub with_replaced: bool,
}

/// A cancelled invoice's "Storniert" copy as a mail attachment; one that cannot be made is a
/// mail that cannot go out as asked.
async fn stamped_attachment(
    state: &AppState,
    transaction: &mut Transaction<'_, Postgres>,
    invoice_id: i64,
    number: &str,
) -> Result<MailAttachment, MailFailure> {
    match cancelled_pdf(state, transaction, invoice_id).await {
        Ok(Some(bytes)) => Ok(MailAttachment {
            name: format!("Rechnung-{number}-storniert.pdf"),
            mime_type: "application/pdf".to_owned(),
            bytes,
        }),
        Ok(None) => Err(MailFailure::refused(format!(
            "the cancelled invoice {number} has no PDF"
        ))),
        Err(error) => Err(MailFailure::refused(format!(
            "the \"Storniert\" copy of {number} could not be made: {error}"
        ))),
    }
}

/// Renders the invoice mail to `recipients` and hands it to the mail server — the mail queue's
/// one way out (`jobs::send_queued_mail`); no request calls it. The delivery is recorded on the
/// invoice, in the caller's transaction, only once the mail server took the message.
///
/// The outer result is the database; the inner one is the mail. What k-vet cannot build — no
/// PDF, an address it cannot parse, a template that fails — is a refusal like the mail
/// server's: trying again will not mend it.
pub async fn deliver(
    state: &AppState,
    transaction: &mut Transaction<'_, Postgres>,
    invoice_id: i64,
    delivery: Delivery<'_>,
) -> AppResult<Result<(), MailFailure>> {
    let Delivery {
        kind,
        recipients,
        template,
        documents,
        with_replaced,
    } = delivery;
    let row = sqlx::query!(
        r#"SELECT invoice.invoice_number, invoice.invoice_date, invoice.paid,
                  invoice.replaces_invoice_id,
                  attachment.sha256 AS "sha256?",
                  customer.salutation AS "salutation?: Salutation",
                  customer.first_name, customer.last_name,
                  customer.second_salutation AS "second_salutation?: Salutation",
                  customer.second_first_name, customer.second_last_name,
                  customer.invoice_salutation AS "invoice_salutation?: Salutation",
                  customer.invoice_first_name, customer.invoice_last_name,
                  customer.has_invoice_address,
                  settings.practice_name, settings.cc_emails, settings.bcc_emails
           FROM invoice
           LEFT JOIN attachment ON attachment.id = invoice.pdf_attachment_id
           JOIN treatment ON treatment.id = invoice.treatment_id
           LEFT JOIN patient_treatment ON patient_treatment.treatment_id = treatment.id
           LEFT JOIN patient ON patient.id = patient_treatment.patient_id
           LEFT JOIN customer ON customer.id = patient.customer_id
           CROSS JOIN global_settings settings
           WHERE invoice.id = $1
           LIMIT 1"#,
        invoice_id,
    )
    .fetch_optional(&mut **transaction)
    .await?
    .ok_or(AppError::NotFound)?;

    let patients = sqlx::query_scalar!(
        "SELECT patient.name
         FROM invoice
         JOIN patient_treatment ON patient_treatment.treatment_id = invoice.treatment_id
         JOIN patient ON patient.id = patient_treatment.patient_id
         WHERE invoice.id = $1
         ORDER BY patient.name",
        invoice_id,
    )
    .fetch_all(&mut **transaction)
    .await?;

    let total = invoice_total(&state.pool, invoice_id).await?;

    // The letter must greet whoever the PDF is addressed to. With a separate invoice address
    // that is the invoice recipient, and the household's second name does not belong to them.
    let addressed_to_invoice_recipient = row.has_invoice_address;
    let (salutation, first_name, last_name) = if addressed_to_invoice_recipient {
        (
            row.invoice_salutation,
            row.invoice_first_name.unwrap_or_default(),
            row.invoice_last_name.unwrap_or_default(),
        )
    } else {
        (
            row.salutation,
            row.first_name.unwrap_or_default(),
            row.last_name.unwrap_or_default(),
        )
    };
    let (second_salutation, second_first_name, second_last_name) = if addressed_to_invoice_recipient
    {
        (None, String::new(), String::new())
    } else {
        (
            row.second_salutation,
            row.second_first_name.unwrap_or_default(),
            row.second_last_name.unwrap_or_default(),
        )
    };

    // The invoice this one corrects, when its "Storniert" copy goes with the mail.
    let replaced = match (kind, with_replaced, row.replaces_invoice_id) {
        (MailKind::Invoice, true, Some(old)) => {
            sqlx::query!(
                "SELECT id, invoice_number, invoice_date FROM invoice WHERE id = $1",
                old
            )
            .fetch_optional(&mut **transaction)
            .await?
        }
        _ => None,
    };

    let context = InvoiceMail {
        greeting: greeting(salutation, &last_name, second_salutation, &second_last_name),
        salutation: salutation
            .map(|value| value.to_string())
            .unwrap_or_default(),
        first_name,
        last_name,
        second_salutation: second_salutation
            .map(|value| value.to_string())
            .unwrap_or_default(),
        second_first_name,
        second_last_name,
        invoice_number: row.invoice_number.clone(),
        invoice_date: date_de(row.invoice_date),
        invoice_total: money_de(total, &state.config.invoice.currency),
        practice_name: row.practice_name,
        patients: patients.into_iter().flatten().collect(),
        paid: row.paid,
        replaces_number: replaced
            .as_ref()
            .map(|old| old.invoice_number.clone())
            .unwrap_or_default(),
        replaces_date: replaced
            .as_ref()
            .map(|old| date_de(old.invoice_date))
            .unwrap_or_default(),
    };

    // The template chosen when the mail was queued, read now: gone or broken since, the mail
    // is refused with the reason rather than sent with another text. A Storno has its own.
    let rendered = match kind {
        MailKind::Invoice => state.mailer.render(&context, template),
        MailKind::Cancellation => state.mailer.render_cancellation(&context),
    };
    let rendered = match rendered {
        Ok(rendered) => rendered,
        Err(failure) => return Ok(Err(failure)),
    };

    // The invoice as it went out — or, for a Storno, its "Storniert" copy.
    let first = match kind {
        MailKind::Invoice => {
            let Some(sha256) = row.sha256 else {
                return Ok(Err(MailFailure::refused(
                    "the invoice has no PDF to attach",
                )));
            };
            match tokio::fs::read(state.files.content_path(&sha256)).await {
                Ok(bytes) => MailAttachment {
                    name: format!("Rechnung-{}.pdf", row.invoice_number),
                    mime_type: "application/pdf".to_owned(),
                    bytes,
                },
                Err(error) => {
                    return Ok(Err(MailFailure::refused(format!(
                        "the invoice PDF could not be read: {error}"
                    ))));
                }
            }
        }
        MailKind::Cancellation => {
            match stamped_attachment(state, transaction, invoice_id, &row.invoice_number).await {
                Ok(attachment) => attachment,
                Err(failure) => return Ok(Err(failure)),
            }
        }
    };
    let mut attachments = vec![first];
    if let Some(old) = &replaced {
        match stamped_attachment(state, transaction, old.id, &old.invoice_number).await {
            Ok(attachment) => attachments.push(attachment),
            Err(failure) => return Ok(Err(failure)),
        }
    }

    // The appointment's documents chosen to go with it, read now: one gone from the disk is
    // a mail that cannot be built as asked, so it is refused with its name rather than sent
    // without it.
    let stored = sqlx::query!(
        "SELECT sha256, mime_type, orig_name FROM attachment
          WHERE id = ANY($1) ORDER BY orig_name, id",
        documents,
    )
    .fetch_all(&mut **transaction)
    .await?;
    let mut document_names = Vec::with_capacity(stored.len());
    for document in stored {
        let name = if document.orig_name.trim().is_empty() {
            "Dokument".to_owned()
        } else {
            document.orig_name
        };
        let bytes = match tokio::fs::read(state.files.content_path(&document.sha256)).await {
            Ok(bytes) => bytes,
            Err(error) => {
                return Ok(Err(MailFailure::refused(format!(
                    "the document {name} could not be read: {error}"
                ))));
            }
        };
        document_names.push(name.clone());
        attachments.push(MailAttachment {
            name,
            mime_type: document.mime_type,
            bytes,
        });
    }

    let built = state.mailer.build_message(OutgoingInvoice {
        recipients,
        cc: &row.cc_emails,
        bcc: &row.bcc_emails,
        subject: &rendered.subject,
        body: &rendered.body,
        attachments,
    });
    let Ok(message) = built else {
        // The one thing `build_message` refuses is an address it cannot parse — the customer's,
        // or a CC/BCC from the settings; name them all, so the vet can find the bad one.
        let addresses = [recipients, &row.cc_emails[..], &row.bcc_emails[..]].concat();
        return Ok(Err(MailFailure::refused(format!(
            "an address cannot be used: {}",
            addresses.join(", ")
        ))));
    };
    if let Err(failure) = state.mailer.send(message).await {
        return Ok(Err(failure));
    }

    // A Storno is recorded on the cancelled invoice, as the "Storniert" copy that went with a
    // correction is on the one it corrects; neither moves an invoice on.
    let storno_of = match kind {
        MailKind::Cancellation => Some(invoice_id),
        MailKind::Invoice => replaced.as_ref().map(|old| old.id),
    };
    if let Some(cancelled) = storno_of {
        sqlx::query!(
            "UPDATE invoice SET ts_cancellation_sent_email = now(), cancellation_sent_to = $2
              WHERE id = $1",
            cancelled,
            recipients,
        )
        .execute(&mut **transaction)
        .await?;
    }
    if kind == MailKind::Cancellation {
        return Ok(Ok(()));
    }

    // The timestamp is written only after the mail server accepted the message, and it is what
    // moves the invoice on. A resend must not drag a submitted invoice back a stage. With it go
    // the addresses this message actually went to, CC and BCC included — what the screen shows
    // as "sent to", unlike `email_recipients`, which is only what was last asked for — and the
    // template it was written with.
    sqlx::query!(
        "UPDATE invoice
         SET ts_sent_email = now(),
             sent_email_to = $2,
             sent_email_cc = $3,
             sent_email_bcc = $4,
             sent_email_template = $5,
             sent_email_documents = $6,
             status = CASE WHEN status = 'accepted' THEN 'sent'::invoice_status ELSE status END
         WHERE id = $1",
        invoice_id,
        recipients,
        &row.cc_emails,
        &row.bcc_emails,
        rendered.template,
        &document_names,
    )
    .execute(&mut **transaction)
    .await?;
    Ok(Ok(()))
}

/// Renders the PDF and links it to the invoice as a content-addressed attachment — together with
/// what it shows (`snapshot`) and what it asks for (`total`), which are true of this PDF only.
async fn attach_pdf(
    state: &AppState,
    invoice_id: i64,
    mut document: InvoiceDocument,
    total: Decimal,
    snapshot: serde_json::Value,
) -> AppResult<()> {
    let logo = load_logo(state).await?;
    // The flag comes off the settings row, but the bytes come off the disk, and those can
    // disagree — `load_logo` warns and carries on when the file has gone. Believing the row
    // then hands the template a `logo_present` with nothing behind it, and Typst stops on
    // "unknown image format", so a missing file would take every invoice down with it.
    document.practice.logo_present = logo.is_some();
    let config = std::sync::Arc::clone(&state.config);
    let qr = document.invoice.qr_payload.as_deref().and_then(giro_svg);

    // Typesetting is CPU-bound — keep it off the async worker threads.
    let bytes =
        tokio::task::spawn_blocking(move || pdf::render_invoice(&config, &document, logo, qr))
            .await
            .map_err(|error| AppError::internal("joining the PDF task", error))??;

    let number = sqlx::query_scalar!(
        "SELECT invoice_number FROM invoice WHERE id = $1",
        invoice_id
    )
    .fetch_one(&state.pool)
    .await?;

    let stored = state
        .files
        .store(BytesSource::new(bytes.clone()), u64::MAX)
        .await?;
    let attachment_id: i64 = sqlx::query_scalar!(
        r#"INSERT INTO attachment
               (sha256, mime_type, size_bytes, orig_name, kind)
           VALUES ($1, 'application/pdf', $2, $3, 'referenced')
           RETURNING id"#,
        stored.sha256,
        stored.size_bytes,
        format!("Rechnung-{number}.pdf"),
    )
    .fetch_one(&state.pool)
    .await?;

    sqlx::query!(
        "UPDATE invoice SET pdf_attachment_id = $2, total_gross = $3, pdf_snapshot = $4
          WHERE id = $1",
        invoice_id,
        attachment_id,
        total,
        snapshot,
    )
    .execute(&state.pool)
    .await?;
    Ok(())
}

async fn load_logo(state: &AppState) -> AppResult<Option<Vec<u8>>> {
    let sha256 = sqlx::query_scalar!(
        "SELECT attachment.sha256
         FROM global_settings
         JOIN attachment ON attachment.id = global_settings.logo_attachment_id",
    )
    .fetch_optional(&state.pool)
    .await?;

    match sha256 {
        Some(sha256) => match tokio::fs::read(state.files.content_path(&sha256)).await {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) => {
                tracing::warn!(%error, "practice logo is missing on disk, rendering without it");
                Ok(None)
            }
        },
        None => Ok(None),
    }
}

/// Assembles everything the invoice template prints, formatted German, and the sum it asks for.
async fn build_document(
    connection: &mut PgConnection,
    state: &AppState,
    invoice_id: i64,
) -> AppResult<(InvoiceDocument, Decimal)> {
    let currency = state.config.invoice.currency.clone();

    let invoice = sqlx::query!(
        r#"SELECT invoice.invoice_number, invoice.invoice_date, invoice.due_date,
                  invoice.includes_finding, invoice.paid,
                  invoice.note, invoice.treatment_id,
                  appointment.starts_at,
                  replaced.invoice_number AS "replaces_number?",
                  replaced.invoice_date AS "replaces_date?"
           FROM invoice
           JOIN treatment ON treatment.id = invoice.treatment_id
           JOIN appointment ON appointment.id = treatment.appointment_id
           LEFT JOIN invoice replaced ON replaced.id = invoice.replaces_invoice_id
           WHERE invoice.id = $1"#,
        invoice_id,
    )
    .fetch_optional(&mut *connection)
    .await?
    .ok_or(AppError::NotFound)?;

    let settings = sqlx::query!(
        "SELECT practice_name, practice_street, practice_zip, practice_city, email, iban,
                bic, bank_name, ustid, logo_attachment_id, account_holder
         FROM global_settings LIMIT 1",
    )
    .fetch_one(&mut *connection)
    .await?;

    let patients = sqlx::query!(
        r#"SELECT patient_treatment.id,
                  patient_treatment.treatment_reason AS "treatment_reason: Jsonb<RichText>",
                  patient_treatment.finding AS "finding: Jsonb<RichText>",
                  patient.name, patient.customer_id, patient.species, patient.race,
                  patient.date_of_birth, patient.chip_number
           FROM patient_treatment
           JOIN patient ON patient.id = patient_treatment.patient_id
           WHERE patient_treatment.treatment_id = $1
           ORDER BY patient.name"#,
        invoice.treatment_id,
    )
    .fetch_all(&mut *connection)
    .await?;

    // The treatment says whose visit it was; it no longer has to be guessed from whichever
    // animal sorted first by name, which was wrong the moment a treatment held two owners.
    let customer_id = sqlx::query_scalar!(
        "SELECT customer_id FROM treatment WHERE id = $1",
        invoice.treatment_id,
    )
    .fetch_optional(&mut *connection)
    .await?
    .flatten()
    .ok_or_else(|| AppError::field("patients", "invoice.noPatient"))?;
    let recipient = recipient_lines(&mut *connection, customer_id).await?;
    let greeting = recipient.greeting.clone();

    let items = treatment_items::load_items(&mut *connection, invoice.treatment_id).await?;
    let patient_names: std::collections::HashMap<i64, String> = patients
        .iter()
        .map(|patient| (patient.id, patient.name.clone().unwrap_or_default()))
        .collect();

    // Packaging kind and marketing authorisation number for the grey sub-label, and whether the
    // drug is used outside its approval as a whole; none is pinned on the line, so they are read
    // from the catalog at render time.
    let packaging_ids: Vec<i64> = items
        .iter()
        .filter_map(|item| item.drug_packaging_id)
        .collect();
    let packagings: Vec<PackagingDetail> = sqlx::query!(
        r#"SELECT packaging.id, packaging.kind AS "kind: PackagingKind", drug.approval_number,
                  drug.human_drug OR drug.redesignation AS "redesignated!", drug.without_stock,
                  drug.not_a_medicine
           FROM drug_packaging packaging
           JOIN drug ON drug.id = packaging.drug_id
           WHERE packaging.id = ANY($1)"#,
        &packaging_ids,
    )
    .fetch_all(&mut *connection)
    .await?
    .into_iter()
    .map(|row| PackagingDetail {
        id: row.id,
        kind: row.kind,
        approval_number: row.approval_number,
        redesignated: row.redesignated,
        consumable: row.without_stock,
        not_a_medicine: row.not_a_medicine,
    })
    .collect();

    // One entry per printed row: a dispensed drug line prints its whole packs and its rest as two.
    let groups = money::vat_summary(&treatment_items::billing_rows(&items));

    // Each printed row with the animal it is for: a line can print as two rows.
    let rows: Vec<(Option<i64>, InvoiceLine)> = items
        .iter()
        .flat_map(|item| {
            // Only worth printing when the invoice covers more than one animal.
            let patient = if patients.len() > 1 {
                item.patient_treatment_id
                    .and_then(|id| patient_names.get(&id).cloned())
                    .unwrap_or_default()
            } else {
                String::new()
            };
            invoice_rows(item, &packagings, patient, &currency)
                .into_iter()
                .map(|row| (item.patient_treatment_id, row))
        })
        .collect();

    let treatment_date = invoice
        .starts_at
        .map(|starts_at| date_de(starts_at.with_timezone(&Local).date_naive()))
        .unwrap_or_default();

    let address_lines: Vec<String> = [
        settings.practice_street.trim(),
        &format!(
            "{} {}",
            settings.practice_zip.trim(),
            settings.practice_city.trim()
        ),
    ]
    .into_iter()
    .map(str::trim)
    .filter(|line| !line.is_empty())
    .map(str::to_owned)
    .collect();

    let descriptions: std::collections::HashMap<i64, String> = patients
        .iter()
        .map(|patient| {
            (
                patient.id,
                patient_description(
                    patient.species.as_deref(),
                    patient.race.as_deref(),
                    patient.date_of_birth,
                    patient.chip_number.as_deref(),
                ),
            )
        })
        .collect();

    let patient_pairs: Vec<(i64, String)> = patients
        .iter()
        .map(|patient| (patient.id, patient.name.clone().unwrap_or_default()))
        .collect();

    let total = money::total_gross(&groups);
    // No GiroCode is not an error: an empty IBAN or a non-euro currency is ordinary
    // configuration, and it should cost the invoice its QR code, not its render.
    // Paid on the spot: nothing to transfer, so no GiroCode to scan.
    let holder = account_holder(&settings.account_holder, &settings.practice_name);
    let qr_payload = if invoice.paid {
        None
    } else {
        giro::epc_payload(
            &holder,
            &settings.iban,
            &settings.bic,
            total,
            &format!("Rechnung {}", invoice.invoice_number),
            &currency,
        )
    };

    let document = InvoiceDocument {
        practice: PracticeBlock {
            name: settings.practice_name.clone(),
            address: address_lines.join("\n"),
            address_line: address_lines.join(", "),
            email: settings.email,
            account_holder: holder,
            // Grouped in fours for the reader; the GiroCode above took the raw value.
            iban: pdf::iban_de(&settings.iban),
            bic: settings.bic,
            bank_name: settings.bank_name,
            ustid: settings.ustid,
            logo_present: settings.logo_attachment_id.is_some(),
        },
        invoice: InvoiceBlock {
            number: invoice.invoice_number,
            date: date_de(invoice.invoice_date),
            due_date: invoice.due_date.map(date_de).unwrap_or_default(),
            replaces_number: invoice.replaces_number.unwrap_or_default(),
            replaces_date: invoice.replaces_date.map(date_de).unwrap_or_default(),
            treatment_date: treatment_date.clone(),
            recipient: recipient.lines,
            sender_line: [settings.practice_name, address_lines.join(", ")]
                .into_iter()
                .filter(|part| !part.trim().is_empty())
                .collect::<Vec<_>>()
                .join(", "),
            greeting,
            patients: patients
                .iter()
                .map(|patient| patient.name.clone().unwrap_or_default())
                .collect(),
            treatment_heading: treatment_heading(&patient_pairs, &descriptions, &treatment_date),
            // One report per animal, in the order the groups print. An animal with neither a
            // reason nor a finding is left out rather than printed as a bare name, and the
            // finding is only there when the vet asked for it (FR-030).
            reports: patients
                .iter()
                .filter_map(|patient| {
                    let reason = patient
                        .treatment_reason
                        .as_ref()
                        .map(|document| &document.0);
                    let finding = patient
                        .finding
                        .as_ref()
                        .map(|document| &document.0)
                        .filter(|_| invoice.includes_finding);
                    if reason.is_none_or(RichText::is_blank)
                        && finding.is_none_or(RichText::is_blank)
                    {
                        return None;
                    }
                    Some(pdf::PatientReport {
                        patient: patient.name.clone().unwrap_or_default(),
                        description: descriptions.get(&patient.id).cloned().unwrap_or_default(),
                        treatment_reason: reason.map(RichText::plain_text).unwrap_or_default(),
                        finding: finding.map(RichText::plain_text).unwrap_or_default(),
                        treatment_reason_blocks: reason
                            .map(RichText::print_blocks)
                            .unwrap_or_default(),
                        finding_blocks: finding.map(RichText::print_blocks).unwrap_or_default(),
                    })
                })
                .collect(),
            patient_groups: group_by_patient(&rows, &patient_names, &descriptions, &treatment_date),
            items: rows.into_iter().map(|(_, row)| row).collect(),
            vat_groups: pdf::vat_groups_de(&groups, &currency),
            total: money_de(total, &currency),
            note: invoice.note.unwrap_or_default(),
            paid: invoice.paid,
            qr_present: qr_payload.is_some(),
            qr_payload,
        },
    };
    Ok((document, total))
}

/// Renders the GiroCode payload to an SVG for the template.
fn giro_svg(payload: &str) -> Option<String> {
    use fast_qr::convert::{Builder, Shape, svg::SvgBuilder};

    // Error-correction level M is what EPC069-12 recommends for a GiroCode.
    let code = fast_qr::QRBuilder::new(payload)
        .ecl(fast_qr::ECL::M)
        .build()
        .inspect_err(|error| tracing::warn!(%error, "the GiroCode payload did not fit a QR code"))
        .ok()?;
    Some(SvgBuilder::default().shape(Shape::Square).to_str(&code))
}

/// Catalog facts a drug line prints but does not pin: what kind of packaging it was and, for an
/// original, the marketing authorisation number.
struct PackagingDetail {
    id: i64,
    kind: PackagingKind,
    approval_number: Option<String>,
    /// The drug is a Humanpräparat, or flagged "Umwidmung" as a whole: every line of it is used
    /// outside its approval.
    redesignated: bool,
    /// A consumable "Ohne Bestand" — not an Arzneimittel, so it is counted in "Stück", not
    /// "Originalpackungen" (migration 0043).
    consumable: bool,
    /// "Kein Medikament" (migration 0045): outside the AMPreisV, so a Teilmenge carries no
    /// Anbruchaufschlag to mention.
    not_a_medicine: bool,
}

/// `Hund, Havaneser, Geburtsdatum: 01.01.2021, Chipnummer: 276098106222333` — empty parts are
/// simply left out.
///
/// The chip goes last, after the date of birth, and that position is load-bearing:
/// [`treatment_heading`] takes this same string apart again by splitting on `, Geburtsdatum:`
/// and keeping the head, so anything appended after the date stays out of the heading. Put
/// between the race and the date it would leak into it.
fn patient_description(
    species: Option<&str>,
    race: Option<&str>,
    date_of_birth: Option<chrono::NaiveDate>,
    chip_number: Option<&str>,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    parts.extend(
        species
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
    );
    parts.extend(
        race.map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
    );
    parts.extend(date_of_birth.map(|date| format!("Geburtsdatum: {}", date_de(date))));
    parts.extend(
        chip_number
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|chip| format!("Chipnummer: {chip}")),
    );
    parts.join(", ")
}

/// The grey second line under a billing position.
/// Whom a transfer goes to: the account holder from Einstellungen, or — while that is empty, as
/// on every installation from before migration 0042 — the practice's name.
fn account_holder(account_holder: &str, practice_name: &str) -> String {
    let holder = account_holder.trim();
    if holder.is_empty() {
        practice_name.trim().to_owned()
    } else {
        holder.to_owned()
    }
}

/// The rows one line prints: one, or a dispensed drug's whole packs and its rest as a Teilmenge,
/// each with its own unit price and total (requirements/prices.md).
fn invoice_rows(
    item: &treatment_items::TreatmentItem,
    packagings: &[PackagingDetail],
    patient: String,
    currency: &str,
) -> Vec<InvoiceLine> {
    // "(Umwidmung)": a Humanpräparat or a drug flagged so as a whole, or this one position.
    let redesignation = item.redesignation
        || item
            .drug_packaging_id
            .and_then(|id| packagings.iter().find(|row| row.id == id))
            .is_some_and(|packaging| packaging.redesignated);
    let row = |quantity: Decimal, unit: String, detail: String, price: String, total: Decimal| {
        InvoiceLine {
            position: item.position,
            name: item.name.clone(),
            patient: patient.clone(),
            quantity: number_de(quantity),
            unit,
            factor: item.factor.map(percent_de).unwrap_or_default(),
            got_number: item.got_number.clone().unwrap_or_default(),
            km: item.km.map(number_de).unwrap_or_default(),
            vat: percent_de(item.vat_percent),
            detail,
            price,
            // Exact by construction: VAT is rounded per row, so `net + vat` needs no further
            // rounding and the column sums to the VAT group's gross (`money::vat_summary`).
            total: money_de(total, currency),
            redesignation,
        }
    };
    // The unit agrees with the number before it (2026-12-16): "1 Tablette", "2 Tabletten".
    let unit = |quantity: Decimal| item.unit.map(|unit| unit.de(quantity)).unwrap_or_default();
    let Some(dispense) = &item.dispense else {
        return vec![row(
            item.quantity,
            unit(item.quantity).to_owned(),
            line_detail(item, packagings),
            money_de(item.price_gross, currency),
            item.line_gross,
        )];
    };
    let mut rows = Vec::with_capacity(2);
    if let Some(packs) = &dispense.packs {
        let consumable = item
            .drug_packaging_id
            .and_then(|id| packagings.iter().find(|row| row.id == id))
            .is_some_and(|packaging| packaging.consumable);
        // A consumable is counted in pieces, not packs: "3 Stück" for a syringe set up as one,
        // "2 Stück à 5 m" for a roll of bandage — never "Originalpackung", which is a drug's.
        let label = match (consumable, packs.quantity == Decimal::ONE) {
            (true, _) => "Stück",
            (false, true) => "Originalpackung",
            (false, false) => "Originalpackungen",
        };
        let mut detail = if consumable && dispense.rule.pack_size == Decimal::ONE {
            format!("{} {label}", number_de(packs.quantity))
        } else {
            format!(
                "{} {label} à {} {}",
                number_de(packs.quantity),
                number_de(dispense.rule.pack_size),
                unit(dispense.rule.pack_size)
            )
        };
        if let Some(approval) = item
            .drug_packaging_id
            .and_then(|id| packagings.iter().find(|row| row.id == id))
            .and_then(|packaging| packaging.approval_number.as_deref())
            .map(str::trim)
            .filter(|approval| !approval.is_empty())
        {
            detail.push_str(&format!(", Zulassungsnr: {approval}"));
        }
        rows.push(row(
            packs.quantity,
            label.to_owned(),
            detail.trim_end().to_owned(),
            money_de(packs.price_gross, currency),
            packs.line_gross,
        ));
    }
    if let Some(rest) = &dispense.remainder {
        let not_a_medicine = item
            .drug_packaging_id
            .and_then(|id| packagings.iter().find(|row| row.id == id))
            .is_some_and(|packaging| packaging.not_a_medicine);
        // The AMPreisV's § 4 mark-up is what "mit Anbruchaufschlag" names; a product that is no
        // medicine is priced pro rata and has none.
        let surcharge = if not_a_medicine {
            ""
        } else {
            ", mit Anbruchaufschlag"
        };
        rows.push(row(
            rest.quantity,
            unit(rest.quantity).to_owned(),
            format!(
                "Teilmenge {} {}{surcharge}",
                number_de(rest.quantity),
                unit(rest.quantity)
            )
            .trim_end()
            .replace(" ,", ","),
            unit_price_de(rest.price_gross, currency),
            rest.line_gross,
        ));
    }
    rows
}

fn line_detail(item: &treatment_items::TreatmentItem, packagings: &[PackagingDetail]) -> String {
    // A GOT position always prints its number; a self-defined position that names one is only
    // charged *analogously* to it (§ 8 GOT), and the customer-facing document says which.
    if let Some(number) = item.got_number.as_deref().map(str::trim)
        && !number.is_empty()
    {
        return if item.got_analogous {
            format!("GOT-Nr. {number} (§8)")
        } else {
            format!("GOT-Nr. {number}")
        };
    }
    let Some(packaging_id) = item.drug_packaging_id else {
        return String::new();
    };
    let Some(packaging) = packagings.iter().find(|row| row.id == packaging_id) else {
        return String::new();
    };
    match packaging.kind {
        PackagingKind::Original => {
            let pack = if packaging.consumable {
                "Stück"
            } else {
                "Originalpackung"
            };
            let label = format!("{} {pack}", number_de(item.quantity));
            match packaging.approval_number.as_deref().map(str::trim) {
                Some(approval) if !approval.is_empty() => {
                    format!("{label}, Zulassungsnr: {approval}")
                }
                _ => label,
            }
        }
        PackagingKind::Subset => match item.unit {
            Some(unit) => format!("{} {}", number_de(item.quantity), unit.de(item.quantity)),
            None => number_de(item.quantity),
        },
    }
}

/// `Behandlung/Konsultation Eddie (Hund – Havaneser) am 28.07.2026`.
fn treatment_heading(
    patients: &[(i64, String)],
    descriptions: &std::collections::HashMap<i64, String>,
    treatment_date: &str,
) -> String {
    if patients.is_empty() {
        return String::new();
    }
    let named: Vec<String> = patients
        .iter()
        .map(|(id, name)| match descriptions.get(id) {
            // The heading reads "Eddie (Hund – Havaneser)"; the date of birth is already in the
            // table above, so it is dropped here.
            Some(description) if !description.is_empty() => format!(
                "{name} ({})",
                description
                    .split(", Geburtsdatum:")
                    .next()
                    .unwrap_or(description)
                    .replace(", ", " – "),
            ),
            _ => name.clone(),
        })
        .collect();
    let who = named.join(", ");
    if treatment_date.is_empty() {
        format!("Behandlung/Konsultation {who}")
    } else {
        format!("Behandlung/Konsultation {who} am {treatment_date}")
    }
}

/// Groups the printable lines per animal, keeping the vet's ordering.
///
/// Groups appear in the order their first line does, and lines keep their order inside a group,
/// so reordering positions in the treatment reorders the invoice the same way. Lines with no
/// animal (a service the vet left unattributed) collect into a trailing group with an empty
/// name, which the template prints without a `Tier:` heading.
fn group_by_patient(
    rows: &[(Option<i64>, InvoiceLine)],
    names: &std::collections::HashMap<i64, String>,
    descriptions: &std::collections::HashMap<i64, String>,
    service_date: &str,
) -> Vec<PatientGroup> {
    let mut groups: Vec<(Option<i64>, PatientGroup)> = Vec::new();
    for (key, line) in rows {
        let key = *key;
        if let Some((_, group)) = groups.iter_mut().find(|(existing, _)| *existing == key) {
            group.items.push(line.clone());
            continue;
        }
        groups.push((
            key,
            PatientGroup {
                patient: key
                    .and_then(|id| names.get(&id).cloned())
                    .unwrap_or_default(),
                description: key
                    .and_then(|id| descriptions.get(&id).cloned())
                    .unwrap_or_default(),
                service_date: service_date.to_owned(),
                items: vec![line.clone()],
            },
        ));
    }
    // Unattributed lines belong at the end, after every animal.
    groups.sort_by_key(|(key, _)| key.is_none());
    groups.into_iter().map(|(_, group)| group).collect()
}

/// The recipient of this invoice: the address block and the salutation that goes with it.
struct Recipient {
    lines: Vec<String>,
    greeting: String,
}

/// Loads the customer's address columns, formats the invoice address block and the salutation.
///
/// Both follow the *invoice* recipient when the customer has a separate invoice address —
/// addressing the envelope to one person and the letter inside to another would be a bug.
async fn recipient_lines(connection: &mut PgConnection, customer_id: i64) -> AppResult<Recipient> {
    let customer = sqlx::query!(
        r#"SELECT company, invoice_company,
                  salutation AS "salutation?: Salutation", first_name, last_name,
                  second_salutation AS "second_salutation?: Salutation",
                  second_first_name, second_last_name, has_second_name,
                  home_addon, home_street, home_zip, home_city,
                  invoice_salutation AS "invoice_salutation?: Salutation",
                  invoice_first_name, invoice_last_name, invoice_addon, invoice_street,
                  invoice_zip, invoice_city, has_invoice_address
           FROM customer WHERE id = $1"#,
        customer_id,
    )
    .fetch_optional(&mut *connection)
    .await?
    .ok_or(AppError::NotFound)?;

    let greeting = if customer.has_invoice_address {
        // The second name belongs to the household, not to the invoice recipient.
        greeting(
            customer.invoice_salutation,
            customer.invoice_last_name.as_deref().unwrap_or_default(),
            None,
            "",
        )
    } else {
        greeting(
            customer.salutation,
            customer.last_name.as_deref().unwrap_or_default(),
            customer.second_salutation,
            customer.second_last_name.as_deref().unwrap_or_default(),
        )
    };

    let lines = pdf::address_block(&CustomerAddress {
        company: customer.company,
        invoice_company: customer.invoice_company,
        salutation: customer.salutation,
        first_name: customer.first_name,
        last_name: customer.last_name,
        second_salutation: customer.second_salutation,
        second_first_name: customer.second_first_name,
        second_last_name: customer.second_last_name,
        has_second_name: customer.has_second_name,
        home_addon: customer.home_addon,
        home_street: customer.home_street,
        home_zip: customer.home_zip,
        home_city: customer.home_city,
        invoice_salutation: customer.invoice_salutation,
        invoice_first_name: customer.invoice_first_name,
        invoice_last_name: customer.invoice_last_name,
        invoice_addon: customer.invoice_addon,
        invoice_street: customer.invoice_street,
        invoice_zip: customer.invoice_zip,
        invoice_city: customer.invoice_city,
        has_invoice_address: customer.has_invoice_address,
    });

    Ok(Recipient { lines, greeting })
}

/// What the invoice asks for: the sum on its PDF. One without — not rendered yet, or from before
/// the sum was kept and changed since — is worked out from the treatment's lines.
async fn invoice_total(pool: &PgPool, invoice_id: i64) -> AppResult<Decimal> {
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
    let row = sqlx::query!(
        r#"SELECT invoice.id, invoice.treatment_id, invoice.invoice_number, invoice.invoice_date,
                  invoice.status AS "status: InvoiceStatus", invoice.includes_finding,
                  invoice.paid,
                  invoice.note, invoice.pdf_attachment_id, invoice.email_recipients,
                  invoice.ts_accepted, invoice.ts_sent_email, invoice.ts_sent_post,
                  invoice.sent_email_to, invoice.sent_email_cc, invoice.sent_email_bcc,
                  invoice.sent_email_template, invoice.sent_email_documents,
                  invoice.ts_submitted,
                  invoice.ts_cancelled, invoice.created_at,
                  invoice.ts_cancellation_sent_email, invoice.cancellation_sent_to,
                  replaced.id AS "replaced_id?",
                  replaced.invoice_number AS "replaced_number?",
                  replaced.invoice_date AS "replaced_date?",
                  replaced.ts_sent_email AS "replaced_ts_sent_email?",
                  replaced.ts_cancellation_sent_email AS "replaced_ts_cancellation_sent_email?",
                  (SELECT other.id FROM invoice other
                    WHERE other.replaces_invoice_id = invoice.id) AS "replaced_by_id?"
           FROM invoice
           LEFT JOIN invoice replaced ON replaced.id = invoice.replaces_invoice_id
           WHERE invoice.id = $1"#,
        id,
    )
    .fetch_optional(pool)
    .await?
    .ok_or(AppError::NotFound)?;

    let parties = treatments::parties(pool, row.treatment_id).await?;
    let email_queue = mail_queue::for_invoice(&mut *pool.acquire().await?, id).await?;

    Ok(Invoice {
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
        email_queue,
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
        total_gross: invoice_total(pool, id).await?,
        created_at: row.created_at,
    })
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

/// Which invoices are handed over: the ones the page showed. The mail queue moves invoices on by
/// itself, so "all that are waiting" can be more than the vet saw, and downloaded.
#[derive(Debug, Deserialize, ToSchema)]
pub struct BulkSubmit {
    pub invoice_ids: Vec<i64>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct BulkSubmitResult {
    /// How many invoices were handed over.
    pub submitted: i64,
    /// Their numbers, so the vet can tick them off against the bookkeeper's list.
    pub invoice_numbers: Vec<String>,
    /// Asked for, and left waiting: without a PDF the bookkeeper got nothing for them.
    pub without_pdf: Vec<String>,
}

/// Which waiting invoices the ZIP holds.
#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PendingPdfsQuery {
    /// Invoice ids, separated by commas; absent, every waiting one.
    pub ids: Option<String>,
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

    let mut invoices = Vec::with_capacity(ids.len());
    for id in ids {
        invoices.push(load(&state.pool, id).await?);
    }
    Ok(Json(invoices))
}

#[utoipa::path(
    post,
    operation_id = "submitInvoice",
    path = "/api/invoices/{id}/submit",
    tag = "invoices",
    params(("id" = i64, Path,)),
    responses(
        (status = 200, body = Invoice),
        (status = 409, description = "Only a sent invoice can be submitted")
    )
)]
pub async fn submit(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> AppResult<Json<Invoice>> {
    // The bookkeeper only ever receives invoices the customer already has.
    let updated = sqlx::query_scalar!(
        "UPDATE invoice SET status = 'submitted', ts_submitted = now()
         WHERE id = $1 AND status = 'sent'
         RETURNING id",
        id,
    )
    .fetch_optional(&state.pool)
    .await?;

    if updated.is_none() {
        // Distinguish "no such invoice" from "wrong stage" — the UI shows different things.
        load(&state.pool, id).await?;
        return Err(AppError::Conflict(
            "only a sent invoice can be submitted to bookkeeping".to_owned(),
        ));
    }

    load(&state.pool, id).await.map(Json)
}

#[utoipa::path(
    post,
    operation_id = "bulkSubmitInvoices",
    path = "/api/invoices/bulk-submit",
    tag = "invoices",
    request_body = BulkSubmit,
    responses((status = 200, body = BulkSubmitResult))
)]
pub async fn bulk_submit(
    State(state): State<AppState>,
    Json(body): Json<BulkSubmit>,
) -> AppResult<Json<BulkSubmitResult>> {
    let mut transaction = state.pool.begin().await?;
    let without_pdf = sqlx::query_scalar!(
        "SELECT invoice_number FROM invoice
          WHERE id = ANY($1) AND status = 'sent' AND pdf_attachment_id IS NULL
          ORDER BY invoice_number",
        &body.invoice_ids,
    )
    .fetch_all(&mut *transaction)
    .await?;
    // One statement, one timestamp: the whole month is handed over as a single act.
    let mut invoice_numbers = sqlx::query_scalar!(
        "UPDATE invoice SET status = 'submitted', ts_submitted = now()
         WHERE id = ANY($1) AND status = 'sent' AND pdf_attachment_id IS NOT NULL
         RETURNING invoice_number",
        &body.invoice_ids,
    )
    .fetch_all(&mut *transaction)
    .await?;
    transaction.commit().await?;

    invoice_numbers.sort();
    Ok(Json(BulkSubmitResult {
        submitted: i64::try_from(invoice_numbers.len()).unwrap_or(i64::MAX),
        invoice_numbers,
        without_pdf,
    }))
}

#[utoipa::path(
    get,
    operation_id = "pendingInvoicePdfs",
    path = "/api/invoices/pending-pdfs",
    tag = "invoices",
    params(PendingPdfsQuery),
    responses(
        (status = 200, description = "ZIP of the waiting invoices' PDFs; one that is missing is named in a text file beside them"),
        (status = 409, description = "No invoice is waiting for the bookkeeper")
    )
)]
pub async fn pending_pdfs(
    State(state): State<AppState>,
    Query(query): Query<PendingPdfsQuery>,
) -> AppResult<Response> {
    let ids = query
        .ids
        .map(|ids| {
            ids.split(',')
                .map(|id| id.trim().parse::<i64>())
                .collect::<Result<Vec<_>, _>>()
        })
        .transpose()
        .map_err(|_| AppError::BadRequest("ids are numbers separated by commas".to_owned()))?;
    let rows = sqlx::query!(
        r#"SELECT invoice.invoice_number, attachment.sha256 AS "sha256?"
           FROM invoice
           LEFT JOIN attachment ON attachment.id = invoice.pdf_attachment_id
           WHERE invoice.status = 'sent' AND ($1::bigint[] IS NULL OR invoice.id = ANY($1))
           ORDER BY invoice.invoice_number"#,
        ids.as_deref(),
    )
    .fetch_all(&state.pool)
    .await?;

    if rows.is_empty() {
        return Err(AppError::Conflict(
            "no invoice is waiting for the bookkeeper".to_owned(),
        ));
    }

    let mut files = Vec::with_capacity(rows.len());
    let mut missing = Vec::new();
    for row in rows {
        // One missing PDF must not cost the bookkeeper all the others — but it is said.
        let bytes = match &row.sha256 {
            Some(sha256) => tokio::fs::read(state.files.content_path(sha256))
                .await
                .map_err(|error| error.to_string()),
            None => Err("the invoice has none".to_owned()),
        };
        match bytes {
            Ok(bytes) => files.push((format!("Rechnung-{}.pdf", row.invoice_number), bytes)),
            Err(error) => {
                tracing::error!(invoice_number = %row.invoice_number, error, "pending invoice without a PDF");
                missing.push(row.invoice_number);
            }
        }
    }
    if !missing.is_empty() {
        let text = format!(
            "Zu diesen Rechnungen fehlt das PDF:\r\n\r\n{}\r\n",
            missing.join("\r\n")
        );
        files.push(("FEHLENDE-RECHNUNGEN.txt".to_owned(), text.into_bytes()));
    }

    let archive = tokio::task::spawn_blocking(move || zip_files(files))
        .await
        .map_err(|error| AppError::Internal(format!("bundling the PDFs failed: {error}")))??;

    let filename = format!("Rechnungen-{}.zip", Local::now().date_naive());
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/zip".to_owned()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{filename}\""),
            ),
        ],
        archive,
    )
        .into_response())
}

/// Packs named files into an in-memory ZIP. Invoice PDFs are a few dozen kilobytes each.
fn zip_files(files: Vec<(String, Vec<u8>)>) -> AppResult<Vec<u8>> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, bytes) in files {
        writer
            .start_file(name, options)
            .and_then(|()| writer.write_all(&bytes).map_err(Into::into))
            .map_err(|error| AppError::Internal(format!("writing the ZIP failed: {error}")))?;
    }
    writer
        .finish()
        .map(Cursor::into_inner)
        .map_err(|error| AppError::Internal(format!("closing the ZIP failed: {error}")))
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn dob() -> Option<NaiveDate> {
        NaiveDate::from_ymd_opt(2021, 1, 1)
    }

    #[test]
    fn the_chip_number_follows_the_date_of_birth() {
        assert_eq!(
            patient_description(
                Some("Hund"),
                Some("Havaneser"),
                dob(),
                Some("276098106222333")
            ),
            "Hund, Havaneser, Geburtsdatum: 01.01.2021, Chipnummer: 276098106222333",
        );
    }

    #[test]
    fn an_animal_without_a_chip_reads_as_before() {
        assert_eq!(
            patient_description(Some("Hund"), Some("Havaneser"), dob(), None),
            "Hund, Havaneser, Geburtsdatum: 01.01.2021",
        );
        // A column that exists but holds blanks must not print an empty label.
        assert_eq!(
            patient_description(Some("Katze"), None, None, Some("   ")),
            "Katze",
        );
    }

    #[test]
    fn a_chip_only_animal_still_reads_properly() {
        assert_eq!(
            patient_description(None, None, None, Some("276098106222333")),
            "Chipnummer: 276098106222333",
        );
    }

    /// Why the chip goes *after* the date and not next to the race: the heading is built by
    /// splitting this same string on the date and keeping the head. Anything before the date
    /// ends up in the heading of the Behandlungsbericht, where the chip has no business.
    #[test]
    fn the_heading_leaves_the_chip_out() {
        let description = patient_description(
            Some("Hund"),
            Some("Havaneser"),
            dob(),
            Some("276098106222333"),
        );
        let descriptions = std::collections::HashMap::from([(1, description)]);
        let heading = treatment_heading(&[(1, "Eddie".to_owned())], &descriptions, "03.05.2026");

        assert_eq!(
            heading,
            "Behandlung/Konsultation Eddie (Hund – Havaneser) am 03.05.2026"
        );
        assert!(
            !heading.contains("Chipnummer"),
            "the chip belongs on the position table only"
        );
    }

    fn dispensed_line() -> treatment_items::TreatmentItem {
        use crate::api::dispense::{Dispense, DispensePart, DispenseRule};
        let dec = |value: &str| Decimal::from_str_exact(value).unwrap_or_default();
        treatment_items::TreatmentItem {
            id: 1,
            treatment_id: 1,
            position: 1,
            kind: crate::domain::enums::TreatmentItemKind::DrugPackaging,
            drug_packaging_id: Some(7),
            service_id: None,
            patient_treatment_id: Some(1),
            name: "Amoxicillin 100".to_owned(),
            quantity: dec("150"),
            unit: Some(crate::domain::enums::DrugUnit::Ml),
            factor: None,
            got_number: None,
            got_analogous: false,
            price_net: dec("12.50"),
            unit_net: dec("12.50"),
            price_gross: dec("14.88"),
            vat_percent: dec("19"),
            km: None,
            km_multiplier: None,
            travel_expenses: false,
            redesignation: false,
            euthanasia: false,
            line_net: dec("25.00"),
            line_gross: dec("29.76"),
            dispense: Some(Dispense {
                rule: DispenseRule {
                    pack_size: dec("100"),
                    step: Some(dec("10")),
                    freely_divisible: false,
                    preset: dec("10"),
                },
                packs: Some(DispensePart {
                    quantity: dec("1"),
                    price_gross: dec("14.88"),
                    line_net: dec("12.50"),
                    line_gross: dec("14.88"),
                }),
                remainder: Some(DispensePart {
                    quantity: dec("50"),
                    price_gross: dec("0.298"),
                    line_net: dec("12.50"),
                    line_gross: dec("14.88"),
                }),
            }),
            lots: Vec::new(),
            created_at: chrono::Utc::now(),
        }
    }

    #[test]
    fn a_dispensed_line_prints_its_packs_and_its_teilmenge_as_two_rows() {
        let packagings = [PackagingDetail {
            id: 7,
            kind: PackagingKind::Original,
            approval_number: Some("402485.00.00".to_owned()),
            redesignated: false,
            consumable: false,
            not_a_medicine: false,
        }];
        let rows = invoice_rows(&dispensed_line(), &packagings, String::new(), "EUR");
        let printed: Vec<(&str, &str, &str, &str, &str)> = rows
            .iter()
            .map(|row| {
                (
                    row.name.as_str(),
                    row.detail.as_str(),
                    row.quantity.as_str(),
                    row.price.as_str(),
                    row.total.as_str(),
                )
            })
            .collect();
        assert_eq!(
            printed,
            vec![
                (
                    "Amoxicillin 100",
                    "1 Originalpackung à 100 ml, Zulassungsnr: 402485.00.00",
                    "1",
                    "14,88 €",
                    "14,88 €",
                ),
                (
                    "Amoxicillin 100",
                    "Teilmenge 50 ml, mit Anbruchaufschlag",
                    "50",
                    "0,298 €",
                    "14,88 €",
                ),
            ]
        );
        assert_eq!(rows[0].vat, "19 %");
    }

    #[test]
    fn whole_packs_alone_print_one_row_in_the_plural() {
        let mut line = dispensed_line();
        if let Some(dispense) = line.dispense.as_mut() {
            dispense.remainder = None;
            if let Some(packs) = dispense.packs.as_mut() {
                packs.quantity = Decimal::from(2);
            }
        }
        let rows = invoice_rows(&line, &[], String::new(), "EUR");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].detail, "2 Originalpackungen à 100 ml");
    }

    /// The unit agrees with its number (2026-12-16): one tablet is "Tablette", anything else
    /// "Tabletten" — in the pack row's "à 100 Tabletten" and in the Teilmenge row alike.
    #[test]
    fn units_are_singular_for_one_and_plural_otherwise() {
        let rows = |rest: &str| {
            let mut line = dispensed_line();
            line.unit = Some(crate::domain::enums::DrugUnit::Tablet);
            if let Some(dispense) = line.dispense.as_mut() {
                if let Some(packs) = dispense.packs.as_mut() {
                    packs.quantity = Decimal::from(2);
                }
                if let Some(remainder) = dispense.remainder.as_mut() {
                    remainder.quantity = Decimal::from_str_exact(rest).unwrap_or_default();
                }
            }
            invoice_rows(&line, &[], String::new(), "EUR")
                .into_iter()
                .map(|row| (row.detail, row.unit))
                .collect::<Vec<_>>()
        };
        let one = rows("1");
        assert_eq!(one[0].0, "2 Originalpackungen à 100 Tabletten");
        assert_eq!(
            one[1],
            (
                "Teilmenge 1 Tablette, mit Anbruchaufschlag".to_owned(),
                "Tablette".to_owned()
            )
        );
        let half = rows("1.5");
        assert_eq!(
            half[1],
            (
                "Teilmenge 1,5 Tabletten, mit Anbruchaufschlag".to_owned(),
                "Tabletten".to_owned()
            )
        );
    }

    /// A consumable "Ohne Bestand" is no Arzneimittel: it is counted in "Stück" — just the
    /// number for one set up as a single piece, with its content for a larger pack.
    #[test]
    fn a_consumable_is_counted_in_pieces() {
        let consumable = [PackagingDetail {
            id: 7,
            kind: PackagingKind::Original,
            approval_number: None,
            redesignated: false,
            consumable: true,
            not_a_medicine: true,
        }];
        let detail = |pack_size: i64, packs: i64| {
            let mut line = dispensed_line();
            if let Some(dispense) = line.dispense.as_mut() {
                dispense.remainder = None;
                dispense.rule.pack_size = Decimal::from(pack_size);
                if let Some(part) = dispense.packs.as_mut() {
                    part.quantity = Decimal::from(packs);
                }
            }
            line.unit = Some(if pack_size == 1 {
                crate::domain::enums::DrugUnit::Piece
            } else {
                crate::domain::enums::DrugUnit::Ml
            });
            invoice_rows(&line, &consumable, String::new(), "EUR")[0]
                .detail
                .clone()
        };
        // A syringe, set up as one piece: three of them.
        assert_eq!(detail(1, 3), "3 Stück");
        assert_eq!(detail(1, 1), "1 Stück");
        // A 500 ml bottle of disinfectant: two bottles.
        assert_eq!(detail(500, 2), "2 Stück à 500 ml");
    }

    /// A Teilmenge of a product that is no medicine is its share of the pack, not an AMPreisV
    /// Teilmenge: the row says nothing of an Anbruchaufschlag it does not carry.
    #[test]
    fn a_teilmenge_of_a_product_that_is_no_medicine_has_no_anbruchaufschlag() {
        let packagings = [PackagingDetail {
            id: 7,
            kind: PackagingKind::Original,
            approval_number: None,
            redesignated: false,
            consumable: false,
            not_a_medicine: true,
        }];
        let rows = invoice_rows(&dispensed_line(), &packagings, String::new(), "EUR");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].detail, "1 Originalpackung à 100 ml");
        assert_eq!(rows[1].detail, "Teilmenge 50 ml");
    }

    #[test]
    fn both_rows_of_a_dispensed_line_go_to_its_animal() {
        let packagings = [];
        let rows: Vec<(Option<i64>, InvoiceLine)> =
            invoice_rows(&dispensed_line(), &packagings, String::new(), "EUR")
                .into_iter()
                .map(|row| (Some(1), row))
                .collect();
        let names = std::collections::HashMap::from([(1, "Bello".to_owned())]);
        let groups = group_by_patient(
            &rows,
            &names,
            &std::collections::HashMap::new(),
            "15.11.2026",
        );
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].patient, "Bello");
        assert_eq!(
            groups[0].items.len(),
            2,
            "the pack row and the Teilmenge row"
        );
    }

    #[test]
    fn a_drug_used_outside_its_approval_is_marked_on_every_row() {
        let catalogue = |redesignated: bool| {
            [PackagingDetail {
                id: 7,
                kind: PackagingKind::Original,
                approval_number: None,
                redesignated,
                consumable: false,
                not_a_medicine: false,
            }]
        };
        let marks = |line: &treatment_items::TreatmentItem, packagings: &[PackagingDetail]| {
            invoice_rows(line, packagings, String::new(), "EUR")
                .iter()
                .map(|row| row.redesignation)
                .collect::<Vec<_>>()
        };

        // Neither the drug nor the position: plain.
        assert_eq!(
            marks(&dispensed_line(), &catalogue(false)),
            vec![false, false]
        );
        // A Humanpräparat, or a drug flagged "Umwidmung": both rows of the line.
        assert_eq!(marks(&dispensed_line(), &catalogue(true)), vec![true, true]);
        // Only this position ticked.
        let mut ticked = dispensed_line();
        ticked.redesignation = true;
        assert_eq!(marks(&ticked, &catalogue(false)), vec![true, true]);
        // A service is never one, whatever a packaging of the same id would say.
        let mut service = dispensed_line();
        service.drug_packaging_id = None;
        service.dispense = None;
        assert_eq!(marks(&service, &catalogue(true)), vec![false]);
    }

    #[test]
    fn the_account_holder_falls_back_to_the_practice_name() {
        assert_eq!(
            account_holder("Dr. Käthe Musterfrau", "Tierarztpraxis am Park"),
            "Dr. Käthe Musterfrau"
        );
        assert_eq!(
            account_holder("  ", "Tierarztpraxis am Park"),
            "Tierarztpraxis am Park"
        );
    }
}
