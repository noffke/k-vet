//! Scheduled maintenance (T076), and the mail queue.
//!
//! Three chores the practice should never have to think about:
//!   * the picker's usage weights, rebuilt nightly from what was actually billed
//!   * drafts that were opened by accident and never filled in, dropped after a day
//!   * uploaded files nothing points at any more, swept once a month
//!   * customers whose animals have all died, archived some days after the last death — only
//!     when `[customers] archive_after_death_days` says how many
//!
//! And every five minutes, the invoice mail that is waiting to go out (`api::mail_queue`).
//!
//! Each job is a plain async function so the tests can run it directly; `spawn` and
//! `spawn_mail_queue` are the only parts that deal with the clock.

use std::collections::HashSet;
use std::time::{Duration, SystemTime};

use chrono::{Datelike, Days, Local, NaiveTime, TimeDelta};
use sqlx::PgPool;
use tokio::task::JoinHandle;

use crate::AppState;
use crate::api::{attachments, invoices, mail_queue, price_quotes};
use crate::domain::enums::{InvoiceStatus, MailKind};
use crate::domain::files::AttachmentStore;
use crate::error::AppResult;

/// Nightly run time — after surgery hours, before the morning backup.
const NIGHTLY_HOUR: u32 = 3;
/// A draft the vet never typed into is abandoned after this long.
const DRAFT_MAX_AGE_HOURS: i64 = 24;
/// A file without a row may be an upload whose row is about to be written.
const STRAY_FILE_MIN_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// An upload nothing references is only swept once it is clearly not in flight.
const ORPHAN_MAX_AGE_DAYS: i64 = 30;
/// How often the mail queue is worked through.
const MAIL_QUEUE_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// What the draft cleanup removed, per table — logged so a surprise is traceable.
#[derive(Debug, Default, Clone, Copy)]
pub struct DraftCleanup {
    pub customers: u64,
    pub patients: u64,
    pub suppliers: u64,
    pub manufacturers: u64,
    pub drugs: u64,
    pub packagings: u64,
    pub services: u64,
    pub templates: u64,
    pub appointments: u64,
    pub quotes: u64,
}

impl DraftCleanup {
    pub fn total(&self) -> u64 {
        self.customers
            + self.patients
            + self.suppliers
            + self.manufacturers
            + self.drugs
            + self.packagings
            + self.services
            + self.templates
            + self.appointments
            + self.quotes
    }
}

/// Rebuilds the picker's usage weights from the billed lines. Returns the row count.
///
/// A full rebuild rather than incremental counting: it is a small table, and it self-heals
/// after imports, deletions and restored backups.
pub async fn refresh_picker_usage(pool: &PgPool) -> AppResult<u64> {
    let mut transaction = pool.begin().await?;

    sqlx::query!("DELETE FROM picker_usage")
        .execute(&mut *transaction)
        .await?;

    let inserted = sqlx::query!(
        "INSERT INTO picker_usage (kind, item_id, uses)
         SELECT 'drug_packaging'::treatment_item_kind, drug_packaging_id, count(*)
         FROM treatment_item WHERE drug_packaging_id IS NOT NULL
         GROUP BY drug_packaging_id
         UNION ALL
         SELECT 'service'::treatment_item_kind, service_id, count(*)
         FROM treatment_item WHERE service_id IS NOT NULL
         GROUP BY service_id",
    )
    .execute(&mut *transaction)
    .await?
    .rows_affected();

    transaction.commit().await?;
    Ok(inserted)
}

