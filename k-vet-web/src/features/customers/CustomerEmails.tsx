import { useQueryClient } from '@tanstack/react-query'
import { Plus, Trash2 } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import {
  getGetCustomerQueryKey,
  useAddCustomerEmail,
  useDeleteCustomerEmail,
  usePatchCustomerEmail,
} from '@/api/generated/endpoints'
import type { Customer, CustomerEmail, EmailType } from '@/api/generated/model'
import { ConfirmDialog } from '@/components/ConfirmDialog'
import { Button } from '@/components/ui/button'
import { SelectField, TextField } from '@/components/ui/field'

const EMAIL_TYPES: EmailType[] = ['private', 'work', 'other']

/** The customer's e-mail addresses, each a row stored on its own. */
export function CustomerEmails({
  customer,
  onStored,
}: {
  customer: Customer
  /** The customer as the server answered an address's change. */
  onStored: (updated: Customer) => void
}) {
  const { t } = useTranslation()
  const client = useQueryClient()
  const customerId = customer.id
  const addEmail = useAddCustomerEmail()
  const patchEmail = usePatchCustomerEmail()
  const deleteEmail = useDeleteCustomerEmail()
  /**
   * Per-row validation message, keyed by the address's id. The server is authoritative about
   * what an address may look like, and with several rows on screen its answer has to land on
   * the one it was about.
   */
  const [emailErrors, setEmailErrors] = useState<Record<number, string>>({})
  /**
   * Addresses typed but not yet stored. A `customer_email` row cannot exist empty — the column
   * is NOT NULL and the table has no draft flag — so a new address lives here until it has a
   * value to save, and "E-Mail hinzufügen" adds one of these rather than storing anything.
   */
  const [draftEmails, setDraftEmails] = useState<{ email: string; email_type: EmailType }[]>([])
  const [draftError, setDraftError] = useState<string | null>(null)
  /** The stored address a removal is being confirmed for; its bin sits right beside its fields. */
  const [pendingEmailRemoval, setPendingEmailRemoval] = useState<CustomerEmail | null>(null)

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
          onStored(updated)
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
          onStored(updated)
        },
        onError: () => setDraftError(t('value.invalidEmail')),
      },
    )
  }

  return (
    <section className="mt-6">
      <h2 className="text-base">{t('customers.emails')}</h2>
      <ul className="mt-2 flex flex-col gap-2">
        {customer.emails.map((email) => (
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
  )
}
