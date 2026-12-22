import { Link } from '@tanstack/react-router'
import { Plus } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { getListAppointmentsQueryKey, listAppointments } from '@/api/generated/endpoints'
import { LoadMore } from '@/components/LoadMore'
import {
  CalendarBadges,
  IncompleteBadge,
  InvoiceStateBadge,
  NotBilledBadge,
  PdfStaleBadge,
} from '@/components/RecordBadges'
import { Button } from '@/components/ui/button'
import { useLocaleFormat } from '@/lib/locale'
import { usePagedList } from '@/lib/paging'
import { useNewAppointment } from '../appointments/newAppointment'

/**
 * Every appointment of this customer, newest first (issues.md) — what the vet reads before a
 * visit, and the way into one from the customer rather than from the day list.
 */
export function CustomerAppointments({
  customerId,
  canCreate,
}: {
  customerId: number
  /** An incomplete or archived customer gets no new visit. */
  canCreate: boolean
}) {
  const { t } = useTranslation()
  const { dateTime } = useLocaleFormat()
  const params = { customer_id: customerId }
  const appointments = usePagedList(getListAppointmentsQueryKey(params), listAppointments, params)
  const newAppointment = useNewAppointment()

  return (
    <section className="mt-6">
      <div className="flex items-center justify-between gap-3">
        <h2 className="text-base">{t('appointments.title')}</h2>
        {/* The customer's visit; their only animal comes along, with more the vet picks. */}
        <Button
          variant="accent"
          size="small"
          disabled={!canCreate || newAppointment.pending}
          onClick={() => newAppointment.open({ customerId })}
        >
          <Plus className="size-4" />
          {t('appointments.new')}
        </Button>
      </div>
      <ul className="mt-2 flex flex-col gap-2">
        {appointments.rows.map((appointment) => (
          <li key={appointment.id}>
            <Link
              to="/appointments/$id"
              params={{ id: String(appointment.id) }}
              className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1 rounded-card border border-line bg-surface px-3 py-2 hover:bg-cream-soft"
            >
              <span className="numeric text-sm font-medium text-ink">
                {appointment.starts_at ? dateTime(appointment.starts_at) : '—'}
              </span>
              <span className="min-w-0 flex-1 truncate text-sm text-ink-soft">
                {appointment.patient_names.join(', ')}
              </span>
              <span className="inline-flex flex-wrap items-center gap-1">
                <IncompleteBadge missing={appointment.missing_fields} />
                <NotBilledBadge count={appointment.unbilled ? 1 : 0} />
                <PdfStaleBadge stale={appointment.pdf_stale} />
                <InvoiceStateBadge
                  status={appointment.invoice_status}
                  stale={appointment.pdf_stale}
                />
                <CalendarBadges appointment={appointment} />
              </span>
            </Link>
          </li>
        ))}
        {appointments.isError ? (
          <li className="px-1 text-sm text-danger" role="alert">
            {t('list.error')}
          </li>
        ) : !appointments.isPending && appointments.rows.length === 0 ? (
          <li className="rounded-card border border-dashed border-line-strong px-4 py-6 text-center text-sm text-ink-faint">
            {t('list.empty')}
          </li>
        ) : null}
      </ul>
      <LoadMore list={appointments} />
    </section>
  )
}
