import {
  AlertTriangle,
  Archive,
  BriefcaseMedical,
  CalendarClock,
  CircleCheck,
  CircleDashed,
  EyeOff,
  FileCheck,
  FileWarning,
  MailWarning,
  PackageX,
  ReceiptText,
  Smartphone,
} from 'lucide-react'
import { useTranslation } from 'react-i18next'
import type { Appointment, Customer, InvoiceStatus, ShortReminder } from '@/api/generated/model'
import { useLocaleFormat } from '@/lib/locale'
import { cn, toCamelCase } from '@/lib/utils'

const badge =
  'inline-flex items-center gap-1 whitespace-nowrap rounded-full px-2 py-0.5 text-[0.6875rem] font-semibold'

/**
 * "Incomplete — missing: …" for draft records (FR-002). The server reports which
 * mandatory fields are still empty; the labels are translated here.
 */
export function IncompleteBadge({
  missing,
  className,
}: {
  missing: string[] | undefined
  className?: string
}) {
  const { t } = useTranslation()
  if (!missing || missing.length === 0) return null
  const fields = missing.map((field) => t(`field.${toCamelCase(field)}`, field)).join(', ')
  return (
    <span
      className={cn(badge, 'bg-rust-soft text-rust', className)}
      title={t('record.incompleteWithFields', { fields })}
    >
      <CircleDashed className="size-3" aria-hidden />
      {t('record.incomplete')}
    </span>
  )
}

/**
 * "Invoice data missing — …": the customer is a complete record, but an invoice for them would
 * go out without a first name or an address (issues.md 20). Deliberately separate from
 * {@link IncompleteBadge}: recording a customer and billing one ask for different sets, and the
 * database's completeness constraint stays the looser of the two.
 */
export function NotInvoiceableBadge({
  missing,
  className,
}: {
  missing: string[] | undefined
  className?: string
}) {
  const { t } = useTranslation()
  if (!missing || missing.length === 0) return null
  const fields = missing.map((field) => t(`field.${toCamelCase(field)}`, field)).join(', ')
  return (
    <span
      className={cn(badge, 'bg-blush/50 text-danger', className)}
      title={t('record.notInvoiceableWithFields', { fields })}
    >
      <FileWarning className="size-3" aria-hidden />
      {t('record.notInvoiceable')}
    </span>
  )
}

export function ArchivedBadge({ archived }: { archived: boolean | undefined }) {
  const { t } = useTranslation()
  if (!archived) return null
  return (
    <span className={cn(badge, 'bg-sunken text-ink-faint')}>
      <Archive className="size-3" aria-hidden />
      {t('record.archived')}
    </span>
  )
}

/**
 * Work that was done and billed to nobody — the first of the two ways money goes missing
 * (FR-036). Rust, like the other "unfinished" markers: it is a task, not a hazard.
 */
export function NotBilledBadge({ count }: { count: number | undefined }) {
  const { t } = useTranslation()
  if (!count) return null
  return (
    <span className={cn(badge, 'bg-rust-soft text-rust')}>
      <ReceiptText className="size-3" aria-hidden />
      {t('record.notBilled')}
    </span>
  )
}

/**
 * The second one: a released invoice the customer never got. Only `accepted` can be unsent —
 * sending is what moves an invoice on, and nothing reaches bookkeeping without it.
 */
export function NotSentBadge({ status }: { status: InvoiceStatus | undefined }) {
  const { t } = useTranslation()
  if (status !== 'accepted') return null
  return (
    <span className={cn(badge, 'bg-rust-soft text-rust')}>
      <MailWarning className="size-3" aria-hidden />
      {t('record.notSent')}
    </span>
  )
}

/**
 * Where a visit's invoice stands, once it is released (2026-12-15): outlined while it has not
 * gone out yet — its mail waiting or failed, or still to be posted — and solid once it has,
 * the visit done. Nothing while the PDF is out of date: `PdfStaleBadge` says what is wrong, and
 * "done" would contradict it.
 */