/// Deletes drafts that were opened, never filled in, and left behind — and only those:
/// every completeness field is still empty and nothing hangs off the row.
pub async fn cleanup_abandoned_drafts(pool: &PgPool) -> AppResult<DraftCleanup> {
    let cutoff = TimeDelta::try_hours(DRAFT_MAX_AGE_HOURS).unwrap_or_default();
    let cutoff = chrono::Utc::now() - cutoff;
    let mut removed = DraftCleanup::default();
    let mut transaction = pool.begin().await?;

    removed.patients = sqlx::query!(
        "DELETE FROM patient
         WHERE draft AND created_at < $1
           AND customer_id IS NULL AND name IS NULL AND sex IS NULL AND species IS NULL
           AND NOT EXISTS (SELECT 1 FROM patient_treatment WHERE patient_id = patient.id)
           AND NOT EXISTS (SELECT 1 FROM attachment WHERE patient_id = patient.id)",
        cutoff,
    )
    .execute(&mut *transaction)
    .await?
    .rows_affected();

    removed.customers = sqlx::query!(
        "DELETE FROM customer
         WHERE draft AND created_at < $1
           -- Made on the phone: a contact, however little it holds, is not an accident.
           AND dav_origin = 'kvet'
           AND salutation IS NULL AND first_name IS NULL AND last_name IS NULL
           AND home_street IS NULL AND home_zip IS NULL AND home_city IS NULL
           AND NOT EXISTS (SELECT 1 FROM patient WHERE customer_id = customer.id)
           AND NOT EXISTS (SELECT 1 FROM customer_email WHERE customer_id = customer.id)
           AND NOT EXISTS (SELECT 1 FROM price_quote WHERE customer_id = customer.id)
           AND NOT EXISTS (SELECT 1 FROM appointment WHERE customer_id = customer.id)
           AND NOT EXISTS (SELECT 1 FROM treatment WHERE customer_id = customer.id)",
        cutoff,
    )
    .execute(&mut *transaction)
    .await?
    .rows_affected();

    removed.packagings = sqlx::query!(
        "DELETE FROM drug_packaging
         WHERE draft AND created_at < $1
           AND unit IS NULL AND quantity IS NULL AND list_price_net IS NULL
           AND sales_price_net IS NULL AND supplier_id IS NULL
           AND NOT EXISTS (SELECT 1 FROM drug_stock_lot WHERE packaging_id = drug_packaging.id)
           AND NOT EXISTS (
                 SELECT 1 FROM treatment_item WHERE drug_packaging_id = drug_packaging.id)
           AND NOT EXISTS (
                 SELECT 1 FROM treatment_template_item
                 WHERE drug_packaging_id = drug_packaging.id)",
        cutoff,
    )
    .execute(&mut *transaction)
    .await?
    .rows_affected();

    removed.drugs = sqlx::query!(
        "DELETE FROM drug
         WHERE draft AND created_at < $1
           AND name IS NULL AND manufacturer_id IS NULL AND vat_percent IS NULL
           AND NOT EXISTS (SELECT 1 FROM drug_packaging WHERE drug_id = drug.id)",
        cutoff,
    )
    .execute(&mut *transaction)
    .await?
    .rows_affected();

    removed.suppliers = sqlx::query!(
        "DELETE FROM supplier
         WHERE draft AND created_at < $1 AND name IS NULL
           AND addr_street IS NULL AND addr_zip IS NULL AND addr_city IS NULL
           AND NOT EXISTS (SELECT 1 FROM drug_packaging WHERE supplier_id = supplier.id)",
        cutoff,
    )
    .execute(&mut *transaction)
    .await?
    .rows_affected();

    removed.manufacturers = sqlx::query!(
        "DELETE FROM manufacturer
         WHERE draft AND created_at < $1 AND name IS NULL
           AND addr_street IS NULL AND addr_zip IS NULL AND addr_city IS NULL
           AND NOT EXISTS (SELECT 1 FROM drug WHERE manufacturer_id = manufacturer.id)",
        cutoff,
    )
    .execute(&mut *transaction)
    .await?
    .rows_affected();

    removed.services = sqlx::query!(
        "DELETE FROM service
         WHERE draft AND created_at < $1
           AND name IS NULL AND vat_percent IS NULL AND net_price IS NULL
           AND got_number IS NULL
           AND NOT EXISTS (SELECT 1 FROM treatment_item WHERE service_id = service.id)
           AND NOT EXISTS (
                 SELECT 1 FROM treatment_template_item WHERE service_id = service.id)",
        cutoff,
    )
    .execute(&mut *transaction)
    .await?
    .rows_affected();

    removed.templates = sqlx::query!(
        "DELETE FROM treatment_template
         WHERE draft AND created_at < $1 AND name IS NULL
           AND NOT EXISTS (
                 SELECT 1 FROM treatment_template_item
                 WHERE template_id = treatment_template.id)",
        cutoff,
    )
    .execute(&mut *transaction)
    .await?
    .rows_affected();

    // An undated appointment is the vet's to-do list: she writes down a visit — a note, a
    // customer — and dates it a day or two later (2026-11-30). Only one where nothing at all was
    // entered is an accident and goes: no date, no note, no customer, nothing to bring, not
    // made on the phone, and its treatment (migration 0022) empty — no animal (and so no file,
    // which hangs on an animal's record), no line, no invoice. The delete takes the treatment
    // along.
    removed.appointments = sqlx::query!(
        "DELETE FROM appointment
         WHERE draft AND created_at < $1 AND starts_at IS NULL
           AND (note IS NULL OR btrim(note) = '')
           AND customer_id IS NULL
           AND calendar_origin = 'kvet'
           AND NOT EXISTS (SELECT 1 FROM appointment_reminder
                           WHERE appointment_reminder.appointment_id = appointment.id)
           AND NOT EXISTS (
                 SELECT 1 FROM treatment
                 WHERE treatment.appointment_id = appointment.id
                   AND (EXISTS (SELECT 1 FROM patient_treatment
                                WHERE patient_treatment.treatment_id = treatment.id)
                        OR EXISTS (SELECT 1 FROM treatment_item
                                   WHERE treatment_item.treatment_id = treatment.id)
                        OR EXISTS (SELECT 1 FROM invoice
                                   WHERE invoice.treatment_id = treatment.id)))",
        cutoff,
    )
    .execute(&mut *transaction)
    .await?
    .rows_affected();

    // An open quote — a call nobody attached to a customer — stays reachable for 28 days after
    // anyone last worked on it, not the one day of a draft nobody typed into: it holds a call's
    // work. A quote with a customer is never taken.
    let quote_cutoff = chrono::Utc::now()
        - TimeDelta::try_days(price_quotes::DRAFT_QUOTE_MAX_AGE_DAYS).unwrap_or_default();
    removed.quotes = sqlx::query!(
        "DELETE FROM price_quote WHERE draft AND updated_at < $1",
        quote_cutoff,
    )
    .execute(&mut *transaction)
    .await?
    .rows_affected();

    transaction.commit().await?;
    Ok(removed)
}

