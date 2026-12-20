import { useQueries } from '@tanstack/react-query'
import { FileX, Mail, Paperclip, Send, TriangleAlert } from 'lucide-react'
import { type ReactNode, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'
import {
  getListPatientTreatmentFilesQueryOptions,
  useAddCustomerEmail,
  useGetInvoice,
  useGetTreatment,
  useListEmailTemplates,
} from '@/api/generated/endpoints'
import type {
  EmailTemplate,
  Invoice,
  InvoiceStatus,
  QueuedEmail,
  Treatment,
} from '@/api/generated/model'
import { BackLink } from '@/components/BackLink'
import { DateInput } from '@/components/DateInput'
import { PageHeader } from '@/components/PageHeader'
import { Button } from '@/components/ui/button'
import { Dialog } from '@/components/ui/dialog'
import { CheckboxField, TextField } from '@/components/ui/field'
import { useRecipientLabel } from '@/features/treatments/useRecipientLabel'
import { formatTimeOfDay } from '@/lib/format'
import { useLocaleFormat } from '@/lib/locale'
import { defaultSchedule, isAhead, type Schedule, scheduleAt, scheduleOf } from '@/lib/schedule'
import { useGoBack } from '@/lib/trail'
import { cn } from '@/lib/utils'

/** What the vet decided on the form: who the mail goes to, and when it may go. */
interface MailChoice {
  recipients: string[]
  /** The instant the mail may go out — now for "Gleich versenden". */
  sendAt: string
  /** The email template, by its configured name. */
  template: string
  /** The appointment's documents that go with the invoice PDF, by attachment id. */
  attachmentIds: number[]
  /** The "Storniert" copy of the invoice this one corrects goes with it (2026-12-20). */
  withReplaced: boolean
}

/**
 * The template a page opens on: the waiting mail's, while its file is there — reopening it
 * should not switch its text — else the first one that can be used. None when no file is there.
 */
function initialTemplate(
  templates: EmailTemplate[],
  waiting: QueuedEmail | null | undefined,
): string | null {
  const usable = templates.filter((template) => template.available)
  const kept = usable.find((template) => template.name === waiting?.template)
  return (kept ?? usable[0])?.name ?? null
}

/** "Gleich" or "Später", with the day and hour kept while "Gleich" is chosen. */
interface When {
  later: boolean
  schedule: Schedule
}

const HOURS = Array.from({ length: 24 }, (_, hour) => hour)

/**
 * Where a page opens: on "Später", tomorrow at eight — the vet's default, so a bill never goes
 * out the moment it is released unless she says so.
 *
 * A mail already waiting reopens on what was chosen for it, so changing its addresses neither
 * sends a scheduled one now nor holds back one about to go: its own day and hour when that is
 * still ahead, "Gleich" when it is due with the next run.
 */
function initialWhen(waiting: QueuedEmail | null | undefined): When {
  if (waiting && !waiting.last_error) {
    return isAhead(waiting.send_after)
      ? { later: true, schedule: scheduleOf(waiting.send_after) }
      : { later: false, schedule: defaultSchedule() }
  }
  return { later: true, schedule: defaultSchedule() }
}

/**
 * Says what became of the mail once the page is done: on its way with the next run, or
 * scheduled for the day and hour chosen.
 */
export function useQueuedToast() {
  const { t } = useTranslation()
  const { date, time } = useLocaleFormat()
  return (mail: QueuedEmail | null | undefined) => {
    if (!mail) return
    toast(
      isAhead(mail.send_after)
        ? t('invoices.scheduledToast', {
            // The local day: `date` alone reads an ISO date, and the UTC day of a mail
            // scheduled for one o'clock at night is the day before.
            date: date(scheduleOf(mail.send_after).date),
            time: time(mail.send_after),
          })
        : t('invoices.queued'),
    )
  }
}

interface InvoiceMailFormProps {
  treatmentId: number
  title: string
  submitLabel: string
  /**
   * Whether the page applies to the invoice's state. Both pages are reachable by typing their
   * address, so they check it themselves rather than trusting the button that led there.
   */
  applies: (status: InvoiceStatus | undefined) => boolean
  /** Said instead of the form when it does not apply. */
  nothingToDo: string
  /** The addresses offered as checkboxes, and which of them start ticked. */
  offered: (
    record: Treatment,
    invoice: Invoice | undefined,
  ) => { addresses: string[]; ticked: string[] }
  /**
   * "Per Post" beside the mail, where the invoice can still go out on paper (2026-12-18): when
   * releasing it, and when sending one that has not gone out yet. Without it, only the mail.
   */
  post?: PostOption
  /**
   * The Storno of a cancelled invoice (2026-12-20): its own template, no documents, no choice of
   * text — only where and when.
   */
  cancellation?: boolean
  /** Shown above the buttons: what the action does beyond the mail. */
  notice?: ReactNode
  /** Why the button cannot be used yet; it stays disabled while this is set. */
  blocked?: string | null | undefined
  failedText: string
  pending: boolean
  failed: boolean
  submit: (invoiceId: number, choice: MailChoice) => void
}

/** How "Per Post" works on a page that offers it. */
interface PostOption {
  allowed: (status: InvoiceStatus) => boolean
  /** Whether the form opens on "Per Post" for this record rather than on the mail. */
  preferred: (record: Treatment) => boolean
  submitLabel: string
  /** What "Per Post" does, said in place of the addresses. */
  hint: string
  submit: (invoiceId: number) => void
}

/**
 * The page that decides how an invoice goes out — by mail, where, or on paper — releasing the invoice, or sending it
 * again. The two used to be two copies that drifted apart (the typed address trimmed on one,
 * offered to the customer's master data on one, an error shown on the other); what differs
 * between them now comes in as props.
 */
export function InvoiceMailForm({
  treatmentId,
  title,
  submitLabel,
  applies,
  nothingToDo,
  offered,
  post,
  cancellation = false,
  notice,
  blocked,
  failedText,
  pending,
  failed,
  submit,
}: InvoiceMailFormProps) {
  const { t } = useTranslation()
  const { locale } = useLocaleFormat()
  // Fetched fresh whenever the form opens: the customer's addresses are the master data as it
  // is now, and the appointment's copy may be from before the vet corrected one (2026-12-18).
  const treatment = useGetTreatment(treatmentId, { query: { staleTime: 0 } })
  const invoiceId = treatment.data?.invoice?.id
  const invoice = useGetInvoice(invoiceId ?? 0, { query: { enabled: Boolean(invoiceId) } })
  const recipientLabel = useRecipientLabel(treatment.data?.customer_id)
  const [chosen, setChosen] = useState<string[] | null>(null)
  const [extra, setExtra] = useState('')
  const [confirmSaveEmail, setConfirmSaveEmail] = useState(false)
  const [chosenWhen, setWhen] = useState<When | null>(null)
  const [chosenTemplate, setTemplate] = useState<string | null>(null)
  const [chosenWay, setWay] = useState<'email' | 'post' | null>(null)
  const [chosenDocuments, setDocuments] = useState<number[] | null>(null)
  const [chosenReplaced, setReplaced] = useState<boolean | null>(null)
  // The documents of the visit, per animal — lab results, say — that may go with the invoice
  // (2026-12-20). Fetched fresh: one uploaded a moment ago on the animal's tab belongs here.
  // A Storno carries none.
  const animals = cancellation ? [] : (treatment.data?.patients ?? [])
  const documentLists = useQueries({
    queries: animals.map((animal) =>
      getListPatientTreatmentFilesQueryOptions(animal.id, { query: { staleTime: 0 } }),
    ),
  })
  // Fetched fresh whenever the form opens: whether a template's file is there is the state of
  // the folder now, and a file just put in place should be choosable.
  const emailTemplates = useListEmailTemplates({ query: { staleTime: 0 } })
  const addEmail = useAddCustomerEmail()
  // Back where the vet came from — the appointment with its animal's tab.
  const back = useGoBack({ to: '/treatments/$id', params: { id: String(treatmentId) } })

  if (treatment.isPending) return <p className="text-sm text-ink-faint">{t('list.loading')}</p>
  if (!treatment.data) return <p className="text-sm text-danger">{t('error.notFound')}</p>
  const record = treatment.data
  const current = record.invoice

  const header = (
    <PageHeader
      back={
        <BackLink
          to="/treatments/$id"
          params={{ id: String(treatmentId) }}
          label={record.patients.map((patient) => patient.name).join(', ') || t('treatments.title')}
        />
      }
      eyebrow={current ? <span className="numeric">{current.invoice_number}</span> : undefined}
      title={title}
    />
  )

  if (!current || !applies(current.status)) {
    return (
      <div className="mx-auto max-w-2xl">
        {header}
        <p className="mt-5 text-sm text-ink-soft">{nothingToDo}</p>
      </div>
    )
  }

  // Every release says how the invoice goes out (2026-12-18): by mail to at least one address,
  // or on paper. It opens on what the page prefers for this customer — paper when there is no
  // address to mail to.
  const postOffered = post?.allowed(current.status) ?? false
  const byPost =
    postOffered && (chosenWay ?? (post?.preferred(record) ? 'post' : 'email')) === 'post'

  const { addresses, ticked } = offered(record, invoice.data)
  const recipients = chosen ?? ticked
  const toggle = (email: string) =>
    setChosen(
      recipients.includes(email)
        ? recipients.filter((entry) => entry !== email)
        : [...recipients, email],
    )

  const typedEmail = extra.trim()
  // An address typed here is usually one the customer has just given the practice, so it is
  // worth keeping — but that is a change to their master data, and it gets asked for
  // (issues.md 15).
  const isNewAddress = typedEmail !== '' && !record.customer_emails.includes(typedEmail)
  const everyone = [...new Set([...recipients, typedEmail])].filter((email) => email !== '')

  const when = chosenWhen ?? initialWhen(invoice.data?.email_queue)
  // "Später" must lie ahead; the server takes a past time as "with the next run", so this is
  // where a slip of the date is caught.
  const pastSchedule = when.later && !isAhead(scheduleAt(when.schedule))
  const withMail = everyone.length > 0

  const templates = emailTemplates.data ?? []
  const template = chosenTemplate ?? initialTemplate(templates, invoice.data?.email_queue)
  // Asked only when there is a choice, or something to say: one usable template is no
  // question, a missing file is.
  // A Storno has a template of its own; the page says when its file is missing.
  const askTemplate =
    !cancellation &&
    withMail &&
    (templates.length > 1 || templates.some((entry) => !entry.available))
  const noTemplate = !cancellation && withMail && !emailTemplates.isPending && template === null

  // None ticked at first: what goes with the invoice is chosen. A mail already waiting opens
  // with its own.
  const documents = animals.flatMap((animal, index) =>
    (documentLists[index]?.data ?? []).map((file) => ({ file, animal: animal.name })),
  )
  const attached = (chosenDocuments ?? invoice.data?.email_queue?.attachment_ids ?? []).filter(
    (id) => documents.some(({ file }) => file.id === id),
  )
  const toggleDocument = (id: number) =>
    setDocuments(
      attached.includes(id) ? attached.filter((entry) => entry !== id) : [...attached, id],
    )

  // A correction can carry the invoice it replaces, stamped "Storniert" — ticked when the
  // customer got that one by e-mail and has not had its Storno yet. A mail already waiting
  // opens as it was chosen.
  const replaced = cancellation ? null : invoice.data?.replaces
  const waiting = invoice.data?.email_queue
  const withReplaced =
    replaced != null &&
    (chosenReplaced ??
      (waiting
        ? waiting.with_replaced
        : Boolean(replaced.ts_sent_email) && !replaced.ts_cancellation_sent_email))

  const go = () => {
    setConfirmSaveEmail(false)
    submit(current.id, {
      recipients: everyone,
      sendAt: when.later ? scheduleAt(when.schedule) : new Date().toISOString(),
      // Without addresses nothing is queued and the server ignores it.
      template: template ?? templates[0]?.name ?? '',
      attachmentIds: attached,
      withReplaced,
    })
  }

  const keepAddressAndGo = () => {
    const customerId = record.customer_id
    if (!customerId) return go()
    // Go ahead whatever storing the address does: a rejected address (the backend validates
    // the syntax) must not hold up the invoice it was typed for.
    addEmail.mutate({ id: customerId, data: { email: typedEmail } }, { onSettled: go })
  }

  return (
    <div className="mx-auto max-w-2xl">
      {header}

      {postOffered ? (
        <fieldset className="mt-4 flex flex-col gap-1 rounded-card border border-line bg-surface p-4">
          <legend className="text-xs font-semibold text-ink-soft">
            {t('invoices.deliveryMethod')}
          </legend>
          <label className="flex min-h-11 items-center gap-2 text-sm text-ink sm:min-h-9">
            <input
              type="radio"
              name="delivery"
              className="size-4 accent-ink"
              checked={!byPost}
              onChange={() => setWay('email')}
            />
            {t('invoices.byEmail')}
          </label>
          <label className="flex min-h-11 items-center gap-2 text-sm text-ink sm:min-h-9">
            <input
              type="radio"
              name="delivery"
              className="size-4 accent-ink"
              checked={byPost}
              onChange={() => setWay('post')}
            />
            {t('invoices.byPost')}
          </label>
        </fieldset>
      ) : null}

      {byPost ? (
        <p className="mt-3 text-sm text-ink-soft">{post?.hint}</p>
      ) : (
        <>
          <p className="mt-3 text-sm text-ink-soft">{t('invoices.recipients')}</p>

          <section className="mt-4 flex flex-col gap-3 rounded-card border border-line bg-surface p-4">
            {addresses.length > 0 ? (
              <fieldset className="flex flex-col gap-1 border-0 p-0">
                <legend className="text-xs font-semibold text-ink-soft">
                  {t('customers.emails')}
                </legend>
                {addresses.map((email) => (
                  <CheckboxField
                    key={email}
                    label={recipientLabel(email)}
                    checked={recipients.includes(email)}
                    onChange={() => toggle(email)}
                  />
                ))}
              </fieldset>
            ) : null}
            <TextField
              label={t('invoices.additionalEmail')}
              type="email"
              inputMode="email"
              value={extra}
              onChange={(event) => setExtra(event.target.value)}
            />
          </section>

          {documents.length > 0 || replaced ? (
            <fieldset className="mt-4 flex flex-col gap-1 rounded-card border border-line bg-surface p-4">
              <legend className="text-xs font-semibold text-ink-soft">
                {t('invoices.attachDocuments')}
              </legend>
              {replaced ? (
                <label className="flex min-h-11 items-center gap-2 text-sm text-ink sm:min-h-9">
                  <input
                    type="checkbox"
                    className="size-4 shrink-0 accent-ink"
                    checked={withReplaced}
                    onChange={() => setReplaced(!withReplaced)}
                  />
                  <FileX className="size-3.5 shrink-0 text-ink-faint" aria-hidden />
                  <span className="min-w-0">
                    {t('invoices.attachReplaced', { number: replaced.invoice_number })}
                  </span>
                </label>
              ) : null}
              {documents.map(({ file, animal }) => (
                <label
                  key={file.id}
                  className="flex min-h-11 items-center gap-2 text-sm text-ink sm:min-h-9"
                >
                  <input
                    type="checkbox"
                    className="size-4 shrink-0 accent-ink"
                    checked={attached.includes(file.id)}
                    onChange={() => toggleDocument(file.id)}
                  />
                  <Paperclip className="size-3.5 shrink-0 text-ink-faint" aria-hidden />
                  {/* A scanner's file name can be one long word: it wraps rather than pushing
                  the phone's page sideways. */}
                  <span className="min-w-0 [overflow-wrap:anywhere]">
                    {file.orig_name}
                    {animals.length > 1 ? (
                      <span className="text-ink-faint"> · {animal}</span>
                    ) : null}
                  </span>
                </label>
              ))}
            </fieldset>
          ) : null}

          {/* When the mail goes out — only when there is one: released today, sent at the time
          chosen. */}
          {askTemplate ? (
            <fieldset className="mt-4 flex flex-col gap-1 rounded-card border border-line bg-surface p-4">
              <legend className="text-xs font-semibold text-ink-soft">
                {t('invoices.template')}
              </legend>
              {templates.map((entry) => (
                <label
                  key={entry.name}
                  className={cn(
                    'flex min-h-11 items-center gap-2 text-sm sm:min-h-9',
                    entry.available ? 'text-ink' : 'text-ink-faint',
                  )}
                >
                  <input
                    type="radio"
                    name="mail-template"
                    className="size-4 accent-ink"
                    checked={entry.name === template}
                    disabled={!entry.available}
                    onChange={() => setTemplate(entry.name)}
                  />
                  {entry.name}
                  {/* The file is listed in config.toml but not in the templates folder: the
                  template cannot be used until it is put back. */}
                  {entry.available ? null : (
                    <span className="inline-flex items-center gap-1 text-xs text-danger">
                      <TriangleAlert
                        className="size-3.5 shrink-0"
                        role="img"
                        aria-label={t('invoices.templateFileMissing', { file: entry.file })}
                      />
                      <span aria-hidden>
                        {t('invoices.templateFileMissing', { file: entry.file })}
                      </span>
                    </span>
                  )}
                </label>
              ))}
              {noTemplate ? (
                <p className="mt-1 text-sm text-danger" role="alert">
                  {t('invoices.noTemplateAvailable')}
                </p>
              ) : null}
            </fieldset>
          ) : null}

          {withMail ? (
            <fieldset className="mt-4 flex flex-col gap-1 rounded-card border border-line bg-surface p-4">
              <legend className="text-xs font-semibold text-ink-soft">
                {t('invoices.sendWhen')}
              </legend>
              <label className="flex min-h-11 items-center gap-2 text-sm text-ink sm:min-h-9">
                <input
                  type="radio"
                  name="send-when"
                  className="size-4 accent-ink"
                  checked={!when.later}
                  onChange={() => setWhen({ ...when, later: false })}
                />
                {t('invoices.sendNow')}
              </label>
              <label className="flex min-h-11 items-center gap-2 text-sm text-ink sm:min-h-9">
                <input
                  type="radio"
                  name="send-when"
                  className="size-4 accent-ink"
                  checked={when.later}
                  onChange={() => setWhen({ ...when, later: true })}
                />
                {t('invoices.sendLater')}
              </label>
              {when.later ? (
                <div className="mt-1 flex flex-wrap items-start gap-3 pl-6">
                  <DateInput
                    label={t('field.date')}
                    value={when.schedule.date}
                    onChange={(date) =>
                      date && setWhen({ ...when, schedule: { ...when.schedule, date } })
                    }
                    error={pastSchedule ? t('invoices.sendAtPast') : undefined}
                  />
                  <label className="flex flex-col gap-1">
                    <span className="text-xs font-semibold text-ink-soft">
                      {t('invoices.sendHour')}
                    </span>
                    <select
                      value={when.schedule.hour}
                      onChange={(event) =>
                        setWhen({
                          ...when,
                          schedule: { ...when.schedule, hour: Number(event.target.value) },
                        })
                      }
                      className="min-h-11 rounded-control border border-line-strong bg-surface px-2 py-2 sm:min-h-9"
                    >
                      {HOURS.map((hour) => (
                        <option key={hour} value={hour}>
                          {formatTimeOfDay(`${String(hour).padStart(2, '0')}:00`, locale)}
                        </option>
                      ))}
                    </select>
                  </label>
                </div>
              ) : null}
            </fieldset>
          ) : null}
        </>
      )}

      {notice}

      {blocked ? (
        <p
          className="mt-3 rounded-card border border-danger/30 bg-danger/5 px-3 py-2 text-sm text-danger"
          role="alert"
        >
          {blocked}
        </p>
      ) : null}

      {/* The mail server is never asked from here (migration 0026): what can fail on this
          page is the request itself. */}
      {failed ? (
        <p
          className="mt-3 rounded-card border border-danger/30 bg-danger/5 px-3 py-2 text-sm text-danger"
          role="alert"
        >
          {failedText}
        </p>
      ) : null}

      <div className="mt-4 flex justify-end gap-2">
        <Button onClick={() => void back()}>{t('action.cancel')}</Button>
        <Button
          variant="primary"
          disabled={
            pending || Boolean(blocked) || (!byPost && (!withMail || pastSchedule || noTemplate))
          }
          onClick={() => {
            if (byPost) post?.submit(current.id)
            else if (isNewAddress) setConfirmSaveEmail(true)
            else go()
          }}
        >
          {byPost ? <Send className="size-4" /> : <Mail className="size-4" />}
          {byPost ? post?.submitLabel : submitLabel}
        </Button>
      </div>

      <Dialog
        open={confirmSaveEmail}
        onOpenChange={setConfirmSaveEmail}
        title={t('invoices.saveEmailTitle')}
        footer={
          <>
            <Button onClick={go}>{t('invoices.saveEmailDecline')}</Button>
            <Button variant="primary" onClick={keepAddressAndGo}>
              {t('invoices.saveEmailConfirm')}
            </Button>
          </>
        }
      >
        <p className="text-sm text-ink-soft">
          {t('invoices.saveEmailBody', { email: typedEmail })}
        </p>
      </Dialog>
    </div>
  )
}
