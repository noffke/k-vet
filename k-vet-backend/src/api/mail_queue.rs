//! The invoice mail queue (migration 0026): what is waiting to go out, and what failed.
//!
//! No request talks to a mail server. Releasing an invoice or "E-Mail senden" only puts the mail
//! here; `jobs::send_queued_mail` tries what is waiting every five minutes, keeps the error on
//! the row, retries for [`RETRY_HOURS`] after the first failure and stops at once when the mail
//! server refuses for good. The dashboard lists the failures, to retry or remove.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::PgConnection;
use utoipa::ToSchema;

use crate::AppState;
use crate::domain::enums::MailKind;
use crate::error::{AppError, AppResult};

/// How long a failing mail is retried, counted from its first failure.
pub const RETRY_HOURS: i32 = 6;

/// A mail waiting in the queue — or failing there.
#[derive(Debug, Serialize, ToSchema)]
pub struct QueuedEmail {
    pub id: i64,
    pub invoice_id: i64,
    /// The invoice, or the Storno of a cancelled one (2026-12-20).
    pub kind: MailKind,
    pub recipients: Vec<String>,
    pub queued_at: DateTime<Utc>,
    /// Not sent before this: now for "send now", a chosen hour for "send later".
    pub send_after: DateTime<Utc>,
    /// The email template it goes out with, by name; empty for a mail queued before templates
    /// could be chosen, which goes out with the first.
    pub template: Option<String>,
    /// The appointment's documents that go with the invoice PDF (2026-12-20), by attachment id.
    pub attachment_ids: Vec<i64>,
    /// The "Storniert" copy of the invoice this one replaces goes with it.
    pub with_replaced: bool,
    pub attempts: i32,
    pub last_attempt_at: Option<DateTime<Utc>>,
    /// The transport's own words for the last failure: the host it could not reach, or the
    /// mail server's reply ("permanent error (550): no such user"). Empty while nothing failed.
    pub last_error: Option<String>,
    /// The last failure was final — the mail server refused for good, or the mail could not be
    /// built — so it is not retried.
    pub refused: bool,
    /// Until when a failing mail is retried; empty while nothing failed.
    pub retry_until: Option<DateTime<Utc>>,
    /// No more attempts: refused, or still failing [`RETRY_HOURS`] after the first failure.
    pub gave_up_at: Option<DateTime<Utc>>,
}

/// What one queued mail is: where it goes, when, with which text, and which of the
/// appointment's documents go with the invoice PDF.
pub struct Outgoing<'a> {
    pub kind: MailKind,
    pub recipients: &'a [String],
    pub send_after: DateTime<Utc>,
    /// The invoice template by name; none for a Storno, which has one of its own.
    pub template: Option<&'a str>,
    /// Attachment ids, already checked to be the appointment's documents
    /// (`invoices::appointment_documents`).
    pub documents: &'a [i64],
    /// With the "Storniert" copy of the invoice this one replaces — an invoice mail only.
    pub with_replaced: bool,
}

/// Queues the invoice's mail, to go out with the first run at or after its `send_after`. A
/// mail already waiting for the invoice — scheduled, failing or given up — is replaced, with a
/// fresh start and its documents with it: there is only ever one per invoice.
pub async fn queue(
    connection: &mut PgConnection,
    invoice_id: i64,
    outgoing: Outgoing<'_>,
) -> AppResult<()> {
    let queue_id = sqlx::query_scalar!(
        "INSERT INTO mail_queue (invoice_id, recipients, send_after, template, kind,
                                 with_replaced)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (invoice_id) DO UPDATE
            SET recipients = EXCLUDED.recipients, send_after = EXCLUDED.send_after,
                template = EXCLUDED.template, kind = EXCLUDED.kind,
                with_replaced = EXCLUDED.with_replaced, queued_at = now(), attempts = 0,
                last_attempt_at = NULL, first_failure_at = NULL, last_error = NULL,
                refused = false, gave_up_at = NULL
         RETURNING id",
        invoice_id,
        outgoing.recipients,
        outgoing.send_after,
        outgoing.template,
        outgoing.kind as MailKind,
        outgoing.with_replaced,
    )
    .fetch_one(&mut *connection)
    .await?;
    sqlx::query!(
        "DELETE FROM mail_queue_document WHERE mail_queue_id = $1",
        queue_id
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        "INSERT INTO mail_queue_document (mail_queue_id, attachment_id)
         SELECT $1, document FROM unnest($2::bigint[]) AS document
         ON CONFLICT DO NOTHING",
        queue_id,
        outgoing.documents,
    )
    .execute(&mut *connection)
    .await?;
    Ok(())
}