/// Removes attachments nothing points at any more, with their files. Returns the count.
///
/// Only `referenced` uploads can become orphans: patient and treatment files are deleted
/// with their owner by the foreign keys.
pub async fn sweep_orphan_attachments(pool: &PgPool, files: &AttachmentStore) -> AppResult<u64> {
    let cutoff = TimeDelta::try_days(ORPHAN_MAX_AGE_DAYS).unwrap_or_default();
    let cutoff = chrono::Utc::now() - cutoff;

    let orphans = sqlx::query!(
        "DELETE FROM attachment
         WHERE kind = 'referenced' AND created_at < $1
           AND patient_id IS NULL AND patient_treatment_id IS NULL
           AND NOT EXISTS (SELECT 1 FROM patient WHERE photo_attachment_id = attachment.id)
           AND NOT EXISTS (SELECT 1 FROM invoice WHERE pdf_attachment_id = attachment.id)
           AND NOT EXISTS (
                 SELECT 1 FROM invoice WHERE cancelled_pdf_attachment_id = attachment.id)
           AND NOT EXISTS (
                 SELECT 1 FROM global_settings WHERE logo_attachment_id = attachment.id)
         RETURNING sha256",
        cutoff,
    )
    .fetch_all(pool)
    .await?;

    let hashes: Vec<String> = orphans.iter().map(|orphan| orphan.sha256.clone()).collect();
    attachments::remove_unused_files(pool, files, &hashes).await?;

    Ok(orphans.len() as u64)
}

/// Removes stored files no attachment row points at. Returns the count. Every deletion takes its
/// files along, but the row goes first: a crash or a full disk in between left the file behind.
///
/// Never on a database without a single attachment: that is a new or a wrong one beside the
/// practice's files, not a practice that has deleted them all.
pub async fn sweep_stray_files(pool: &PgPool, files: &AttachmentStore) -> AppResult<u64> {
    let before = SystemTime::now()
        .checked_sub(STRAY_FILE_MIN_AGE)
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let stored = files.stored_before(before).await?;
    let known: HashSet<String> = sqlx::query_scalar!("SELECT DISTINCT sha256 FROM attachment")
        .fetch_all(pool)
        .await?
        .into_iter()
        .collect();
    if known.is_empty() {
        if !stored.is_empty() {
            tracing::warn!(
                files = stored.len(),
                "stored files but no attachment in the database — nothing swept"
            );
        }
        return Ok(0);
    }
    let strays: Vec<String> = stored
        .into_iter()
        .filter(|sha256| !known.contains(sha256))
        .collect();
    attachments::remove_unused_files(pool, files, &strays).await?;
    Ok(strays.len() as u64)
}

/// What a run of the mail queue did — logged, and what the tests read.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MailRun {
    pub sent: u64,
    /// Failed, and will be tried again.
    pub failed: u64,
    /// Failed for the last time: refused, or still failing six hours after the first failure.
    pub gave_up: u64,
    /// Waiting for an invoice that was cancelled meanwhile — dropped, never sent.
    pub dropped: u64,
}

