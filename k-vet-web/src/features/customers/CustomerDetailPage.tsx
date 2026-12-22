import { useQueryClient } from '@tanstack/react-query'
import { Link, useNavigate, useParams } from '@tanstack/react-router'
import { CalendarPlus, Plus, Trash2 } from 'lucide-react'
import { type FocusEvent, useState } from 'react'
import { useTranslation } from 'react-i18next'
import {
  deleteCustomer,
  getGetCustomerQueryKey,
  getListAppointmentsQueryKey,
  getListCustomersQueryKey,
  getListPatientsQueryKey,
  listAppointments,
  useAddCustomerEmail,
  useArchiveCustomer,
  useCreatePatient,
  useDeleteCustomerEmail,
  useGetCustomer,
  useListPatients,
  usePatchCustomer,
  usePatchCustomerEmail,
  useUnarchiveCustomer,
} from '@/api/generated/endpoints'
import type {
  AddressSuggestion,
  Customer,
  CustomerEmail,
  EmailType,
  Salutation,
} from '@/api/generated/model'
import { AddressCheck } from '@/components/AddressCheck'
import { ArchiveButton } from '@/components/ArchiveButton'
import { BackLink } from '@/components/BackLink'
import { ConfirmDialog } from '@/components/ConfirmDialog'
import { DeleteDraftButton } from '@/components/DeleteDraftButton'
import { LoadMore } from '@/components/LoadMore'
import { MapsLink } from '@/components/MapsLink'
import { NoteField } from '@/components/NoteField'
import { PageHeader } from '@/components/PageHeader'
import {
  ArchivedBadge,
  CalendarBadges,
  FromPhoneBadge,
  IncompleteBadge,
  InvoiceStateBadge,
  NotBilledBadge,
  PdfStaleBadge,
} from '@/components/RecordBadges'
import { SaveIndicator } from '@/components/SaveIndicator'
import { Button } from '@/components/ui/button'
import { SelectField, TextField } from '@/components/ui/field'
import { WarningBanner } from '@/components/WarningBanner'
import { useAutoSave } from '@/lib/autosave'
import { useOperatorConfig } from '@/lib/config'
import { useLocaleFormat } from '@/lib/locale'
import { usePagedList } from '@/lib/paging'
import { saveStatus } from '@/lib/saveState'
import { useGoBack } from '@/lib/trail'
import { useNewAppointment } from '../appointments/newAppointment'
import { CustomerQuotes } from '../quote/CustomerQuotes'

const SALUTATIONS: Salutation[] = ['frau', 'herr', 'familie']
const EMAIL_TYPES: EmailType[] = ['private', 'work', 'other']

/** The customer's two addresses, each checked on its own once typed. */
type AddressGroup = 'home' | 'invoice'
const ADDRESS_PARTS = ['street', 'zip', 'city', 'country']

/** Which address a field is part of, for the parts an address check reads. */
function addressGroupOf(key: string): AddressGroup | null {
  const [group, ...rest] = key.split('_')
  if ((group !== 'home' && group !== 'invoice') || !ADDRESS_PARTS.includes(rest.join('_'))) {
    return null
  }
  return group
}

/**
 * One customer. Every field auto-saves on the keystroke after the last; the record stays
 * "incomplete" until salutation, last name and home address are known.
 */
