import { Link } from '@tanstack/react-router'
import {
  CalendarClock,
  CircleCheck,
  FileWarning,
  MailWarning,
  PackageMinus,
  ReceiptText,
  ShoppingCart,
  Stamp,
} from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { useGetDashboard } from '@/api/generated/endpoints'
import type { AtRisk, QueuedEmail } from '@/api/generated/model'
import { PageHeader } from '@/components/PageHeader'
import { FailedMailsCard } from '@/features/dashboard/FailedMailsCard'
import { TodayCard } from '@/features/dashboard/TodayCard'
import { useLocaleFormat } from '@/lib/locale'
import { isAhead, scheduleOf } from '@/lib/schedule'
import { cn } from '@/lib/utils'

/**
 * Landing page: what quietly piles up (FR-036). Three of the widgets track money that has not
 * arrived — work nobody billed, invoices nobody released, invoices that never reached the
 * customer — and every row is a link to the page where that case is settled.
 *
 * Only what has something in it is shown (issues.md): an empty section is no news, and a page
 * of "0"s hides the one that is not. With nothing at all, it says so once.
 */
export function DashboardPage() {
  const { t } = useTranslation()
  const { date, quantity } = useLocaleFormat()
  const dashboard = useGetDashboard()

  const data = dashboard.data
  const pendingCount = data?.pending_invoice_count ?? 0
  const lots = data?.expiring_lots ?? []
  const lowStock = data?.low_stock ?? []
  const toOrder = data?.reminders_to_order ?? []
  const nothing =
    data !== undefined &&
    data.failed_mails.length === 0 &&
    data.stale_pdfs.count === 0 &&
    data.unbilled.count === 0 &&
    data.unreleased.count === 0 &&
    data.unsent.count === 0 &&
    pendingCount === 0 &&
    lots.length === 0 &&
    lowStock.length === 0 &&
    toOrder.length === 0

  return (
    <div className="mx-auto max-w-5xl">
      <PageHeader eyebrow={t('app.practice')} title={t('dashboard.title')} />

      {/* One grid for every tile, the day ahead first — where to go, and what of it is still to
          bill — at the width of the others (2026-12-15), not across the whole page. One explicit
          column on a phone (`minmax(0, 1fr)`): an implicit one grows to its widest card, and a
          long line in one pushed the whole page sideways. */}
      <div className="mt-5 grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-3">
        {/* As wide as the expiring lots: a day's addresses need the room (2026-12-15). */}
        <TodayCard className="sm:col-span-2" />
        {nothing ? (
          <p className="flex items-center gap-2 self-start rounded-card border border-line bg-surface p-4 text-sm text-ink-soft">
            <CircleCheck className="size-4 shrink-0 text-sage-deep" aria-hidden />
            {t('dashboard.allDone')}
          </p>
        ) : null}
        {data && !nothing ? (
          <>
            {/* First: an invoice mail that failed needs a decision, and nothing else would say so. */}
            <FailedMailsCard mails={data.failed_mails} />
            {/* Then an invoice whose PDF no longer shows what it bills: it must be updated before
              it goes out. */}
            <AtRiskCard
              icon={<FileWarning className="size-3.5" />}
              title={t('dashboard.stalePdfs')}
              hint={t('dashboard.stalePdfsHint')}
              data={data.stale_pdfs}
            />
            {/* In the order the money moves: worked, billed, sent. */}
            <AtRiskCard
              icon={<ReceiptText className="size-3.5" />}
              title={t('dashboard.unbilled')}
              hint={t('dashboard.unbilledHint')}
              data={data.unbilled}
            />
            <AtRiskCard
              icon={<Stamp className="size-3.5" />}
              title={t('dashboard.unreleased')}
              hint={t('dashboard.unreleasedHint')}
              data={data.unreleased}
            />
            {/* No explanation here: "never reached the customer" was untrue of a mail merely
              scheduled for later. Each row says where its mail is instead. */}
            <AtRiskCard
              icon={<MailWarning className="size-3.5" />}
              title={t('dashboard.unsent')}
              data={data.unsent}
              mailState
            />

            {pendingCount > 0 ? (
              <Link
                to="/invoices"
                className="rounded-card border border-line bg-cream-soft p-4 hover:border-rust/40"
              >
                <span className="eyebrow flex items-center gap-1.5">
                  <ReceiptText className="size-3.5" />
                  {t('dashboard.pendingInvoices')}
                </span>
                <span className="numeric mt-1 block text-4xl font-bold text-rust">
                  {pendingCount}
                </span>
                <span className="mt-1 block text-sm text-ink-soft">
                  {t('dashboard.pendingInvoicesHint')}
                </span>
              </Link>
            ) : null}

            {/* What to reorder: drugs below their Mindestbestand, the furthest below first. */}
            {lowStock.length > 0 ? (
              <section className="rounded-card border border-line bg-surface p-4">
                <h2 className="eyebrow flex items-center gap-1.5">
                  <PackageMinus className="size-3.5" />
                  {t('dashboard.lowStock')}
                  <span className="numeric ml-auto rounded-full bg-rust-soft px-2 py-0.5 text-xs font-bold text-rust">
                    {lowStock.length}
                  </span>
                </h2>
                <ul className="mt-1 flex flex-col divide-y divide-line">
                  {lowStock.map((drug) => (
                    <li key={drug.drug_id}>
                      <Link
                        to="/pharmacy/$id"
                        params={{ id: String(drug.drug_id) }}
                        className="block py-2 hover:text-rust"
                      >
                        <span className="block truncate text-sm text-ink">{drug.name}</span>
                        <span className="numeric block text-xs text-ink-faint">
                          {t('dashboard.lowStockRow', {
                            stock: `${quantity(drug.in_stock)} ${drug.unit ?? ''}`.trim(),
                            min: `${quantity(drug.min_stock)} ${drug.unit ?? ''}`.trim(),
                          })}
                        </span>
                      </Link>
                    </li>
                  ))}
                </ul>
              </section>
            ) : null}
            {/* What Mitbringen wants more of than the shelf holds (2026-12-14), the most urgent
              first — gone once a Wareneingang covers it. */}
            {toOrder.length > 0 ? (
              <section className="rounded-card border border-line bg-surface p-4">
                <h2 className="eyebrow flex items-center gap-1.5">
                  <ShoppingCart className="size-3.5" />
                  {t('dashboard.toOrder')}
                  <span className="numeric ml-auto rounded-full bg-rust-soft px-2 py-0.5 text-xs font-bold text-rust">
                    {toOrder.length}
                  </span>
                </h2>
                <ul className="mt-1 flex flex-col divide-y divide-line">
                  {toOrder.map((drug) => {
                    const unit = drug.unit ?? ''
                    const amount = (value: string) => `${quantity(value)} ${unit}`.trim()
                    return (
                      <li key={drug.drug_id} className="py-2">
                        <Link
                          to="/pharmacy/$id"
                          params={{ id: String(drug.drug_id) }}
                          className="block hover:text-rust"
                        >
                          <span className="block truncate text-sm text-ink">{drug.name}</span>
                          {/* What to order and by when, before anything else (2026-12-15): the
                            whole shortfall, and the nearest visit it is for. */}
                          <span className="numeric mt-0.5 flex flex-wrap gap-x-2 text-sm font-semibold text-rust">
                            <span>
                              {t('dashboard.toOrderMissing', { missing: amount(drug.missing) })}
                            </span>
                            <span>
                              {drug.first_needed_at
                                ? t('dashboard.toOrderFrom', {
                                    date: date(scheduleOf(drug.first_needed_at).date),
                                  })
                                : t('dashboard.toOrderUndated')}
                            </span>
                          </span>
                          <span className="numeric block text-xs text-ink-faint">
                            {t('dashboard.toOrderStock', {
                              stock: amount(drug.in_stock),
                              needed: amount(drug.needed),
                            })}
                          </span>
                        </Link>
                        {/* Whom it is for — every coming visit that wants it, as the stock is
                          counted; those the shelf still covers say so. */}
                        <ul className="mt-1 flex flex-col gap-0.5 border-l-2 border-line pl-2">
                          {drug.visits.map((visit) => {
                            const who = [visit.customer_name, visit.patient_names.join(', ')]
                              .filter(Boolean)
                              .join(' · ')
                            return (
                              <li key={visit.appointment_id}>
                                <Link
                                  to="/appointments/$id"
                                  params={{ id: String(visit.appointment_id) }}
                                  className={cn(
                                    'block text-xs [overflow-wrap:anywhere] hover:text-rust',
                                    visit.short ? 'text-ink-soft' : 'text-ink-faint',
                                  )}
                                >
                                  {[
                                    visit.starts_at
                                      ? date(scheduleOf(visit.starts_at).date)
                                      : t('appointments.undated'),
                                    who,
                                    amount(visit.quantity),
                                    visit.short ? null : t('dashboard.toOrderCovered'),
                                  ]
                                    .filter(Boolean)
                                    .join(' · ')}
                                </Link>
                              </li>
                            )
                          })}
                        </ul>
                      </li>
                    )
                  })}
                </ul>
              </section>
            ) : null}
            {lots.length > 0 ? (
              <section className="rounded-card border border-line bg-surface p-4 sm:col-span-2">
                <h2 className="eyebrow flex items-center gap-1.5">
                  <CalendarClock className="size-3.5" />
                  {t('dashboard.expiringLots')}
                </h2>
                <ul className="mt-2 flex flex-col divide-y divide-line">
                  {lots.map((lot) => (
                    <li key={lot.lot_id}>
                      <Link
                        to="/lots/$id"
                        params={{ id: String(lot.lot_id) }}
                        className="flex items-baseline justify-between gap-3 py-2 hover:text-rust"
                      >
                        <span className="min-w-0">
                          <span className="block truncate text-sm text-ink">{lot.drug_name}</span>
                          {/* What is left comes first — that is what decides whether the expiry
                            matters — and the batch number says what it is. */}
                          <span className="numeric block text-xs text-ink-faint">
                            {quantity(lot.remaining)} {lot.unit ?? ''}
                            {lot.batch_number
                              ? ` · ${t('pharmacy.batchShort')} ${lot.batch_number}`
                              : ''}
                          </span>
                        </span>
                        <span className="numeric shrink-0 text-sm text-ink-soft">
                          {date(lot.expiration_date)}
                        </span>
                      </Link>
                    </li>
                  ))}
                </ul>
              </section>
            ) : null}
          </>
        ) : null}
      </div>

      {dashboard.isError ? (
        <p className="mt-5 text-sm text-danger" role="alert">
          {t('list.error')}
        </p>
      ) : null}
      {dashboard.isPending ? (
        <p className="mt-5 text-sm text-ink-faint">{t('list.loading')}</p>
      ) : null}
    </div>
  )
}