/// Works through the mail queue once: every mail that is due and has not been given up, oldest
/// first. A mail scheduled for later is left alone until its time.
///
/// Each is tried in a transaction of its own that locks the queue row and the invoice, so a
/// resend, a retry, a removal or a cancel arriving meanwhile waits for the attempt rather than
/// racing it. A delivered mail leaves the queue, and its delivery is recorded on the invoice in
/// the same transaction. A failure stays on the row with the transport's own words; it is tried
/// again on the next run until [`mail_queue::RETRY_HOURS`] after the first failure — unless it
/// was a refusal, which is final at once.
pub async fn send_queued_mail(state: &AppState) -> AppResult<MailRun> {
    let waiting = sqlx::query_scalar!(
        "SELECT id FROM mail_queue
          WHERE gave_up_at IS NULL AND send_after <= now()
          ORDER BY send_after, queued_at, id"
    )
    .fetch_all(&state.pool)
    .await?;

    let mut run = MailRun::default();
    for id in waiting {
        // What goes wrong with one mail — a row the database refuses — is no reason for the
        // others to wait, now or on every later run.
        if let Err(error) = send_one(state, id, &mut run).await {
            tracing::error!(mail_id = id, %error, "an invoice mail could not be worked on");
            run.failed += 1;
        }
    }
    Ok(run)
}

/// One mail of the queue, in a transaction of its own.
async fn send_one(state: &AppState, id: i64, run: &mut MailRun) -> AppResult<()> {
    let mut transaction = state.pool.begin().await?;
    let row = sqlx::query!(
        r#"SELECT queue.invoice_id, queue.recipients, queue.template,
                  queue.kind AS "kind: MailKind", queue.with_replaced,
                  invoice.status AS "status: InvoiceStatus"
           FROM mail_queue queue
           JOIN invoice ON invoice.id = queue.invoice_id
           WHERE queue.id = $1 AND queue.gave_up_at IS NULL AND queue.send_after <= now()
           FOR UPDATE OF queue, invoice"#,
        id,
    )
    .fetch_optional(&mut *transaction)
    .await?;
    // Removed, given up or rescheduled since the list was read.
    let Some(row) = row else {
        return Ok(());
    };

    // An invoice mail of a cancelled invoice, or a Storno of one that is not: neither may
    // go out.
    if (row.status == InvoiceStatus::Cancelled) != (row.kind == MailKind::Cancellation) {
        // Cancelling drops the queued mail itself; this only guards against a row that
        // slipped past it.
        sqlx::query!("DELETE FROM mail_queue WHERE id = $1", id)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        run.dropped += 1;
        return Ok(());
    }

    let documents = mail_queue::documents(&mut transaction, id).await?;
    let delivered = invoices::deliver(
        state,
        &mut transaction,
        row.invoice_id,
        invoices::Delivery {
            kind: row.kind,
            recipients: &row.recipients,
            template: row.template.as_deref(),
            documents: &documents,
            with_replaced: row.with_replaced,
        },
    )
    .await?;
    match delivered {
        Ok(()) => {
            sqlx::query!("DELETE FROM mail_queue WHERE id = $1", id)
                .execute(&mut *transaction)
                .await?;
            run.sent += 1;
        }
        Err(failure) => {
            tracing::warn!(
                invoice_id = row.invoice_id,
                refused = failure.refused,
                error = %failure.detail,
                "an invoice mail did not go out"
            );
            // The right-hand side reads the row as it was, so `first_failure_at` here is
            // the earlier failure, if there was one.
            let gave_up = sqlx::query_scalar!(
                r#"UPDATE mail_queue
                      SET attempts = attempts + 1, last_attempt_at = now(),
                          last_error = $2, refused = $3,
                          first_failure_at = COALESCE(first_failure_at, now()),
                          gave_up_at = CASE
                              WHEN $3 OR first_failure_at <= now() - make_interval(hours => $4)
                              THEN now() END
                    WHERE id = $1
                   RETURNING gave_up_at IS NOT NULL AS "gave_up!""#,
                id,
                failure.detail,
                failure.refused,
                mail_queue::RETRY_HOURS,
            )
            .fetch_one(&mut *transaction)
            .await?;
            if gave_up {
                run.gave_up += 1;
            } else {
                run.failed += 1;
            }
        }
    }
    transaction.commit().await?;
    Ok(())
}

