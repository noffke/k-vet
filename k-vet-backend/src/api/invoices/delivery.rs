//! The invoice mail: asked for by a request, sent by the queue (`jobs::send_queued_mail`).

use axum::Json;
use axum::extract::{Path, State};
use chrono::{DateTime, NaiveDate, Utc};
use serde::Deserialize;
use sqlx::{Postgres, Transaction};
use utoipa::ToSchema;

use super::files::cancelled_pdf;
use super::lifecycle::{appointment_documents, clean_recipients, usable_template};
use super::{Invoice, invoice_total, load};
use crate::AppState;
use crate::api::mail_queue;
use crate::domain::enums::{InvoiceStatus, MailKind, Salutation};
use crate::error::{AppError, AppResult};
use crate::mail::{InvoiceMail, MailAttachment, MailFailure, OutgoingInvoice, greeting};
use crate::pdf::{date_de, money_de};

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

/// Why a mail did not go out: the mail itself, which is kept with its reason and shown, or the
/// database, which ends the attempt.
enum Undelivered {
    Mail(MailFailure),
    Database(AppError),
}

impl From<MailFailure> for Undelivered {
    fn from(failure: MailFailure) -> Self {
        Self::Mail(failure)
    }
}

impl From<AppError> for Undelivered {
    fn from(error: AppError) -> Self {
        Self::Database(error)
    }
}

impl From<sqlx::Error> for Undelivered {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error.into())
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
    match attempt(state, transaction, invoice_id, &delivery).await {
        Ok(()) => Ok(Ok(())),
        Err(Undelivered::Mail(failure)) => Ok(Err(failure)),
        Err(Undelivered::Database(error)) => Err(error),
    }
}

async fn attempt(
    state: &AppState,
    transaction: &mut Transaction<'_, Postgres>,
    invoice_id: i64,
    delivery: &Delivery<'_>,
) -> Result<(), Undelivered> {
    let letter = load_letter(state, transaction, invoice_id, delivery).await?;

    // The template chosen when the mail was queued, read now: gone or broken since, the mail
    // is refused with the reason rather than sent with another text. A Storno has its own.
    let rendered = match delivery.kind {
        MailKind::Invoice => state.mailer.render(&letter.context, delivery.template)?,
        MailKind::Cancellation => state.mailer.render_cancellation(&letter.context)?,
    };

    // The invoice as it went out — or, for a Storno, its "Storniert" copy.
    let number = &letter.context.invoice_number;
    let mut attachments = vec![match delivery.kind {
        MailKind::Invoice => invoice_attachment(state, letter.sha256.as_deref(), number).await?,
        MailKind::Cancellation => {
            stamped_attachment(state, transaction, invoice_id, number).await?
        }
    }];
    if let Some(old) = &letter.replaced {
        attachments.push(stamped_attachment(state, transaction, old.id, &old.number).await?);
    }
    let documents = document_attachments(state, transaction, delivery.documents).await?;
    let document_names: Vec<String> = documents.iter().map(|sent| sent.name.clone()).collect();
    attachments.extend(documents);

    let message = state
        .mailer
        .build_message(OutgoingInvoice {
            recipients: delivery.recipients,
            cc: &letter.cc,
            bcc: &letter.bcc,
            subject: &rendered.subject,
            body: &rendered.body,
            attachments,
        })
        .map_err(|_| {
            // The one thing `build_message` refuses is an address it cannot parse — the
            // customer's, or a CC/BCC from the settings; name them all, so the vet can find the
            // bad one.
            let addresses = [delivery.recipients, &letter.cc[..], &letter.bcc[..]].concat();
            MailFailure::refused(format!(
                "an address cannot be used: {}",
                addresses.join(", ")
            ))
        })?;
    state.mailer.send(message).await?;

    // A Storno is recorded on the cancelled invoice, as the "Storniert" copy that went with a
    // correction is on the one it corrects; neither moves an invoice on.
    let storno_of = match delivery.kind {
        MailKind::Cancellation => Some(invoice_id),
        MailKind::Invoice => letter.replaced.as_ref().map(|old| old.id),
    };
    if let Some(cancelled) = storno_of {
        sqlx::query!(
            "UPDATE invoice SET ts_cancellation_sent_email = now(), cancellation_sent_to = $2
              WHERE id = $1",
            cancelled,
            delivery.recipients,
        )
        .execute(&mut **transaction)
        .await?;
    }
    if delivery.kind == MailKind::Cancellation {
        return Ok(());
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
        delivery.recipients,
        &letter.cc,
        &letter.bcc,
        rendered.template,
        &document_names,
    )
    .execute(&mut **transaction)
    .await?;
    Ok(())
}

