import * as Tabs from '@radix-ui/react-tabs'
import { Link, useNavigate, useSearch } from '@tanstack/react-router'
import { Plus } from 'lucide-react'
import { type ReactNode, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { getListAppointmentsQueryKey, listAppointments } from '@/api/generated/endpoints'
import type { Appointment, ListAppointmentsWhen } from '@/api/generated/model'
import { AddressNoteMark } from '@/components/AddressNote'
import { DataList, type DataListColumn } from '@/components/DataList'
import { LoadMore } from '@/components/LoadMore'
import { MapsLink } from '@/components/MapsLink'
import { PageHeader } from '@/components/PageHeader'
import {
  CalendarBadges,
  IncompleteBadge,
  InvoiceStateBadge,
  NotBilledBadge,
  PdfStaleBadge,
  RemindersBadge,
} from '@/components/RecordBadges'
import { Button } from '@/components/ui/button'
import { useOperatorConfig } from '@/lib/config'
import { formatDayHeading, todayIso } from '@/lib/format'
import { useLocaleFormat } from '@/lib/locale'
import { addressLine, type MapsAddress, visitDestination } from '@/lib/maps'
import { usePagedList } from '@/lib/paging'
import { scheduleOf } from '@/lib/schedule'
import { cn } from '@/lib/utils'
import { useNewAppointment } from './newAppointment'

/** The day after `iso` (`yyyy-MM-dd`), as an ISO date. */
function nextDay(iso: string): string {
  const [year = 0, month = 1, day = 1] = iso.split('-').map(Number)
  return new Date(Date.UTC(year, month - 1, day + 1)).toISOString().slice(0, 10)
}

/**
 * The practice's appointments, in two tabs: what is coming — from today on, earliest first,
 * under a heading per day, the undated drafts on top — and what was, newest first. One long
 * list of both had the next visit buried among the past ones.
 *
 * "New appointment" creates the record immediately and opens it — there is no create form to
 * abandon. It arrives empty; the detail page offers today's date and waits for a time, which is
 * what makes the appointment complete.
 */
export function AppointmentsPage() {
  const { t } = useTranslation()
  const { dateTime, time, locale } = useLocaleFormat()
  const navigate = useNavigate()
  const tab: ListAppointmentsWhen = useSearch({ from: '/app/appointments' }).when ?? 'upcoming'
  const upcoming = tab === 'upcoming'
  const [search, setSearch] = useState('')

  const params = { q: search || undefined, when: tab }
  const appointments = usePagedList(getListAppointmentsQueryKey(params), listAppointments, params)
  const newAppointment = useNewAppointment()
  const { default_country: defaultCountry } = useOperatorConfig()
  /** Where an upcoming visit goes — the customer's home — or null without street and town. */
  const destination = (row: Appointment): MapsAddress | null =>
    visitDestination(row.address, defaultCountry)

  const today = todayIso()
  const tomorrow = nextDay(today)
  // The days with something to bring get a link to their Packliste.
  const packingDays = new Set(
    appointments.rows
      .filter((row) => row.starts_at && row.reminder_count > 0)
      .map((row) => scheduleOf(row.starts_at as string).date),
  )
  /** "Heute · Di., 27.10.", "Morgen · …", "Fr., 30.10." — or the drafts' "Ohne Datum". */
  const dayOf = (row: Appointment): { key: string; label: ReactNode } => {
    if (!row.starts_at) return { key: 'undated', label: t('appointments.undated') }
    const day = scheduleOf(row.starts_at).date
    const heading = formatDayHeading(day, locale, today)
    const label =
      day === today
        ? `${t('appointments.today')} · ${heading}`
        : day === tomorrow
          ? `${t('appointments.tomorrow')} · ${heading}`
          : heading
    return {
      key: day,
      label: packingDays.has(day) ? (
        <span className="flex flex-wrap items-baseline justify-between gap-2">
          <span>{label}</span>
          <Link
            to="/packing-list"
            search={{ date: day }}
            className="text-xs font-medium text-rust underline-offset-2 hover:underline"
          >
            {t('reminders.packingListLink')}
          </Link>
        </span>
      ) : (
        label
      ),
    }
  }

  const columns: DataListColumn<Appointment>[] = [
    {
      id: 'starts_at',
      header: t('field.startsAt'),
      primary: true,
      // Under its day's heading the time is enough; the past list has no headings.
      cell: (row) => (upcoming ? time(row.starts_at) : dateTime(row.starts_at)) || '—',
    },
    // Whose visit and which animals: what the vet looks for in the list. The note is on the
    // appointment itself (and still found by the search).
    {
      id: 'customer',
      header: t('appointments.customer'),
      cell: (row) => row.customer_name || '—',
    },
    {
      id: 'patients',
      header: t('field.patients'),
      cell: (row) => row.patient_names.join(', ') || '—',
    },
  ]

  return (
    <div className="mx-auto max-w-5xl">
      <PageHeader
        eyebrow={t('app.practice')}
        title={t('appointments.title')}
        actions={
          <Button
            variant="accent"
            onClick={() => newAppointment.open()}
            disabled={newAppointment.pending}
          >
            <Plus className="size-4" />
            {t('appointments.new')}
          </Button>
        }
      />

      <Tabs.Root
        value={tab}
        onValueChange={(value) =>
          void navigate({
            to: '/appointments',
            search: value === 'past' ? { when: 'past' } : {},
            replace: true,
          })
        }
      >
        <div className="mt-4 flex flex-wrap items-end gap-3 border-b border-line">
          <Tabs.List aria-label={t('appointments.title')} className="flex gap-1">
            {(['upcoming', 'past'] as const).map((value) => (
              <Tabs.Trigger
                key={value}
                value={value}
                className={cn(
                  'flex min-h-11 items-center border-b-2 border-transparent px-3 text-sm font-medium text-ink-soft sm:min-h-9',
                  'hover:text-ink data-[state=active]:border-rust data-[state=active]:text-rust',
                )}
              >
                {t(value === 'upcoming' ? 'appointments.upcoming' : 'appointments.past')}
              </Tabs.Trigger>
            ))}
          </Tabs.List>
        </div>
        <Tabs.Content value={tab}>
          <input
            type="search"
            value={search}
            onChange={(event) => setSearch(event.target.value)}
            placeholder={t('list.searchPlaceholder')}
            className="mt-4 w-full rounded-control border border-line-strong bg-surface px-3 py-2 min-h-11 sm:min-h-9 sm:max-w-sm"
          />

          <DataList
            className="mt-4"
            data={appointments.rows}
            columns={columns}
            getRowId={(row) => String(row.id)}
            groupBy={upcoming ? dayOf : undefined}
            isLoading={appointments.isPending}
            error={appointments.isError ? t('list.error') : null}
            emptyMessage={t(upcoming ? 'appointments.noUpcoming' : 'appointments.noPast')}
            // What is coming is driven to: the address under each visit, and the route to it in
            // Google Maps — the Maps app on the phone. What was needs neither.
            rowSubline={
              upcoming
                ? (row) =>
                    row.address ? (
                      <span className="inline-flex flex-wrap items-center gap-x-1">
                        {addressLine(row.address)}
                        <AddressNoteMark note={row.address.note} />
                      </span>
                    ) : null
                : undefined
            }
            rowActions={
              upcoming
                ? (row) => {
                    const address = destination(row)
                    return address ? <MapsLink address={address}>{t('maps.route')}</MapsLink> : null
                  }
                : undefined
            }
            rowBadge={(row) => (
              <span className="inline-flex flex-wrap items-center gap-1">
                <IncompleteBadge missing={row.missing_fields} />
                <NotBilledBadge count={row.unbilled ? 1 : 0} />
                <PdfStaleBadge stale={row.pdf_stale} />
                <InvoiceStateBadge status={row.invoice_status} stale={row.pdf_stale} />
                <RemindersBadge count={row.reminder_count} short={row.short_reminders} />
                <CalendarBadges appointment={row} />
              </span>
            )}
            onRowClick={(row) =>
              void navigate({ to: '/appointments/$id', params: { id: String(row.id) } })
            }
          />
          <LoadMore list={appointments} />
        </Tabs.Content>
      </Tabs.Root>
    </div>
  )
}
