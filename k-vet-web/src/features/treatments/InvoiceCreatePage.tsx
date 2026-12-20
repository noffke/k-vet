import { useQueryClient } from '@tanstack/react-query'
import { useParams } from '@tanstack/react-router'
import { ReceiptText } from 'lucide-react'
import { useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { ApiError } from '@/api/fetcher'
import {
  getInvoicePdfUrl,
  useCreateInvoice,
  useGetCustomer,
  useGetInvoice,
  useGetTreatment,
  useListTreatmentItems,
} from '@/api/generated/endpoints'
import { BackLink } from '@/components/BackLink'
import { NoteField } from '@/components/NoteField'
import { PageHeader } from '@/components/PageHeader'
import { Button } from '@/components/ui/button'
import { Dialog } from '@/components/ui/dialog'
import { CheckboxField } from '@/components/ui/field'
import { linesWithoutKm } from '@/features/treatments/travelKm'
import { useLocaleFormat } from '@/lib/locale'
import { useGoBack } from '@/lib/trail'
import { toCamelCase } from '@/lib/utils'

/**
 * Creating the invoice for a treatment, or making it again after the lines changed.
 *
 * Updating an accepted invoice cancels it and burns its number, so that warning belongs on
 * the screen where the decision is taken.
 */
export function InvoiceCreatePage() {
  const { t } = useTranslation()
  const { id } = useParams({ from: '/app/treatments/$id/invoice' })
  const treatmentId = Number(id)
  const client = useQueryClient()
  const { money } = useLocaleFormat()

  const treatment = useGetTreatment(treatmentId)
  const items = useListTreatmentItems(treatmentId)
  const invoiceId = treatment.data?.invoice?.id
  const invoice = useGetInvoice(invoiceId ?? 0, { query: { enabled: Boolean(invoiceId) } })
  // Only to warn about gaps in the address the invoice would print — creating one is never
  // blocked on it (issues.md 20).
  const customerId = treatment.data?.customer_id
  const customer = useGetCustomer(customerId ?? 0, {
    query: { enabled: Boolean(customerId) },
  })

  const [includesFinding, setIncludesFinding] = useState<boolean | null>(null)
  const [paid, setPaid] = useState<boolean | null>(null)
  const [note, setNote] = useState<string | null>(null)
  const [confirmIncomplete, setConfirmIncomplete] = useState(false)
  // Opened empty on the click and pointed at the PDF when it exists: a tab opened from an
  // awaited mutation is a popup, and every browser blocks that.
  const pdfTab = useRef<Window | null>(null)

  // Back where the vet came from — the appointment with its animal's tab — on success and on
  // cancel alike, rather than piling another entry onto the history.
  const back = useGoBack({ to: '/treatments/$id', params: { id: String(treatmentId) } })
  const createInvoice = useCreateInvoice({
    mutation: {
      onSuccess: async (created) => {
        if (pdfTab.current && !pdfTab.current.closed) {
          pdfTab.current.location.href = getInvoicePdfUrl(created.id)
        }
        pdfTab.current = null
        // A new or updated invoice reaches past this treatment: the lists' and the dashboard's
        // "not billed", "not released" and "PDF out of date".
        await client.invalidateQueries()
        await back()
      },
      onError: () => {
        pdfTab.current?.close()
        pdfTab.current = null
      },
    },
  })

  if (treatment.isPending) return <p className="text-sm text-ink-faint">{t('list.loading')}</p>
  if (!treatment.data) return <p className="text-sm text-danger">{t('error.notFound')}</p>
  const record = treatment.data
  const status = record.invoice?.status
  const isAccepted = status === 'accepted' || status === 'sent' || status === 'submitted'
  const live = record.invoice && status !== 'cancelled' ? record.invoice : null
  const hasItems = (items.data ?? []).length > 0
  const withoutKm = linesWithoutKm(items.data)
  // A refusal this page did not see coming is said, not swallowed. (The generated hook types
  // its error as void; what the fetcher throws is an ApiError.)
  const failure: unknown = createInvoice.error
  const refusal = failure instanceof ApiError ? failure.fieldErrors[0]?.message : undefined

  // A new invoice lists the finding; an existing one keeps what it was created with.
  const finding = includesFinding ?? invoice.data?.includes_finding ?? true
  const paidNow = paid ?? invoice.data?.paid ?? false
  const noteText = note ?? invoice.data?.note ?? ''

  const missingCustomerFields = customer.data?.invoice_missing_fields ?? []
  const missingLabels = missingCustomerFields
    .map((field) => t(`field.${toCamelCase(field)}`, field))
    .join(', ')

  const create = () => {
    setConfirmIncomplete(false)
    pdfTab.current = window.open('', '_blank')
    createInvoice.mutate({
      id: treatmentId,
      data: { includes_finding: finding, paid: paidNow, note: noteText || null },
    })
  }

  return (
    <div className="mx-auto max-w-2xl">
      <PageHeader
        back={
          <BackLink
            to="/treatments/$id"
            params={{ id: String(treatmentId) }}
            label={
              record.patients.map((patient) => patient.name).join(', ') || t('treatments.title')
            }
          />
        }
        title={live ? t('invoices.update') : t('invoices.create')}
      />

      {isAccepted ? (
        <p className="mt-3 rounded-card border border-rust/30 bg-rust-soft/40 px-3 py-2 text-sm text-rust">
          {t('invoices.acceptedWillCancel')}
        </p>
      ) : null}

      <section className="mt-5 flex flex-col gap-4 rounded-card border border-line bg-surface p-4">
        <CheckboxField
          label={t('invoices.includesFinding')}
          checked={finding}
          onChange={(event) => setIncludesFinding(event.target.checked)}
        />
        {/* Paid in cash on the spot: the invoice then asks for nothing. */}
        <CheckboxField
          label={t('invoices.paid')}
          checked={paidNow}
          onChange={(event) => setPaid(event.target.checked)}
        />
        {/* Never printed on the invoice — say so, or it reads as a message to the customer. */}
        <NoteField
          label={t('invoices.noteInternal')}
          addLabel={t('invoices.addNoteInternal')}
          value={noteText}
          // Kept with the invoice when it is created, not saved on its own.
          onChange={(value) => setNote(value ?? '')}
          onCommit={() => undefined}
        />
        <p className="numeric text-sm text-ink-soft">
          {t('treatments.total')}: {money(record.total_gross)}
        </p>
      </section>

      {withoutKm.length > 0 ? (
        <p
          className="mt-3 rounded-card border border-danger/30 bg-danger/5 px-3 py-2 text-sm text-danger"
          role="alert"
        >
          {t('invoices.travelWithoutKm', { names: withoutKm.map((item) => item.name).join(', ') })}
        </p>
      ) : refusal ? (
        <p
          className="mt-3 rounded-card border border-danger/30 bg-danger/5 px-3 py-2 text-sm text-danger"
          role="alert"
        >
          {t(refusal)}
        </p>
      ) : null}

      <div className="mt-4 flex justify-end gap-2">
        <Button onClick={() => void back()}>{t('action.cancel')}</Button>
        <Button
          variant="primary"
          disabled={!hasItems || withoutKm.length > 0 || createInvoice.isPending}
          onClick={() => (missingCustomerFields.length > 0 ? setConfirmIncomplete(true) : create())}
        >
          <ReceiptText className="size-4" />
          {live ? t('invoices.update') : t('invoices.create')}
        </Button>
      </div>

      <Dialog
        open={confirmIncomplete}
        onOpenChange={setConfirmIncomplete}
        title={t('invoices.missingCustomerData')}
        footer={
          <>
            <Button onClick={() => setConfirmIncomplete(false)}>{t('action.cancel')}</Button>
            <Button variant="primary" onClick={create}>
              {t('invoices.createAnyway')}
            </Button>
          </>
        }
      >
        <p className="text-sm text-ink-soft">
          {t('invoices.missingCustomerDataBody', { fields: missingLabels })}
        </p>
      </Dialog>
    </div>
  )
}
