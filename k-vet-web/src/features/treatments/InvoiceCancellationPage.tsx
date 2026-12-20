import { useQueryClient } from '@tanstack/react-query'
import { useParams } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import {
  getGetInvoiceQueryKey,
  getGetTreatmentQueryKey,
  useGetCancellationEmailTemplate,
  useGetInvoice,
  useGetTreatment,
  useSendInvoiceCancellation,
} from '@/api/generated/endpoints'
import { InvoiceMailForm, useQueuedToast } from '@/features/treatments/InvoiceMailForm'
import { useGoBack } from '@/lib/trail'

/**
 * The Storno of a cancelled invoice the customer got by e-mail and that nothing replaces
 * (2026-12-20): its "Storniert" copy goes to the customer once more, so a customer holding
 * several invoice mails can tell which one counts. A correction carries the copy itself, so this
 * page is only for a Storno with nothing after it.
 */
export function InvoiceCancellationPage() {
  const { t } = useTranslation()
  const { id } = useParams({ from: '/app/treatments/$id/invoice/cancellation' })
  const treatmentId = Number(id)
  const client = useQueryClient()
  const announce = useQueuedToast()
  const back = useGoBack({ to: '/treatments/$id', params: { id: String(treatmentId) } })

  const invoiceId = useGetTreatment(treatmentId).data?.invoice?.id
  const invoice = useGetInvoice(invoiceId ?? 0, { query: { enabled: Boolean(invoiceId) } })
  // Fetched fresh: whether the file is there is the state of the folder now.
  const template = useGetCancellationEmailTemplate({ query: { staleTime: 0 } })

  const send = useSendInvoiceCancellation({
    mutation: {
      onSuccess: async (queued) => {
        announce(queued.email_queue)
        await client.invalidateQueries({ queryKey: getGetTreatmentQueryKey(treatmentId) })
        await client.invalidateQueries({ queryKey: getGetInvoiceQueryKey(queued.id) })
        await back()
      },
    },
  })

  const number = invoice.data?.invoice_number ?? ''
  // The status alone does not say it: only one the customer got by e-mail, and that no
  // correction replaces, has a Storno of its own to send.
  const applies = Boolean(invoice.data?.ts_sent_email) && !invoice.data?.replaced_by_id

  return (
    <InvoiceMailForm
      treatmentId={treatmentId}
      title={t('invoices.cancellationTitle')}
      submitLabel={t('invoices.cancellationSend')}
      applies={(status) => status === 'cancelled' && (invoice.isPending || applies)}
      nothingToDo={t('invoices.nothingToWithdraw')}
      cancellation
      // Where the invoice went: that is who holds it. The customer's addresses as they are now
      // are offered beside them.
      offered={(record, current) => {
        const sentTo = current?.sent_email_to ?? []
        return {
          addresses: [...new Set([...sentTo, ...record.customer_emails])],
          ticked: sentTo.length > 0 ? sentTo : record.customer_emails,
        }
      }}
      notice={
        number ? (
          <p className="mt-3 text-sm text-ink-soft">
            {t('invoices.cancellationAttached', { number })}
          </p>
        ) : null
      }
      blocked={
        template.data && !template.data.available
          ? t('invoices.templateFileMissing', { file: template.data.file })
          : null
      }
      failedText={t('invoices.sendFailed')}
      pending={send.isPending}
      failed={send.isError}
      submit={(invoiceId, choice) =>
        send.mutate({
          id: invoiceId,
          data: { recipient_emails: choice.recipients, send_at: choice.sendAt },
        })
      }
    />
  )
}
