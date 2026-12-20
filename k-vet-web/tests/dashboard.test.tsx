import { render, screen } from '@testing-library/react'
import type { ReactNode } from 'react'
import { beforeAll, describe, expect, it, vi } from 'vitest'
import type {
  Appointment,
  AtRisk,
  AtRiskEntry,
  Dashboard,
  QueuedEmail,
} from '@/api/generated/model'
import { DashboardPage } from '@/features/dashboard/DashboardPage'
import i18n from '@/lib/i18n'

const answer: { data: Dashboard | undefined; isPending: boolean } = {
  data: undefined,
  isPending: true,
}

const today: { data: Appointment[] } = { data: [] }

vi.mock('@/api/generated/endpoints', () => ({
  useGetDashboard: () => ({ ...answer, isError: false }),
  useListAppointments: () => ({ data: today.data, isSuccess: true }),
  // The operator's currency: absent, money is formatted with the German defaults.
  useGetConfig: () => ({ data: undefined }),
}))
// The header reads the router's history for its back link; the page under test is the grid.
vi.mock('@/components/PageHeader', () => ({
  PageHeader: ({ title }: { title: string }) => <h1>{title}</h1>,
}))
vi.mock('@tanstack/react-router', () => ({
  Link: ({ children, className }: { children: ReactNode; className?: string }) => (
    <a href="/" className={className}>
      {children}
    </a>
  ),
}))

const none: AtRisk = { count: 0, entries: [] }

function dashboard(changes: Partial<Dashboard> = {}): Dashboard {
  return {
    pending_invoice_count: 0,
    unbilled: none,
    unreleased: none,
    unsent: none,
    stale_pdfs: none,
    expiring_lots: [],
    low_stock: [],
    reminders_to_order: [],
    failed_mails: [],
    ...changes,
  }
}

function released(customer: string, email_queue: QueuedEmail | null): AtRiskEntry {
  return {
    treatment_id: customer.length,
    invoice_number: `2026-${customer.length}`,
    date: '2026-10-20',
    customer_name: customer,
    patients: ['Bello'],
    total_gross: '28.11',
    email_queue,
  }
}

function mail(changes: Partial<QueuedEmail>): QueuedEmail {
  return {
    id: 1,
    invoice_id: 1,
    kind: 'invoice',
    recipients: ['kundin@example.com'],
    queued_at: '2026-10-20T08:00:00Z',
    send_after: '2026-10-20T08:00:00Z',
    attachment_ids: [],
    with_replaced: false,
    attempts: 0,
    refused: false,
    ...changes,
  }
}

function show(data: Dashboard | undefined) {
  answer.data = data
  answer.isPending = data === undefined
  return render(<DashboardPage />)
}

/**
 * The dashboard shows what has something in it (issues.md): a section with nothing to do is
 * left out rather than shown with a "0", and with nothing anywhere the page says so once.
 */
