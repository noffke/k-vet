//! The steps of an invoice.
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

use axum::Json;
use axum::extract::{Path, State};
use chrono::{DateTime, Local, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, Postgres, Transaction};
use utoipa::ToSchema;

use super::document::{attach_pdf, build_document};
use super::files::stamp_after_cancelling;
use super::{Invoice, load};
use crate::AppState;
use crate::api::mail_queue;
use crate::domain::enums::{InvoiceStatus, MailKind};
use crate::domain::invoice_number::{NumberPattern, allocate_number, validate_pattern};
use crate::domain::stock;
use crate::error::{AppError, AppResult};
use crate::mail::TemplateProblem;

/// Retries when a rendered number collides with a historical one (pattern flip-flop).
const NUMBER_ALLOCATION_ATTEMPTS: usize = 5;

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
pub(super) async fn ensure_billable(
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
pub(super) fn usable_template(state: &AppState, name: &str) -> AppResult<()> {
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
pub(super) async fn appointment_documents(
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
pub(super) fn clean_recipients(recipients: Vec<String>) -> Vec<String> {
    recipients
        .into_iter()
        .map(|email| email.trim().to_owned())
        .filter(|email| !email.is_empty())
        .collect()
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