/// The documents queued with a mail, by attachment id.
pub async fn documents(connection: &mut PgConnection, queue_id: i64) -> AppResult<Vec<i64>> {
    Ok(sqlx::query_scalar!(
        "SELECT attachment_id FROM mail_queue_document WHERE mail_queue_id = $1
         ORDER BY attachment_id",
        queue_id
    )
    .fetch_all(connection)
    .await?)
}

/// Drops the invoice's waiting mail: a cancelled invoice must not reach the customer, and one
/// handed over on paper does not need to arrive twice. A Storno mail is not an invoice mail and
/// stays.
pub async fn drop_for_invoice(connection: &mut PgConnection, invoice_id: i64) -> AppResult<()> {
    sqlx::query!(
        "DELETE FROM mail_queue WHERE invoice_id = $1 AND kind = 'invoice'",
        invoice_id
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// The invoice's queued mail, if one is waiting or failing.
pub async fn for_invoice(
    connection: &mut PgConnection,
    invoice_id: i64,
) -> AppResult<Option<QueuedEmail>> {
    Ok(for_invoices(connection, &[invoice_id]).await?.pop())
}

/// The queued mails of several invoices; each has one at most.
pub async fn for_invoices(
    connection: &mut PgConnection,
    invoice_ids: &[i64],
) -> AppResult<Vec<QueuedEmail>> {
    Ok(sqlx::query_as!(
        QueuedEmail,
        r#"SELECT id, invoice_id, kind AS "kind: MailKind", recipients, queued_at, send_after,
                  template,
                  ARRAY(SELECT attachment_id FROM mail_queue_document
                         WHERE mail_queue_id = mail_queue.id ORDER BY attachment_id)
                      AS "attachment_ids!",
                  with_replaced, attempts, last_attempt_at,
                  last_error, refused, gave_up_at,
                  first_failure_at + make_interval(hours => $2) AS retry_until
           FROM mail_queue WHERE invoice_id = ANY($1)"#,
        invoice_ids,
        RETRY_HOURS,
    )
    .fetch_all(connection)
    .await?)
}

/// Every mail that failed, given up or still being retried, the oldest failure first.
pub async fn failed(connection: &mut PgConnection) -> AppResult<Vec<QueuedEmail>> {
    Ok(sqlx::query_as!(
        QueuedEmail,
        r#"SELECT id, invoice_id, kind AS "kind: MailKind", recipients, queued_at, send_after,
                  template,
                  ARRAY(SELECT attachment_id FROM mail_queue_document
                         WHERE mail_queue_id = mail_queue.id ORDER BY attachment_id)
                      AS "attachment_ids!",
                  with_replaced, attempts, last_attempt_at,
                  last_error, refused, gave_up_at,
                  first_failure_at + make_interval(hours => $1) AS retry_until
           FROM mail_queue WHERE last_error IS NOT NULL
           ORDER BY first_failure_at, id"#,
        RETRY_HOURS,
    )
    .fetch_all(connection)
    .await?)
}

#[utoipa::path(
    post,
    operation_id = "retryQueuedMail",
    path = "/api/mail-queue/{id}/retry",
    tag = "invoices",
    params(("id" = i64, Path,)),
    responses((status = 200, body = QueuedEmail), (status = 404))
)]
/// Tries a failed mail again from the start, and now: the next run of the queue (within five
/// minutes) sends it, and a failure gets a fresh [`RETRY_HOURS`].
pub async fn retry(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> AppResult<Json<QueuedEmail>> {
    let mut connection = state.pool.acquire().await?;
    let invoice_id = sqlx::query_scalar!(
        "UPDATE mail_queue
            SET queued_at = now(), send_after = now(), attempts = 0, last_attempt_at = NULL,
                first_failure_at = NULL, last_error = NULL, refused = false, gave_up_at = NULL
          WHERE id = $1
         RETURNING invoice_id",
        id,
    )
    .fetch_optional(&mut *connection)
    .await?
    .ok_or(AppError::NotFound)?;
    for_invoice(&mut connection, invoice_id)
        .await?
        .map(Json)
        .ok_or(AppError::NotFound)
}

#[utoipa::path(
    delete,
    operation_id = "removeQueuedMail",
    path = "/api/mail-queue/{id}",
    tag = "invoices",
    params(("id" = i64, Path,)),
    responses((status = 204), (status = 404))
)]
/// Takes a mail out of the queue. The invoice stays released and unsent: printed and posted,
/// or emailed again, it moves on.
pub async fn remove(State(state): State<AppState>, Path(id): Path<i64>) -> AppResult<StatusCode> {
    let removed = sqlx::query!("DELETE FROM mail_queue WHERE id = $1", id)
        .execute(&state.pool)
        .await?;
    if removed.rows_affected() == 0 {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/mail-queue/{id}/retry", post(retry))
        .route("/mail-queue/{id}", delete(remove))
}