/**
 * One case of money that has not arrived: the oldest few, and how many there are in all.
 * Nothing when there is no case — the page leaves out what has nothing in it.
 */
function AtRiskCard({
  icon,
  title,
  hint,
  data,
  mailState = false,
}: {
  icon: React.ReactNode
  title: string
  hint?: string
  data: AtRisk
  /** Released invoices: each row says where its mail is, and a failed one stands out. */
  mailState?: boolean
}) {
  const { t } = useTranslation()
  const { date, money } = useLocaleFormat()
  const entries = data.entries
  const count = data.count
  if (count === 0) return null

  return (
    <section className="rounded-card border border-line bg-surface p-4">
      <h2 className="eyebrow flex items-center gap-1.5">
        {icon}
        {title}
        <span className="numeric ml-auto rounded-full bg-rust-soft px-2 py-0.5 text-xs font-bold text-rust">
          {count}
        </span>
      </h2>

      {hint ? <p className="mt-1 text-xs text-ink-faint">{hint}</p> : null}
      <ul className="mt-1 flex flex-col divide-y divide-line">
        {entries.map((entry) => (
          <li
            key={`${entry.treatment_id}-${entry.invoice_number ?? ''}`}
            // A mail that really failed is set apart from those merely waiting.
            className={cn(
              mailState &&
                entry.email_queue?.last_error &&
                '-mx-2 rounded-control bg-blush/40 px-2',
            )}
          >
            <Link
              to="/treatments/$id"
              params={{ id: String(entry.treatment_id) }}
              className="flex items-baseline justify-between gap-3 py-2 hover:text-rust"
            >
              <span className="min-w-0">
                <span className="block truncate text-sm text-ink">{entry.customer_name}</span>
                <span className="block truncate text-xs text-ink-faint">
                  {entry.patients.join(', ')}
                  {entry.date ? ` · ${date(entry.date)}` : ''}
                </span>
                {mailState ? <MailState mail={entry.email_queue} /> : null}
              </span>
              <span className="numeric shrink-0 text-sm font-semibold text-ink-soft">
                {money(entry.total_gross)}
              </span>
            </Link>
          </li>
        ))}
      </ul>
      {count > entries.length ? (
        <p className="mt-2 text-xs text-ink-faint">
          {t('dashboard.andMore', { count: count - entries.length })}
        </p>
      ) : null}
    </section>
  )
}

/**
 * Where a released invoice's mail is: scheduled for later ("Später versenden"), about to go
 * with the queue's next run, failed — still being retried or given up, with the error — or not
 * queued at all. The same states the appointment's invoice panel tells apart.
 */
function MailState({ mail }: { mail: QueuedEmail | null | undefined }) {
  const { t } = useTranslation()
  const { dateTime } = useLocaleFormat()
  if (!mail) {
    return <span className="block text-xs text-ink-soft">{t('dashboard.noMailQueued')}</span>
  }
  if (!mail.last_error) {
    // Wrapped rather than cut: where the mail is, is the point of the line.
    return (
      <span className="block text-xs text-ink-soft">
        {isAhead(mail.send_after)
          ? t('invoices.mailScheduled', { time: dateTime(mail.send_after) })
          : t('invoices.queued')}
      </span>
    )
  }
  const stopped = mail.refused || mail.gave_up_at
  return (
    <span className="block text-xs font-semibold break-words text-danger">
      {stopped
        ? t('invoices.queueStopped', { error: mail.last_error })
        : t('invoices.queueFailing', {
            error: mail.last_error,
            time: mail.retry_until ? dateTime(mail.retry_until) : '',
          })}
    </span>
  )
}