/// Works through the mail queue every five minutes, the first time right at start-up. A run
/// that fails logs and leaves the schedule intact.
///
/// Shutting down aborts the task, also in the middle of a send: the attempt's transaction rolls
/// back, so a mail the server had already taken would go out once more on the next start — the
/// price of never losing one.
pub fn spawn_mail_queue(state: AppState) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticks = tokio::time::interval(MAIL_QUEUE_INTERVAL);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            match send_queued_mail(&state).await {
                Ok(run) if run == MailRun::default() => tracing::debug!("no mail waiting"),
                Ok(run) => tracing::info!(?run, "mail queue worked through"),
                Err(error) => tracing::error!(%error, "working through the mail queue failed"),
            }
        }
    })
}

/// Archives every customer whose animals have all died, `days` after the last death
/// (2026-12-20); returns how many. Only complete customers with at least one animal, every animal
/// that is not a draft with a date of death; an animal archived alive keeps its customer. Each
/// death is acted on once (`customer.archived_for_death`): a customer the vet took out of the
/// archive again stays out until another animal dies. 0 days archives nobody.
pub async fn archive_bereaved_customers(pool: &PgPool, days: u32) -> AppResult<u64> {
    if days == 0 {
        return Ok(0);
    }
    let today = Local::now().date_naive();
    let Some(cutoff) = today.checked_sub_days(Days::new(u64::from(days))) else {
        return Ok(0);
    };
    let archived = sqlx::query!(
        "WITH last_death AS (
             SELECT customer_id, max(date_of_death) AS died
               FROM patient
              WHERE customer_id IS NOT NULL AND NOT draft
              GROUP BY customer_id
             HAVING bool_and(date_of_death IS NOT NULL)
         )
         UPDATE customer
            SET archived = true, archived_for_death = last_death.died
           FROM last_death
          WHERE customer.id = last_death.customer_id
            AND NOT customer.draft
            AND NOT customer.archived
            AND last_death.died <= $1
            AND customer.archived_for_death IS DISTINCT FROM last_death.died",
        cutoff,
    )
    .execute(pool)
    .await?
    .rows_affected();
    Ok(archived)
}

/// Runs the nightly chores at 03:00 local time, and the orphan sweep on the first of the
/// month. A failing job logs and leaves the schedule intact.
pub fn spawn(state: AppState) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let wait = until_next_run();
            tracing::info!(seconds = wait.as_secs(), "maintenance sleeping until 03:00");
            tokio::time::sleep(wait).await;

            match refresh_picker_usage(&state.pool).await {
                Ok(rows) => tracing::info!(rows, "picker usage refreshed"),
                Err(error) => tracing::error!(%error, "refreshing the picker usage failed"),
            }
            match cleanup_abandoned_drafts(&state.pool).await {
                Ok(removed) if removed.total() > 0 => {
                    tracing::info!(?removed, "abandoned drafts removed");
                }
                Ok(_) => tracing::debug!("no abandoned drafts"),
                Err(error) => tracing::error!(%error, "cleaning up drafts failed"),
            }

            if let Some(days) = state.config.customers.archive_delay() {
                match archive_bereaved_customers(&state.pool, days).await {
                    Ok(0) => tracing::debug!("no customer to archive"),
                    Ok(count) => tracing::info!(count, "customers whose animals all died archived"),
                    Err(error) => tracing::error!(%error, "archiving customers failed"),
                }
            }

            if Local::now().day() == 1 {
                match sweep_orphan_attachments(&state.pool, &state.files).await {
                    Ok(count) => tracing::info!(count, "orphaned attachments swept"),
                    Err(error) => tracing::error!(%error, "sweeping attachments failed"),
                }
                match sweep_stray_files(&state.pool, &state.files).await {
                    Ok(count) => tracing::info!(count, "files without an attachment swept"),
                    Err(error) => tracing::error!(%error, "sweeping stray files failed"),
                }
            }
        }
    })
}

/// Time until the next 03:00 local time, at least a minute away so a run at 03:00 sharp
/// cannot loop.
fn until_next_run() -> Duration {
    let now = Local::now();
    let today = NaiveTime::from_hms_opt(NIGHTLY_HOUR, 0, 0).unwrap_or_default();
    let mut next = now.with_time(today).earliest().unwrap_or(now);
    if next <= now + TimeDelta::try_minutes(1).unwrap_or_default() {
        next += TimeDelta::try_days(1).unwrap_or_default();
    }
    (next - now).to_std().unwrap_or(Duration::from_secs(60))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_run_is_always_in_the_future_and_within_a_day() {
        let wait = until_next_run();
        assert!(wait.as_secs() >= 60, "never fires twice in one night");
        assert!(
            wait.as_secs() <= 24 * 60 * 60,
            "at most one day out: {wait:?}"
        );
    }
}
