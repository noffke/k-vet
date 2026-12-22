import { useQueryClient } from '@tanstack/react-query'
import { useNavigate } from '@tanstack/react-router'
import { Ban, Download, FileText, PackageCheck, Send } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'
import {
  getInvoicePdfUrl,
  getListInvoicesQueryKey,
  getPendingInvoicePdfsUrl,
  listInvoices,
  useBulkSubmitInvoices,
  useCancelInvoice,
  useListInvoices,
  useMarkInvoicePosted,
  useSubmitInvoice,
} from '@/api/generated/endpoints'
import type { Invoice } from '@/api/generated/model'
import { ConfirmDialog } from '@/components/ConfirmDialog'
import { DataList, type DataListColumn } from '@/components/DataList'
import { LoadMore } from '@/components/LoadMore'
import { PageHeader } from '@/components/PageHeader'
import { Button } from '@/components/ui/button'
import { CheckboxField } from '@/components/ui/field'
import { SentTo } from '@/features/invoices/SentTo'
import { useLocaleFormat } from '@/lib/locale'
import { usePagedList } from '@/lib/paging'
import { isAhead } from '@/lib/schedule'
import { cn } from '@/lib/utils'

/**
 * The invoice overview and the monthly bookkeeping hand-off (FR-034).
 *
 * Invoices waiting for the bookkeeper sit in their own block on top: that is the work the
 * vet opens this page for. Below it the full list, cancelled invoices only on request.
 */