/// What the mail says and whom it is copied to, as the database has it now.
struct Letter {
    context: InvoiceMail,
    /// The invoice's PDF.
    sha256: Option<String>,
    cc: Vec<String>,
    bcc: Vec<String>,
    /// The invoice this one corrects, when its "Storniert" copy goes with the mail.
    replaced: Option<Replaced>,
}

struct Replaced {
    id: i64,
    number: String,
    date: NaiveDate,
}

async fn load_letter(
    state: &AppState,
    transaction: &mut Transaction<'_, Postgres>,
    invoice_id: i64,
    delivery: &Delivery<'_>,
) -> AppResult<Letter> {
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

    let replaced = match (
        delivery.kind,
        delivery.with_replaced,
        row.replaces_invoice_id,
    ) {
        (MailKind::Invoice, true, Some(old)) => {
            sqlx::query_as!(
                Replaced,
                "SELECT id, invoice_number AS number, invoice_date AS date
                   FROM invoice WHERE id = $1",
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
        invoice_number: row.invoice_number,
        invoice_date: date_de(row.invoice_date),
        invoice_total: money_de(total, &state.config.invoice.currency),
        practice_name: row.practice_name,
        patients: patients.into_iter().flatten().collect(),
        paid: row.paid,
        replaces_number: replaced
            .as_ref()
            .map(|old| old.number.clone())
            .unwrap_or_default(),
        replaces_date: replaced
            .as_ref()
            .map(|old| date_de(old.date))
            .unwrap_or_default(),
    };

    Ok(Letter {
        context,
        sha256: row.sha256,
        cc: row.cc_emails,
        bcc: row.bcc_emails,
        replaced,
    })
}

/// The invoice's PDF as a mail attachment.
async fn invoice_attachment(
    state: &AppState,
    sha256: Option<&str>,
    number: &str,
) -> Result<MailAttachment, MailFailure> {
    let sha256 = sha256.ok_or_else(|| MailFailure::refused("the invoice has no PDF to attach"))?;
    let bytes = tokio::fs::read(state.files.content_path(sha256))
        .await
        .map_err(|error| {
            MailFailure::refused(format!("the invoice PDF could not be read: {error}"))
        })?;
    Ok(MailAttachment {
        name: format!("Rechnung-{number}.pdf"),
        mime_type: "application/pdf".to_owned(),
        bytes,
    })
}

/// The appointment's documents chosen to go with the mail, read now: one gone from the disk is a
/// mail that cannot be built as asked, so it is refused with its name rather than sent without
/// it.
async fn document_attachments(
    state: &AppState,
    transaction: &mut Transaction<'_, Postgres>,
    documents: &[i64],
) -> Result<Vec<MailAttachment>, Undelivered> {
    let stored = sqlx::query!(
        "SELECT sha256, mime_type, orig_name FROM attachment
          WHERE id = ANY($1) ORDER BY orig_name, id",
        documents,
    )
    .fetch_all(&mut **transaction)
    .await?;
    let mut attachments = Vec::with_capacity(stored.len());
    for document in stored {
        let name = if document.orig_name.trim().is_empty() {
            "Dokument".to_owned()
        } else {
            document.orig_name
        };
        let bytes = tokio::fs::read(state.files.content_path(&document.sha256))
            .await
            .map_err(|error| {
                MailFailure::refused(format!("the document {name} could not be read: {error}"))
            })?;
        attachments.push(MailAttachment {
            name,
            mime_type: document.mime_type,
            bytes,
        });
    }
    Ok(attachments)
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