describe('DashboardPage', () => {
  beforeAll(async () => {
    await i18n.changeLanguage('de-DE')
  })

  it('leaves out the sections with nothing in them', () => {
    show(
      dashboard({
        unsent: {
          count: 1,
          entries: [
            {
              treatment_id: 7,
              invoice_number: '2026-0007',
              date: '2026-10-20',
              customer_name: 'Erika Mustermann',
              patients: ['Bello'],
              total_gross: '28.11',
              email_queue: null,
            },
          ],
        },
      }),
    )
    expect(screen.getByRole('heading', { name: /Nicht versendet/ })).toBeInTheDocument()
    expect(screen.getByText('Erika Mustermann')).toBeInTheDocument()
    for (const empty of [
      /Nicht abgerechnet/,
      /Nicht freigegeben/,
      /PDF veraltet/,
      /Fehlgeschlagene E-Mails/,
      /Chargen/,
    ]) {
      expect(screen.queryByRole('heading', { name: empty })).not.toBeInTheDocument()
    }
    expect(screen.queryByText(/Rechnungen für die Buchhaltung/)).not.toBeInTheDocument()
    expect(screen.queryByText('Alles erledigt — nichts wartet.')).not.toBeInTheDocument()
  })

  // "freigegeben, aber nie beim Kunden angekommen" was untrue of a mail scheduled for later
  // (issues.md): each row says where its mail is instead, and a failed one says why.
  it('tells a scheduled, a failed and an unqueued mail apart, without the old explanation', () => {
    show(
      dashboard({
        unsent: {
          count: 3,
          entries: [
            released(
              'Gerda Gescheitert',
              mail({
                last_error: 'permanent error (550): no such user',
                refused: true,
                gave_up_at: '2026-10-20T08:05:00Z',
              }),
            ),
            released('Paula Plan', mail({ send_after: '2099-01-02T07:00:00Z' })),
            released('Otto Ohnemail', null),
          ],
        },
      }),
    )
    expect(
      screen.getByText('E-Mail-Versand abgebrochen: permanent error (550): no such user'),
    ).toBeInTheDocument()
    expect(screen.getByText(/^E-Mail geplant: 02\.01\.2099/)).toBeInTheDocument()
    expect(screen.getByText('Keine E-Mail geplant')).toBeInTheDocument()
    expect(screen.queryByText(/nie beim Kunden angekommen/)).not.toBeInTheDocument()
  })

  // What to reorder (issues.md): a drug below its Mindestbestand, with its stock and the minimum.
  it('lists the drugs below their minimum stock', () => {
    show(
      dashboard({
        low_stock: [
          {
            drug_id: 4,
            name: 'Carprofen 50',
            unit: 'tablet',
            in_stock: '20.00',
            min_stock: '200.00',
          },
        ],
      }),
    )
    expect(screen.getByRole('heading', { name: /Unter Mindestbestand/ })).toBeInTheDocument()
    expect(screen.getByText('Carprofen 50')).toBeInTheDocument()
    expect(screen.getByText('Bestand 20 Tabletten · mindestens 200 Tabletten')).toBeInTheDocument()
    expect(screen.queryByText('Alles erledigt — nichts wartet.')).not.toBeInTheDocument()
  })

  // What Mitbringen wants more of than the shelf holds (2026-12-14): to be ordered, from when.
  it('lists what to order for Mitbringen, and nothing while nothing is missing', () => {
    const { unmount } = show(
      dashboard({
        reminders_to_order: [
          {
            drug_id: 4,
            name: 'Purevax RCP',
            unit: 'dose',
            in_stock: '2.00',
            needed: '4.00',
            missing: '2.00',
            first_needed_at: '2026-12-16T11:00:00Z',
            visits: [
              {
                appointment_id: 30,
                starts_at: '2026-12-15T09:00:00Z',
                customer_name: 'Hans Huber',
                patient_names: ['Bello'],
                quantity: '2.00',
                short: false,
              },
              {
                appointment_id: 31,
                starts_at: '2026-12-16T11:00:00Z',
                customer_name: 'Erika Mustermann',
                patient_names: ['Mimi', 'Moritz'],
                quantity: '2.00',
                short: true,
              },
            ],
          },
        ],
      }),
    )
    expect(screen.getByRole('heading', { name: /Für Mitbringen bestellen/ })).toBeInTheDocument()
    expect(screen.getByText('Purevax RCP')).toBeInTheDocument()
    // What to order and by when stand out; the stock is the quieter line (2026-12-15).
    expect(screen.getByText('2 Dosen fehlen').parentElement).toHaveClass('font-semibold')
    expect(screen.getByText('zum 16.12.2026')).toBeInTheDocument()
    expect(screen.getByText('2 Dosen auf Lager, 4 Dosen gebraucht')).toBeInTheDocument()
    // Whom it is for: every visit wanting it, the one the shelf covers saying so.
    expect(
      screen.getByText('15.12.2026 · Hans Huber · Bello · 2 Dosen · gedeckt'),
    ).toBeInTheDocument()
    expect(
      screen.getByText('16.12.2026 · Erika Mustermann · Mimi, Moritz · 2 Dosen'),
    ).toBeInTheDocument()
    unmount()

    show(dashboard())
    expect(
      screen.queryByRole('heading', { name: /Für Mitbringen bestellen/ }),
    ).not.toBeInTheDocument()
  })

  it('says once that nothing is waiting', () => {
    show(dashboard())
    expect(screen.getByText('Alles erledigt — nichts wartet.')).toBeInTheDocument()
    // Not even "Heute": a day without appointments leaves its box out (2026-12-18).
    expect(screen.queryAllByRole('heading', { level: 2 })).toEqual([])
  })

  it('shows neither sections nor "all done" while it loads', () => {
    show(undefined)
    expect(screen.queryByText('Alles erledigt — nichts wartet.')).not.toBeInTheDocument()
    expect(screen.queryAllByRole('heading', { level: 2 })).toEqual([])
  })

  // Today's appointments, each a link to it, with the chips Termine shows; a day without any
  // has no box at all (2026-12-18).
  it("lists today's appointments, and leaves the box out on a day without any", () => {
    today.data = []
    const { unmount } = show(dashboard())
    expect(screen.queryByRole('heading', { name: /Heute/ })).not.toBeInTheDocument()
    unmount()
    today.data = [
      {
        id: 3,
        starts_at: '2026-11-18T08:30:00Z',
        note: null,
        draft: false,
        missing_fields: [],
        customer_id: 1,
        customer_name: 'Erika Mustermann',
        address: { street: 'Musterweg 5', zip: '12345', city: 'Musterstadt', country: 'DE' },
        patient_names: ['Bello'],
        treatment_id: 3,
        unbilled: true,
        pdf_stale: false,
        reminder_count: 0,
        short_reminders: [],
        from_phone: false,
        calendar_hidden: false,
        created_at: '2026-11-18T07:00:00Z',
        updated_at: '2026-11-18T07:00:00Z',
      } as Appointment,
    ]
    show(dashboard())
    expect(screen.getByRole('heading', { name: /Heute/ })).toBeInTheDocument()
    expect(screen.getByText('Erika Mustermann')).toBeInTheDocument()
    expect(screen.getByText('Musterweg 5, 12345 Musterstadt')).toBeInTheDocument()
    expect(screen.getByText('Nicht abgerechnet')).toBeInTheDocument()
    today.data = []
  })
})