export function InvoicesPage() {
  const { t } = useTranslation()
  const navigate = useNavigate()
  const client = useQueryClient()
  const { money, date, dateTime } = useLocaleFormat()

  const [search, setSearch] = useState('')
  const [showCancelled, setShowCancelled] = useState(false)
  const [handOverOpen, setHandOverOpen] = useState(false)
  const [cancelling, setCancelling] = useState<Invoice | null>(null)

  const pending = useListInvoices({ pending: true })
  // The hand-over takes every pending invoice at once, so that list stays one request; the
  // whole list is read page by page.
  const params = { q: search || undefined, cancelled: showCancelled || undefined }
  const invoices = usePagedList(getListInvoicesQueryKey(params), listInvoices, params)

  const refresh = () => client.invalidateQueries({ queryKey: getListInvoicesQueryKey() })
  const submit = useSubmitInvoice({ mutation: { onSuccess: refresh } })
  const markPosted = useMarkInvoicePosted({ mutation: { onSuccess: refresh } })
  const cancel = useCancelInvoice({
    mutation: {
      onSuccess: async () => {
        setCancelling(null)
        // Past this list too: the dashboard's planned mails, the appointment, the stock.
        await client.invalidateQueries()
      },
    },
  })
  const bulkSubmit = useBulkSubmitInvoices({
    mutation: {
      onSuccess: async (result) => {
        setHandOverOpen(false)
        if (result.without_pdf.length > 0) {
          toast.error(t('invoices.bulkWithoutPdf', { numbers: result.without_pdf.join(', ') }))
        }
        await refresh()
      },
    },
  })

  const waiting = pending.data ?? []
  const pendingCount = waiting.length
  // The mail queue moves invoices on while this page is open: what was downloaded and what is
  // handed over are the invoices shown here, and one that came in between is pointed out.
  const [downloaded, setDownloaded] = useState<number[] | null>(null)
  const notDownloaded = downloaded ? waiting.filter((row) => !downloaded.includes(row.id)) : []

  const columns: DataListColumn<Invoice>[] = [
    {
      id: 'number',
      header: t('invoices.number'),
      primary: true,
      cell: (row) => <span className="numeric">{row.invoice_number}</span>,
    },
    { id: 'date', header: t('invoices.date'), cell: (row) => date(row.invoice_date) },
    {
      id: 'customer',
      header: t('nav.customers'),
      cell: (row) => row.customer_name || '—',
    },
    {
      id: 'patients',
      header: t('nav.patients'),
      desktopOnly: true,
      cell: (row) => row.patients.join(', '),
    },
    {
      id: 'status',
      header: t('invoices.status'),
      // Released and still here is the one status that is a task rather than a fact, so it is
      // the one that gets a colour.
      // Where an emailed invoice went, under its status — the addresses the mail server took.
      cell: (row) => (
        <span className="flex flex-col items-start gap-0.5">
          <span
            className={cn(
              'rounded-full px-2 py-0.5 text-xs',
              row.status === 'accepted' ? 'bg-rust-soft text-rust' : 'bg-sunken text-ink-soft',
            )}
            title={row.status === 'accepted' ? t('invoices.notSent') : undefined}
          >
            {t(`invoices.status_${row.status}`)}
          </span>
          <SentTo
            to={row.sent_email_to}
            template={row.sent_email_template}
            documents={row.sent_email_documents}
          />
          {/* Released and waiting on purpose — not to be marked "Per Post versendet" by
              mistake. Waiting and failed mails stay off the list: the appointment and the
              dashboard say those. */}
          {row.email_queue && !row.email_queue.last_error && isAhead(row.email_queue.send_after) ? (
            <span className="text-xs text-ink-faint">
              {t('invoices.mailScheduled', { time: dateTime(row.email_queue.send_after) })}
            </span>
          ) : null}
        </span>
      ),
    },
    {
      id: 'total',
      header: t('treatments.total'),
      numeric: true,
      cell: (row) => money(row.total_gross),
    },
  ]

  const openTreatment = (row: Invoice) =>
    void navigate({ to: '/treatments/$id', params: { id: String(row.treatment_id) } })

  const rowActions = (row: Invoice) => (
    <>
      <a
        href={getInvoicePdfUrl(row.id)}
        target="_blank"
        rel="noreferrer"
        className="inline-flex min-h-11 items-center gap-1.5 rounded-control border border-line-strong bg-surface px-2.5 text-xs text-ink hover:bg-sunken sm:min-h-8"
      >
        <FileText className="size-3.5" />
        {t('invoices.pdf')}
      </a>
      {/* Nothing else can see a letter go into a postbox, and until it has, the invoice is
          not ready for the bookkeeper. */}
      {row.status === 'accepted' ? (
        <Button
          size="small"
          variant="primary"
          title={t('invoices.markPostedHint')}
          disabled={markPosted.isPending}
          onClick={() => markPosted.mutate({ id: row.id })}
        >
          <Send className="size-3.5" />
          {t('invoices.markPosted')}
        </Button>
      ) : null}
      {row.status === 'sent' ? (
        <Button
          size="small"
          variant="primary"
          disabled={submit.isPending}
          onClick={() => submit.mutate({ id: row.id })}
        >
          <PackageCheck className="size-3.5" />
          {t('invoices.submitShort')}
        </Button>
      ) : null}
      {row.status === 'cancelled' ? null : (
        <Button
          size="icon"
          variant="ghost"
          aria-label={t('invoices.cancel')}
          onClick={() => setCancelling(row)}
        >
          <Ban className="size-3.5 text-danger" />
        </Button>
      )}
    </>
  )

  return (
    <div className="mx-auto max-w-5xl">
      <PageHeader
        eyebrow={t('app.practice')}
        title={t('invoices.title')}
        actions={
          <>
            <a
              href={getPendingInvoicePdfsUrl({ ids: waiting.map((row) => row.id).join(',') })}
              onClick={() => setDownloaded(waiting.map((row) => row.id))}
              aria-disabled={pendingCount === 0}
              className={
                pendingCount === 0
                  ? 'pointer-events-none inline-flex min-h-11 items-center gap-2 rounded-control border border-line px-4 text-sm text-ink-faint sm:min-h-9'
                  : 'inline-flex min-h-11 items-center gap-2 rounded-control border border-line-strong bg-surface px-4 text-sm text-ink hover:bg-sunken sm:min-h-9'
              }
            >
              <Download className="size-4" />
              {t('invoices.bulkDownload')}
            </a>
            <Button
              variant="accent"
              disabled={pendingCount === 0}
              onClick={() => setHandOverOpen(true)}
            >
              <PackageCheck className="size-4" />
              {t('invoices.bulkSubmit')}
            </Button>
          </>
        }
      />

      <section className="mt-5 rounded-card border border-line bg-cream-soft p-4">
        <p className="eyebrow">{t('invoices.pending')}</p>
        <p className="numeric mt-0.5 text-2xl font-bold text-rust">{pendingCount}</p>
        <DataList
          className="mt-3"
          data={pending.data ?? []}
          columns={columns}
          getRowId={(row) => String(row.id)}
          isLoading={pending.isPending}
          error={pending.isError ? t('list.error') : null}
          emptyMessage={t('invoices.nothingPending')}
          rowActions={rowActions}
          onRowClick={openTreatment}
        />
      </section>

      <section className="mt-8">
        <h2 className="text-base">{t('invoices.all')}</h2>
        <div className="mt-3 flex flex-wrap items-center gap-4">
          <input
            type="search"
            value={search}
            onChange={(event) => setSearch(event.target.value)}
            placeholder={t('invoices.searchPlaceholder')}
            className="w-full rounded-control border border-line-strong bg-surface px-3 py-2 min-h-11 sm:min-h-9 sm:max-w-sm"
          />
          <CheckboxField
            label={t('invoices.showCancelled')}
            checked={showCancelled}
            onChange={(event) => setShowCancelled(event.target.checked)}
          />
        </div>

        <DataList
          className="mt-3"
          data={invoices.rows}
          columns={columns}
          getRowId={(row) => String(row.id)}
          isLoading={invoices.isPending}
          error={invoices.isError ? t('list.error') : null}
          rowActions={rowActions}
          onRowClick={openTreatment}
        />
        <LoadMore list={invoices} />
      </section>

      <ConfirmDialog
        open={handOverOpen}
        onOpenChange={setHandOverOpen}
        title={t('invoices.bulkSubmit')}
        confirmLabel={t('invoices.bulkSubmit')}
        variant="primary"
        busy={bulkSubmit.isPending}
        onConfirm={() => bulkSubmit.mutate({ data: { invoice_ids: waiting.map((row) => row.id) } })}
      >
        <p>{t('invoices.bulkSubmitConfirm', { count: pendingCount })}</p>
        {notDownloaded.length > 0 ? (
          <p className="mt-2 font-medium text-danger">
            {t('invoices.bulkNotDownloaded', {
              numbers: notDownloaded.map((row) => row.invoice_number).join(', '),
            })}
          </p>
        ) : null}
      </ConfirmDialog>

      <ConfirmDialog
        open={cancelling !== null}
        onOpenChange={(open) => {
          if (!open) setCancelling(null)
        }}
        title={t('invoices.cancel')}
        description={cancelling?.invoice_number}
        busy={cancel.isPending}
        onConfirm={() => {
          if (cancelling) cancel.mutate({ id: cancelling.id })
        }}
      >
        {t('invoices.cancelConfirm')}
        {cancelling?.email_queue ? ` ${t('invoices.cancelDropsMail')}` : ''}
      </ConfirmDialog>
    </div>
  )
}
