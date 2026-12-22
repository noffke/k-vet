import { useQueryClient } from '@tanstack/react-query'
import { useNavigate, useParams } from '@tanstack/react-router'
import { AlertTriangle } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import {
  getGetInvoiceQueryKey,
  getGetPatientQueryKey,
  getGetTreatmentQueryKey,
  getListPatientsQueryKey,
  useAcceptInvoice,
  useGetTreatment,
  useListTreatmentItems,
} from '@/api/generated/endpoints'
import { Button } from '@/components/ui/button'
import { InvoiceMailForm, useQueuedToast } from '@/features/treatments/InvoiceMailForm'
import { linesWithoutKm } from '@/features/treatments/travelKm'
import { useLocaleFormat } from '@/lib/locale'
import { refusalKey } from '@/lib/refusal'
import { scheduleOf } from '@/lib/schedule'
import { useGoBack } from '@/lib/trail'

/**
 * Releasing the invoice: it gets its timestamp, the treatment freezes, and the document goes
 * to the addresses ticked here. Everything on this page is about who receives it.
 */
export function InvoiceAcceptPage() {
  const { t } = useTranslation()
  const { id } = useParams({ from: '/app/treatments/$id/invoice/accept' })
  const treatmentId = Number(id)
  const client = useQueryClient()
  const navigate = useNavigate()
  const announce = useQueuedToast()
  const treatment = useGetTreatment(treatmentId)
  // A Wegegeld line may have come after the invoice was created; the release waits for its km.
  const withoutKm = linesWithoutKm(useListTreatmentItems(treatmentId).data)

  // What goes out is the PDF: it has to show the treatment as it is, or the server refuses.
  const outdated = treatment.data?.pdf_stale ?? false

  // Back where the vet came from — the appointment with its animal's tab — rather than piling
  // another entry onto the history.
  const back = useGoBack({ to: '/treatments/$id', params: { id: String(treatmentId) } })
  const acceptInvoice = useAcceptInvoice({
    mutation: {
      onSuccess: async (released) => {
        // Released now; the mail goes out with the queue's next run, or at the time chosen.
        announce(released.email_queue)
        await client.invalidateQueries({ queryKey: getGetTreatmentQueryKey(treatmentId) })
        // A euthanasia line has just ended an animal's record: its page and every list of
        // animals (the next visit's picker among them) must not show it alive.
        await client.invalidateQueries({ queryKey: getListPatientsQueryKey() })
        for (const patient of treatment.data?.patients ?? []) {
          await client.invalidateQueries({ queryKey: getGetPatientQueryKey(patient.patient_id) })
        }
        await client.invalidateQueries({ queryKey: getGetInvoiceQueryKey(released.id) })
        await back()
      },
    },
  })

  return (
    <InvoiceMailForm
      treatmentId={treatmentId}
      title={t('invoices.accept')}
      submitLabel={t('invoices.accept')}
      applies={(status) => status === 'created'}
      nothingToDo={t('invoices.nothingToAccept')}
      // The customer's addresses, all ticked: a first release goes where the customer said.
      offered={(record) => ({ addresses: record.customer_emails, ticked: record.customer_emails })}
      // Or on paper, released and posted in one step — what a customer without an address gets.
      post={{
        allowed: () => true,
        preferred: (record) => record.customer_emails.length === 0,
        submitLabel: t('invoices.accept'),
        hint: t('invoices.byPostAcceptHint'),
        submit: (invoiceId) =>
          acceptInvoice.mutate({
            id: invoiceId,
            data: {
              recipient_emails: [],
              send_at: new Date().toISOString(),
              template: '',
              by_post: true,
            },
          }),
      }}
      notice={<EuthanasiaNotice treatmentId={treatmentId} />}
      blocked={
        withoutKm.length > 0 ? (
          t('invoices.travelWithoutKm', { names: withoutKm.map((item) => item.name).join(', ') })
        ) : outdated ? (
          <div className="flex flex-wrap items-center justify-between gap-2">
            <p>{t('invoice.pdfStale')}</p>
            <Button
              size="small"
              onClick={() => void navigate({ to: '/treatments/$id/invoice', params: { id } })}
            >
              {t('invoices.update')}
            </Button>
          </div>
        ) : null
      }
      // Why the server refused, where it says (the stock a Storno gave back is gone); else the
      // generic failure.
      failedText={
        refusalKey(acceptInvoice.error) === 'error.generic'
          ? t('invoices.acceptFailed')
          : t(refusalKey(acceptInvoice.error))
      }
      pending={acceptInvoice.isPending}
      failed={acceptInvoice.isError}
      submit={(invoiceId, choice) =>
        acceptInvoice.mutate({
          id: invoiceId,
          data: {
            recipient_emails: choice.recipients,
            send_at: choice.sendAt,
            template: choice.template,
            attachment_ids: choice.attachmentIds,
            with_replaced: choice.withReplaced,
          },
        })
      }
    />
  )
}

/**
 * Releasing sets the date of death of every animal a euthanasia drug was dispensed for — a
 * consequence on the animal's record, and one an archived, deceased animal cannot simply be
 * taken back from, so it is said before the button rather than discovered after it.
 */
function EuthanasiaNotice({ treatmentId }: { treatmentId: number }) {
  const { t } = useTranslation()
  const { date } = useLocaleFormat()
  const treatment = useGetTreatment(treatmentId)
  const items = useListTreatmentItems(treatmentId)
  const record = treatment.data
  if (!record) return null
  const putDown = record.patients.filter((patient) =>
    (items.data ?? []).some((item) => item.euthanasia && item.patient_treatment_id === patient.id),
  )
  if (putDown.length === 0) return null

  return (
    <aside
      role="note"
      className="mt-4 flex items-start gap-3 rounded-card border-2 border-danger/40 bg-blush/40 px-4 py-3"
    >
      <AlertTriangle className="mt-0.5 size-5 shrink-0 text-danger" aria-hidden />
      <p className="text-sm font-medium text-ink">
        {t('invoices.euthanasiaNotice', {
          names: putDown.map((patient) => patient.name).join(', '),
          // The visit's own day where the practice is — the one the server enters — not the
          // UTC one, which before 01:00 or 02:00 is the day before.
          date: record.starts_at ? date(scheduleOf(record.starts_at).date) : '',
        })}
      </p>
    </aside>
  )
}