export function CustomerDetailPage() {
  const { t } = useTranslation()
  const { id } = useParams({ from: '/app/customers/$id' })
  const customerId = Number(id)
  const client = useQueryClient()
  const navigate = useNavigate()

  const { default_country } = useOperatorConfig()
  const customer = useGetCustomer(customerId)
  const patients = useListPatients({ customer_id: customerId })
  const patchCustomer = usePatchCustomer()
  const addEmail = useAddCustomerEmail()
  const patchEmail = usePatchCustomerEmail()
  const deleteEmail = useDeleteCustomerEmail()
  /**
   * Per-row validation message, keyed by the address's id. The server is authoritative about
   * what an address may look like, and with several rows on screen its answer has to land on
   * the one it was about.
   */
  const [emailErrors, setEmailErrors] = useState<Record<number, string>>({})
  const archive = useArchiveCustomer()
  const unarchive = useUnarchiveCustomer()
  const createPatient = useCreatePatient()
  const newAppointment = useNewAppointment()
  /**
   * Addresses typed but not yet stored. A `customer_email` row cannot exist empty — the column
   * is NOT NULL and the table has no draft flag — so a new address lives here until it has a
   * value to save, and "E-Mail hinzufügen" adds one of these rather than storing anything.
   */
  const [draftEmails, setDraftEmails] = useState<{ email: string; email_type: EmailType }[]>([])
  const [draftError, setDraftError] = useState<string | null>(null)
  /** The stored address a removal is being confirmed for; its bin sits right beside its fields. */
  const [pendingEmailRemoval, setPendingEmailRemoval] = useState<CustomerEmail | null>(null)
  const [showInvoiceAddress, setShowInvoiceAddress] = useState(false)
  /** Addresses the vet changed on this visit to the page — the only ones worth checking. */
  const [edited, setEdited] = useState<Record<AddressGroup, boolean>>({
    home: false,
    invoice: false,
  })
  /** The address the vet is still typing in; it is checked once she has moved on. */
  const [typingIn, setTypingIn] = useState<AddressGroup | null>(null)
  /**
   * Bumped when a correction is taken over, to remount that address's fields: they are
   * uncontrolled, so a value set from outside shows only in a fresh input.
   */
  const [revision, setRevision] = useState<Record<AddressGroup, number>>({ home: 0, invoice: 0 })

  const store = (updated: Customer) => {
    client.setQueryData(getGetCustomerQueryKey(customerId), updated)
    void client.invalidateQueries({ queryKey: getListCustomersQueryKey() })
  }

  const autoSave = useAutoSave<Customer>({
    save: (patch) =>
      patchCustomer.mutateAsync({
        id: customerId,
        data: patch as Parameters<typeof patchCustomer.mutateAsync>[0]['data'],
      }),
    onSaved: store,
  })

  // Where a deleted draft leaves to: back the way the vet came, else the customer list.
  const leave = useGoBack({ to: '/customers' })

  if (customer.isPending) return <p className="text-sm text-ink-faint">{t('list.loading')}</p>
  if (!customer.data) return <p className="text-sm text-danger">{t('error.notFound')}</p>
  const record = customer.data
  const invoiceAddressVisible = showInvoiceAddress || record.has_invoice_address

  /**
   * Saves one stored address. `unchanged` short-circuits the blur that follows every focus,
   * so tabbing through the list does not fire a write per row.
   *
   * The server owns the validation, so its rejection is what the row shows — and it is cleared
   * on the next attempt rather than left to linger once the address is fixed.
   */
  const saveEmail = (
    id: number,
    data: { email?: string; email_type?: EmailType },
    unchanged?: string,
  ) => {
    if (data.email !== undefined && data.email === unchanged) return
    patchEmail.mutate(
      { id, data },
      {
        onSuccess: (updated) => {
          setEmailErrors((current) => {
            const { [id]: _removed, ...rest } = current
            return rest
          })
          store(updated)
        },
        onError: () => setEmailErrors((current) => ({ ...current, [id]: t('value.invalidEmail') })),
      },
    )
  }

  /**
   * Turns a typed draft row into a stored address, on blur — the same moment the rows above it
   * save. An empty row is left alone: the vet may have opened it and thought better of it, and
   * it costs nothing to leave sitting there.
   */
  const storeDraftEmail = (index: number) => {
    const draft = draftEmails[index]
    if (!draft || draft.email.trim() === '') return
    addEmail.mutate(
      { id: customerId, data: { email: draft.email, email_type: draft.email_type } },
      {
        onSuccess: (updated) => {
          setDraftError(null)
          // The address is one of the stored rows now, so its draft goes.
          setDraftEmails((rows) => rows.filter((_, i) => i !== index))
          store(updated)
        },
        onError: () => setDraftError(t('value.invalidEmail')),
      },
    )
  }

  /**
   * Text field bound to auto-save; the field error comes from the server.
   *
   * A field the *invoice* would still need is marked too, but as a warning rather than an error
   * (issues.md 20) — it is not a value the server rejected, it is one nobody has typed yet, and
   * the record itself is perfectly valid without it.
   */
  const field = (
    key: keyof Customer & string,
    label: string,
    options: { className?: string; fallback?: string } = {},
  ) => (
    <TextField
      label={label}
      defaultValue={(record[key] as string | null) ?? options.fallback ?? ''}
      error={autoSave.fieldErrors[key] ? t(autoSave.fieldErrors[key] ?? '') : undefined}
      warning={record.invoice_missing_fields.includes(key) ? t('record.notInvoiceable') : undefined}
      wrapperClassName={options.className}
      onChange={(event) => {
        autoSave.set({ [key]: event.target.value || null } as Partial<Customer>)
        const group = addressGroupOf(key)
        if (group && !edited[group]) setEdited((current) => ({ ...current, [group]: true }))
      }}
      onBlur={() => void autoSave.flush()}
    />
  )

  /** Focus entering and leaving an address, as a whole rather than field by field. */
  const addressFocus = (group: AddressGroup) => ({
    onFocus: () => setTypingIn(group),
    onBlur: (event: FocusEvent<HTMLFieldSetElement>) => {
      if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setTypingIn(null)
    },
  })

  /** Checked once typed, moved on from, and saved — so the stored address is the one asked about. */
  const checkActive = (group: AddressGroup) =>
    edited[group] && typingIn !== group && autoSave.state !== 'saving'

  const takeOver = async (group: AddressGroup, suggestion: AddressSuggestion) => {
    autoSave.set({
      [`${group}_street`]: suggestion.street,
      [`${group}_zip`]: suggestion.zip,
      [`${group}_city`]: suggestion.city,
    } as Partial<Customer>)
    await autoSave.flush()
    setRevision((current) => ({ ...current, [group]: current[group] + 1 }))
  }

  const displayName =
    [record.first_name, record.last_name].filter(Boolean).join(' ') || t('customers.new')

  return (
    <div className="mx-auto max-w-3xl">
      <PageHeader
        back={<BackLink to="/customers" label={t('customers.title')} />}
        title={displayName}
        actions={
          <>
            <SaveIndicator {...saveStatus(autoSave)} />
            {record.draft ? (
              <DeleteDraftButton
                name={displayName}
                onDelete={async () => {
                  await deleteCustomer(customerId)
                  await client.invalidateQueries({ queryKey: getListCustomersQueryKey() })
                  await leave()
                }}
              />
            ) : (
              <ArchiveButton
                archived={record.archived}
                name={displayName}
                onArchive={() => archive.mutate({ id: customerId }, { onSuccess: store })}
                onUnarchive={() => unarchive.mutate({ id: customerId }, { onSuccess: store })}
              />
            )}
          </>
        }
      >
        <span className="flex gap-1">
          <FromPhoneBadge customer={record} />
          <IncompleteBadge missing={record.missing_fields} />
          <ArchivedBadge archived={record.archived} />
        </span>
      </PageHeader>

      <WarningBanner className="mt-4" remark={record.warning_remark ?? ''} />

      <section className="mt-5 grid gap-4 rounded-card border border-line bg-surface p-4 sm:grid-cols-2">
        <SelectField
          label={t('field.salutation')}
          defaultValue={record.salutation ?? ''}
          onChange={(event) =>
            autoSave.set({ salutation: (event.target.value || null) as Salutation })
          }
        >
          <option value="">—</option>
          {SALUTATIONS.map((salutation) => (
            <option key={salutation} value={salutation}>
              {t(`salutation.${salutation}`)}
            </option>
          ))}
        </SelectField>
        {field('first_name', t('field.firstName'))}
        {field('last_name', t('field.lastName'), { className: 'sm:col-span-2' })}

        <fieldset className="border-0 p-0 sm:col-span-2">
          <legend className="eyebrow">{t('field.secondName')}</legend>
          <div className="mt-2 grid gap-4 sm:grid-cols-3">
            <SelectField
              label={t('field.salutation')}
              defaultValue={record.second_salutation ?? ''}
              onChange={(event) =>
                autoSave.set({
                  second_salutation: (event.target.value || null) as Salutation,
                })
              }
            >
              <option value="">—</option>
              {SALUTATIONS.map((salutation) => (
                <option key={salutation} value={salutation}>
                  {t(`salutation.${salutation}`)}
                </option>
              ))}
            </SelectField>
            {field('second_first_name', t('field.firstName'))}
            {field('second_last_name', t('field.lastName'))}
          </div>
        </fieldset>

        {/* The check sits outside the fieldset: taking over a correction is not typing in it. */}
        <div className="sm:col-span-2">
          <fieldset className="border-0 p-0" {...addressFocus('home')}>
            <legend className="eyebrow">{t('field.homeAddress')}</legend>
            <div key={revision.home} className="mt-2 grid gap-4 sm:grid-cols-4">
              {field('company', t('field.company'), { className: 'sm:col-span-4' })}
              {field('home_addon', t('field.addon'), { className: 'sm:col-span-4' })}
              {field('home_street', t('field.street'), { className: 'sm:col-span-4' })}
              {field('home_zip', t('field.zip'))}
              {field('home_city', t('field.city'), { className: 'sm:col-span-2' })}
              {field('home_country', t('field.country'), { fallback: default_country })}
            </div>
          </fieldset>
          <div className="mt-2 flex flex-wrap items-center justify-between gap-x-4 gap-y-1">
            <AddressCheck
              street={record.home_street}
              zip={record.home_zip}
              city={record.home_city}
              country={record.home_country ?? default_country}
              active={checkActive('home')}
              onApply={(suggestion) => void takeOver('home', suggestion)}
            />
            <MapsLink
              className="ml-auto"
              address={{
                street: record.home_street,
                zip: record.home_zip,
                city: record.home_city,
                country: record.home_country ?? default_country,
              }}
            />
          </div>
          {/* How to get there — parking, the gate, the flat at the back (2026-12-01): shown with
              the address on every appointment and on the phone. */}
          <NoteField
            label={t('field.addressNote')}
            addLabel={t('note.addAddress')}
            value={record.address_note}
            className="mt-2"
            onChange={(address_note) => autoSave.set({ address_note })}
            onCommit={() => void autoSave.flush()}
          />
        </div>

        <TextField
          label={t('field.phone')}
          defaultValue={record.phone_display ?? ''}
          error={autoSave.fieldErrors.phone ? t(autoSave.fieldErrors.phone ?? '') : undefined}
          inputMode="tel"
          onChange={(event) => autoSave.set({ phone: event.target.value || null })}
          onBlur={() => void autoSave.flush()}
        />
        <TextField
          label={t('field.mobile')}
          defaultValue={record.mobile_display ?? ''}
          error={autoSave.fieldErrors.mobile ? t(autoSave.fieldErrors.mobile ?? '') : undefined}
          inputMode="tel"
          onChange={(event) => autoSave.set({ mobile: event.target.value || null })}
          onBlur={() => void autoSave.flush()}
        />
        <NoteField
          label={t('field.warningRemark')}
          addLabel={t('warning.add')}
          value={record.warning_remark}
          className="sm:col-span-2"
          onChange={(warning_remark) => autoSave.set({ warning_remark })}
          onCommit={() => void autoSave.flush()}
        />

        {invoiceAddressVisible ? (
          <div className="sm:col-span-2">
            <fieldset className="border-0 p-0" {...addressFocus('invoice')}>
              <legend className="eyebrow">{t('field.invoiceAddress')}</legend>
              <div key={revision.invoice} className="mt-2 grid gap-4 sm:grid-cols-4">
                <SelectField
                  label={t('field.salutation')}
                  defaultValue={record.invoice_salutation ?? ''}
                  onChange={(event) =>
                    autoSave.set({
                      invoice_salutation: (event.target.value || null) as Salutation,
                    })
                  }
                >
                  <option value="">—</option>
                  {SALUTATIONS.map((salutation) => (
                    <option key={salutation} value={salutation}>
                      {t(`salutation.${salutation}`)}
                    </option>
                  ))}
                </SelectField>
                {field('invoice_company', t('field.company'), { className: 'sm:col-span-4' })}
                {field('invoice_first_name', t('field.firstName'))}
                {field('invoice_last_name', t('field.lastName'), { className: 'sm:col-span-2' })}
                {field('invoice_addon', t('field.addon'), { className: 'sm:col-span-4' })}
                {field('invoice_street', t('field.street'), { className: 'sm:col-span-4' })}
                {field('invoice_zip', t('field.zip'))}
                {field('invoice_city', t('field.city'), { className: 'sm:col-span-2' })}
                {field('invoice_country', t('field.country'), { fallback: default_country })}
              </div>
            </fieldset>
            <div className="mt-2">
              <AddressCheck
                street={record.invoice_street}
                zip={record.invoice_zip}
                city={record.invoice_city}
                country={record.invoice_country ?? default_country}
                active={checkActive('invoice')}
                onApply={(suggestion) => void takeOver('invoice', suggestion)}
              />
            </div>
          </div>
        ) : (
          <Button
            className="sm:col-span-2 sm:justify-self-start"
            onClick={() => setShowInvoiceAddress(true)}
          >
            <Plus className="size-4" />
            {t('field.invoiceAddress')}
          </Button>
        )}
      </section>

      <section className="mt-6">
        <h2 className="text-base">{t('customers.emails')}</h2>
        <ul className="mt-2 flex flex-col gap-2">
          {record.emails.map((email) => (
            <li
              key={email.id}
              className="flex flex-wrap items-end gap-2 rounded-card border border-line bg-surface px-3 py-2"
            >
              {/*
                Editable in place, and saved the way every other field on this page is: a typo
                in an address used to mean deleting the row and typing the whole thing again.
              */}
              <TextField
                label={t('field.email')}
                type="email"
                inputMode="email"
                defaultValue={email.email}
                wrapperClassName="min-w-48 flex-1"
                error={emailErrors[email.id]}
                onBlur={(event) => saveEmail(email.id, { email: event.target.value }, email.email)}
              />
              <SelectField
                label={t('field.emailType')}
                value={email.email_type}
                wrapperClassName="w-36"
                onChange={(event) =>
                  saveEmail(email.id, { email_type: event.target.value as EmailType })
                }
              >
                {EMAIL_TYPES.map((type) => (
                  <option key={type} value={type}>
                    {t(`emailType.${type}`)}
                  </option>
                ))}
              </SelectField>
              <Button
                size="icon"
                variant="ghost"
                aria-label={t('action.delete')}
                onClick={() => setPendingEmailRemoval(email)}
              >
                <Trash2 className="size-4 text-danger" />
              </Button>
            </li>
          ))}
        </ul>

        {draftEmails.map((draft, index) => (
          <div
            // Position is the only identity a row without an id has; the list is append-only
            // until the row is stored, so it is a stable one.
            // biome-ignore lint/suspicious/noArrayIndexKey: an unsaved row has no id yet
            key={index}
            className="mt-2 flex flex-wrap items-end gap-2 rounded-card border border-dashed border-line-strong bg-surface px-3 py-2"
          >
            <TextField
              label={t('field.email')}
              type="email"
              inputMode="email"
              // The row appears because the vet clicked "add", so it is where the cursor goes.
              autoFocus
              value={draft.email}
              wrapperClassName="min-w-48 flex-1"
              error={draftError ?? undefined}
              onChange={(event) =>
                setDraftEmails((rows) =>
                  rows.map((row, i) => (i === index ? { ...row, email: event.target.value } : row)),
                )
              }
              onBlur={() => storeDraftEmail(index)}
            />
            <SelectField
              label={t('field.emailType')}
              value={draft.email_type}
              wrapperClassName="w-36"
              onChange={(event) =>
                setDraftEmails((rows) =>
                  rows.map((row, i) =>
                    i === index ? { ...row, email_type: event.target.value as EmailType } : row,
                  ),
                )
              }
            >
              {EMAIL_TYPES.map((type) => (
                <option key={type} value={type}>
                  {t(`emailType.${type}`)}
                </option>
              ))}
            </SelectField>
            <Button
              size="icon"
              variant="ghost"
              aria-label={t('action.delete')}
              onClick={() => {
                setDraftError(null)
                setDraftEmails((rows) => rows.filter((_, i) => i !== index))
              }}
            >
              <Trash2 className="size-4 text-danger" />
            </Button>
          </div>
        ))}

        <Button
          className="mt-3"
          // Nothing to gain from two blank rows at once.
          disabled={draftEmails.some((row) => row.email.trim() === '')}
          onClick={() => setDraftEmails((rows) => [...rows, { email: '', email_type: 'private' }])}
        >
          <Plus className="size-4" />
          {t('customers.addEmail')}
        </Button>

        <ConfirmDialog
          open={pendingEmailRemoval !== null}
          onOpenChange={(open) => {
            if (!open) setPendingEmailRemoval(null)
          }}
          title={t('customers.removeEmail')}
          confirmLabel={t('action.delete')}
          busy={deleteEmail.isPending}
          onConfirm={() => {
            if (pendingEmailRemoval) {
              deleteEmail.mutate(
                { id: pendingEmailRemoval.id },
                {
                  onSuccess: () =>
                    client.invalidateQueries({ queryKey: getGetCustomerQueryKey(customerId) }),
                },
              )
            }
          }}
        >
          <p>{t('customers.removeEmailConfirm', { email: pendingEmailRemoval?.email ?? '' })}</p>
        </ConfirmDialog>
      </section>

      <section className="mt-6">
        <div className="flex items-center justify-between gap-3">
          <h2 className="text-base">{t('customers.patients')}</h2>
          <Button
            variant="accent"
            size="small"
            disabled={record.draft}
            onClick={() =>
              createPatient.mutate(
                { data: { customer_id: customerId } },
                {
                  onSuccess: async (patient) => {
                    await client.invalidateQueries({ queryKey: getListPatientsQueryKey() })
                    await navigate({
                      to: '/patients/$id',
                      params: { id: String(patient.id) },
                    })
                  },
                },
              )
            }
          >
            <Plus className="size-4" />
            {t('patients.new')}
          </Button>
        </div>
        <ul className="mt-2 flex flex-col gap-2">
          {(patients.data ?? []).map((patient) => (
            <li key={patient.id} className="flex items-stretch gap-2">
              <button
                type="button"
                onClick={() =>
                  void navigate({ to: '/patients/$id', params: { id: String(patient.id) } })
                }
                className="min-w-0 flex-1 rounded-card border border-line bg-surface px-3 py-2 text-left hover:bg-cream-soft"
              >
                <span className="font-medium text-ink">{patient.name ?? t('patients.new')}</span>
                <span className="ml-2 text-sm text-ink-soft">{patient.species ?? ''}</span>
              </button>
              {/* A visit for this animal alone — beside the row, not inside its button. An
                  incomplete animal cannot go on a visit yet. */}
              {patient.draft || record.draft || record.archived ? null : (
                <Button
                  variant="ghost"
                  size="icon"
                  className="self-center"
                  aria-label={t('appointments.newFor', { name: patient.name ?? '' })}
                  title={t('appointments.newFor', { name: patient.name ?? '' })}
                  disabled={newAppointment.pending}
                  onClick={() => newAppointment.open({ customerId, patientId: patient.id })}
                >
                  <CalendarPlus className="size-4" />
                </Button>
              )}
            </li>
          ))}
        </ul>
      </section>

      <CustomerAppointments customerId={customerId} canCreate={!record.draft && !record.archived} />
      <CustomerQuotes customerId={customerId} />
    </div>
  )
}

/**
 * Every appointment of this customer, newest first (issues.md) — what the vet reads before a
 * visit, and the way into one from the customer rather than from the day list.
 */
function CustomerAppointments({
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
        {!appointments.isPending && appointments.rows.length === 0 ? (
          <li className="rounded-card border border-dashed border-line-strong px-4 py-6 text-center text-sm text-ink-faint">
            {t('list.empty')}
          </li>
        ) : null}
      </ul>
      <LoadMore list={appointments} />
    </section>
  )
}