export function InvoiceStateBadge({
  status,
  stale,
}: {
  status: InvoiceStatus | null | undefined
  stale: boolean | undefined
}) {
  const { t } = useTranslation()
  if (stale) return null
  if (status === 'accepted') {
    return (
      <span
        className={cn(badge, 'border border-sage-deep/40 text-sage-deep')}
        title={t('record.releasedHint')}
      >
        <FileCheck className="size-3" aria-hidden />
        {t('record.released')}
      </span>
    )
  }
  if (status === 'sent' || status === 'submitted') {
    return (
      <span className={cn(badge, 'bg-sage-deep text-paper')} title={t('record.doneHint')}>
        <CircleCheck className="size-3" aria-hidden />
        {t('record.done')}
      </span>
    )
  }
  return null
}

/**
 * The invoice PDF no longer shows the treatment — its positions changed since it was made. In
 * the danger colour: what the customer holds and what is billed have come apart.
 */
export function PdfStaleBadge({ stale }: { stale: boolean | undefined }) {
  const { t } = useTranslation()
  if (!stale) return null
  return (
    <span className={cn(badge, 'bg-blush/50 text-danger')}>
      <FileWarning className="size-3" aria-hidden />
      {t('pdfStale.title')}
    </span>
  )
}

/** Drugs to bring to the visit that are not yet a position ("Mitbringen"). */
export function RemindersBadge({
  count,
  short = [],
}: {
  count: number | undefined
  /** Those the stock does not cover yet, counted with the visits before (2026-12-14). */
  short?: ShortReminder[] | undefined
}) {
  const { t } = useTranslation()
  const { quantity } = useLocaleFormat()
  if (!count) return null
  if (short.length === 0) {
    return (
      <span className={cn(badge, 'bg-sage/30 text-sage-deep')}>
        <BriefcaseMedical className="size-3" aria-hidden />
        {t('reminders.badge', { count })}
      </span>
    )
  }
  // Something to bring is not in stock (yet): fine to plan, but it has to be ordered — the chip
  // says so, and what is missing is its tooltip.
  const missing = t('reminders.badgeShort', {
    drugs: short
      .map((drug) => `${drug.name} ${quantity(drug.quantity)} ${drug.unit ?? ''}`.trim())
      .join(', '),
  })
  return (
    <span
      className={cn(badge, 'bg-danger/10 text-danger')}
      title={missing}
      role="img"
      aria-label={`${t('reminders.badge', { count })} · ${missing}`}
    >
      <PackageX className="size-3" aria-hidden />
      {t('reminders.badge', { count })}
    </span>
  )
}

/**
 * What the phone's calendar did to an appointment: made there and still without a customer,
 * or deleted there although kept here.
 */
export function CalendarBadges({ appointment }: { appointment: Appointment }) {
  const { t } = useTranslation()
  return (
    <>
      {appointment.from_phone && appointment.customer_id == null ? (
        <span className={cn(badge, 'bg-rust-soft text-rust')}>
          <CalendarClock className="size-3" aria-hidden />
          {t('calendar.badgeFromPhone')}
        </span>
      ) : null}
      {appointment.calendar_hidden ? (
        <span className={cn(badge, 'bg-sunken text-ink-soft')}>
          <EyeOff className="size-3" aria-hidden />
          {t('calendar.badgeHidden')}
        </span>
      ) : null}
    </>
  )
}

/**
 * A customer made as a contact on the phone and not yet completed here: the vet still owes it
 * a salutation, often an address. Gone once the record is complete, like "Aus Kalender".
 */
export function FromPhoneBadge({ customer }: { customer: Customer }) {
  const { t } = useTranslation()
  if (!customer.from_phone || !customer.draft) return null
  return (
    <span className={cn(badge, 'bg-rust-soft text-rust')} title={t('record.fromPhoneHint')}>
      <Smartphone className="size-3" aria-hidden />
      {t('record.fromPhone')}
    </span>
  )
}

/** List-view warning indicator: icon plus the remark as tooltip (FR-007). */
export function WarningIcon({ remark }: { remark: string | null | undefined }) {
  const { t } = useTranslation()
  if (!remark) return null
  return (
    <span
      role="img"
      className={cn(badge, 'bg-blush/50 text-danger')}
      title={remark}
      aria-label={`${t('record.warning')}: ${remark}`}
    >
      <AlertTriangle className="size-3" aria-hidden />
    </span>
  )
}
