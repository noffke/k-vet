//! The invoice PDFs as they are downloaded, and the "Storniert" copy of a cancelled one.

use std::io::{Cursor, Write};

use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::Local;
use serde::Deserialize;
use sqlx::{Postgres, Transaction};
use utoipa::IntoParams;
use zip::CompressionMethod;
use zip::write::{SimpleFileOptions, ZipWriter};

use crate::AppState;
use crate::domain::enums::InvoiceStatus;
use crate::domain::files::BytesSource;
use crate::error::{AppError, AppResult};
use crate::pdf::{self};

/// Which PDF of an invoice.
#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct PdfQuery {
    /// A cancelled invoice is served stamped "Storniert", as the customer gets it; this asks
    /// for the PDF as it first went out.
    #[serde(default)]
    pub original: bool,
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
pub(super) async fn stamp_after_cancelling(state: &AppState, invoice_id: i64) {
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

/// Which waiting invoices the ZIP holds.
#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PendingPdfsQuery {
    /// Invoice ids, separated by commas; absent, every waiting one.
    pub ids: Option<String>,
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
