import { useQueryClient } from '@tanstack/react-query'
import { useParams } from '@tanstack/react-router'
import { Plus } from 'lucide-react'
import { type FocusEvent, useState } from 'react'
import { useTranslation } from 'react-i18next'
import {
  deleteCustomer,
  getGetCustomerQueryKey,
  getListCustomersQueryKey,
  useArchiveCustomer,
  useGetCustomer,
  usePatchCustomer,
  useUnarchiveCustomer,
} from '@/api/generated/endpoints'
import type { AddressSuggestion, Customer, Salutation } from '@/api/generated/model'
import { AddressCheck } from '@/components/AddressCheck'
import { ArchiveButton } from '@/components/ArchiveButton'
import { BackLink } from '@/components/BackLink'
import { DeleteDraftButton } from '@/components/DeleteDraftButton'
import { MapsLink } from '@/components/MapsLink'
import { NoteField } from '@/components/NoteField'
import { PageHeader } from '@/components/PageHeader'
import { ArchivedBadge, FromPhoneBadge, IncompleteBadge } from '@/components/RecordBadges'
import { RecordState } from '@/components/RecordState'
import { SaveIndicator } from '@/components/SaveIndicator'
import { Button } from '@/components/ui/button'
import { SelectField, TextField } from '@/components/ui/field'
import { WarningBanner } from '@/components/WarningBanner'
import { useAutoSave } from '@/lib/autosave'
import { useOperatorConfig } from '@/lib/config'
import { saveStatus } from '@/lib/saveState'
import { useGoBack } from '@/lib/trail'
import { CustomerQuotes } from '../quote/CustomerQuotes'
import { CustomerAppointments } from './CustomerAppointments'
import { CustomerEmails } from './CustomerEmails'
import { CustomerPatients } from './CustomerPatients'

const SALUTATIONS: Salutation[] = ['frau', 'herr', 'familie']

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

  const { default_country } = useOperatorConfig()
  const customer = useGetCustomer(customerId)
  const patchCustomer = usePatchCustomer()
  const archive = useArchiveCustomer()
  const unarchive = useUnarchiveCustomer()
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

  if (!customer.data) return <RecordState query={customer} />
  const record = customer.data
  const invoiceAddressVisible = showInvoiceAddress || record.has_invoice_address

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

      <CustomerEmails customer={record} onStored={store} />
      <CustomerPatients customer={record} />
      <CustomerAppointments customerId={customerId} canCreate={!record.draft && !record.archived} />
      <CustomerQuotes customerId={customerId} />
    </div>
  )
}
