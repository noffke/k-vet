import { useQueryClient } from '@tanstack/react-query'
import { useBlocker, useNavigate, useSearch } from '@tanstack/react-router'
import { Trash2 } from 'lucide-react'
import { type FocusEvent, useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'
import {
  createCustomer,
  getListCustomerQuotesQueryKey,
  listTemplateItems,
  patchCustomer,
  quoteDistance,
  useGetCustomer,
} from '@/api/generated/endpoints'
import type {
  PickerItem,
  Quote,
  QuoteDistanceRequest,
  QuoteLine,
  Template,
} from '@/api/generated/model'
import { AddressCheck } from '@/components/AddressCheck'
import { ConfirmDialog } from '@/components/ConfirmDialog'
import { CustomerPicker } from '@/components/CustomerPicker'
import { ItemPicker } from '@/components/ItemPicker'
import { MapsLink } from '@/components/MapsLink'
import { PageHeader } from '@/components/PageHeader'
import { PositionList } from '@/components/PositionRow'
import { SaveIndicator } from '@/components/SaveIndicator'
import { Button } from '@/components/ui/button'
import { TextAreaField, TextField } from '@/components/ui/field'
import { useKmToast } from '@/features/treatments/kmToast'
import { useOperatorConfig } from '@/lib/config'
import { refusalText } from '@/lib/dispense'
import { useLocaleFormat } from '@/lib/locale'
import { addressLine } from '@/lib/maps'
import { saveStatus } from '@/lib/saveState'
import { cn } from '@/lib/utils'
import { type KeepChoice, KeepQuoteDialog } from './KeepQuoteDialog'
import { OpenQuotes } from './OpenQuotes'
import { QuoteLineCard } from './QuoteLineCard'
import {
  addPositions,
  destinationKey,
  type EditableLine,
  hasContent,
  removeLine,
  setAddress,
  setCustomer,
  updateLine,
} from './quoteState'
import { useQuoteDraft } from './useQuoteDraft'

/** The line a server refusal names: `lines.3.quantity` is the fourth. */
function refusedLine(
  fieldErrors: Record<string, string>,
): { index: number; message: string } | null {
  for (const [field, message] of Object.entries(fieldErrors)) {
    const match = /^lines\.(\d+)\./.exec(field)
    if (match) return { index: Number(match[1]), message }
  }
  return null
}

/**
 * Preisauskunft: a caller asks what a treatment would cost. The vet puts the positions
 * together — for a customer, or for an address when the caller is new — and reads off the
 * gross total. Saved as she types (migration 0032): a quote with a customer is kept on their
 * page; one without stays open, and leaving it asks whether to keep or discard it.
 */
export function QuotePage() {
  const { id } = useSearch({ from: '/app/quote' })
  // One editor per quote, except that a new one goes on when its first save gives it an id.
  const shown = useRef({ id, key: 0 })
  const made = useRef<number | undefined>(undefined)
  if (shown.current.id !== id) {
    const continues = shown.current.id === undefined && id === made.current
    shown.current = { id, key: shown.current.key + (continues ? 0 : 1) }
  }
  return (
    <QuoteEditor
      key={shown.current.key}
      id={id}
      onMade={(created) => {
        made.current = created
      }}
    />
  )
}

function QuoteEditor({ id, onMade }: { id: number | undefined; onMade: (id: number) => void }) {
  const { t } = useTranslation()
  const { money, quantity: formatQuantity } = useLocaleFormat()
  const { maps_enabled: mapsEnabled, default_country: defaultCountry } = useOperatorConfig()
  const kmToast = useKmToast()
  const client = useQueryClient()
  const navigate = useNavigate()
  const onPage = useRef(true)
  useEffect(() => {
    onPage.current = true
    return () => {
      onPage.current = false
    }
  }, [])

  const quote = useQuoteDraft(id, (created) => {
    onMade(created)
    // Stored while the vet was leaving: the address is another page's already.
    if (onPage.current) {
      void navigate({ to: '/quote', search: { id: created }, replace: true })
    }
  })
  const { draft, draftRef, answer, edit, setDraft, autoSave } = quote
  const [confirmDelete, setConfirmDelete] = useState(false)
  /** Set before a navigation that must not ask — after the quote was just deleted. */
  const skipBlock = useRef(false)

  const kept = answer ? !answer.draft : false
  /** Still open — no customer — with positions on it: leaving asks keep or discard. */
  const open = draft.customerId === null && draft.lines.length > 0 && !kept
  const blocker = useBlocker({
    shouldBlockFn: ({ next }) => {
      if (skipBlock.current) {
        skipBlock.current = false
        return false
      }
      // The session is over: nothing can be kept or discarded before signing in again.
      if (!open || next.pathname === '/login') return false
      const nextId = (next.search as { id?: number }).id
      const own = quote.quoteId.current
      return !(next.pathname === '/quote' && nextId !== undefined && nextId === own)
    },
    // Closing the tab loses nothing: the quote is saved and listed as open.
    enableBeforeUnload: false,
    withResolver: true,
  })

  const destination = destinationKey(draft)
  const customer = useGetCustomer(draft.customerId ?? 0, {
    query: { enabled: draft.customerId !== null },
  })
  const refusal = refusedLine(autoSave.fieldErrors)
  /** A line's price, once the answer is about the same position at the same place. */
  const pricedLine = (index: number, line: EditableLine): QuoteLine | undefined => {
    const candidate = answer?.lines[index]
    return candidate && candidate.id === line.id && candidate.kind === line.kind
      ? candidate
      : undefined
  }

  // Wegegeld kilometres: asked once per line and destination, never over the vet's own.
  // biome-ignore lint/correctness/useExhaustiveDependencies: `edit` and `kmToast` are recreated each render and change nothing about what to ask
  useEffect(() => {
    if (!destination) return
    const body: QuoteDistanceRequest =
      draft.customerId !== null
        ? { customer_id: draft.customerId }
        : { ...draft.address, country: defaultCountry }
    draft.lines.forEach((line, index) => {
      const candidate = answer?.lines[index]
      const travel = candidate?.id === line.id && candidate.travel_expenses
      if (!travel || line.kmTyped || line.kmFor === destination) return
      // The kilometres of another destination are no answer for this one.
      edit((current) => updateLine(current, line.key, { kmFor: destination, km: null }), 'lines')
      quoteDistance(body)
        .then(({ km_suggestion: suggestion }) => {
          const current = draftRef.current.lines.find((entry) => entry.key === line.key)
          // Moved on meanwhile — another destination, or typed over: this answer is stale.
          if (!current || current.kmFor !== destination || current.kmTyped) return
          if (suggestion?.km) {
            const km = suggestion.km
            edit((state) => updateLine(state, line.key, { km }), 'lines')
          }
          kmToast(suggestion, candidate.name)
        })
        .catch(() => toast.error(t('quote.distanceFailed')))
    })
  }, [destination, draft, answer, defaultCountry, t])

  // The line just picked keeps its values open, its quantity focused; Enter goes back to the
  // search. Its key is made in the draft's update, so it is found by what was there before.
  const [newestKey, setNewestKey] = useState<string | null>(null)
  const keysBeforePick = useRef<Set<string> | null>(null)
  const search = useRef<HTMLInputElement | null>(null)
  useEffect(() => {
    const before = keysBeforePick.current
    if (!before) return
    const added = draft.lines.find((line) => !before.has(line.key))
    if (!added) return
    keysBeforePick.current = null
    setNewestKey(added.key)
  }, [draft.lines])

  const pick = (item: PickerItem) => {
    keysBeforePick.current = new Set(draftRef.current.lines.map((line) => line.key))
    edit(
      (current) =>
        addPositions(current, [
          {
            kind: item.kind,
            id: item.id,
            name: item.name,
            // A drug starts at what it allows — one unit, else one step.
            quantity: item.kind === 'drug_packaging' ? item.rule.preset : undefined,
          },
        ]),
      'lines',
    )
  }

  const pickGroup = async (template: Template) => {
    setNewestKey(null)
    const items = await listTemplateItems(template.id)
    edit(
      (current) =>
        addPositions(
          current,
          items.flatMap((item) => {
            const id = item.kind === 'drug_packaging' ? item.drug_packaging_id : item.service_id
            return id == null
              ? []
              : [{ kind: item.kind, id, name: item.name, quantity: item.quantity }]
          }),
        ),
      'lines',
    )
    toast(t('quote.groupAdded', { count: items.length, name: template.name ?? '' }))
  }

  /** Leaving the typed address, as a whole: now it may be asked about. */
  const leaveAddress = (event: FocusEvent<HTMLFieldSetElement>) => {
    if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
      setDraft((current) => ({ ...current, addressDone: true }))
    }
  }

  /** The customer made for keeping it, should storing the quote then fail: not made twice. */
  const madeCustomer = useRef<number | null>(null)

  /** Whether the quote is kept as chosen; said when it is not. */
  const keep = async (choice: KeepChoice): Promise<boolean> => {
    let customerId = draftRef.current.customerId
    if (choice.customer.kind === 'existing') {
      customerId = choice.customer.id
    } else if (choice.customer.kind === 'new') {
      madeCustomer.current ??= (await createCustomer()).id
      customerId = madeCustomer.current
      const { street, zip, city } = draftRef.current.address
      await patchCustomer(customerId, {
        salutation: choice.customer.salutation,
        first_name: choice.customer.firstName.trim() || null,
        last_name: choice.customer.lastName.trim() || null,
        home_street: street.trim() || null,
        home_zip: zip.trim() || null,
        home_city: city.trim() || null,
      })
    }
    const stored = await quote.store({ ...draftRef.current, customerId, name: choice.name })
    if (!stored) return false
    if (customerId !== null) {
      void client.invalidateQueries({ queryKey: getListCustomerQuotesQueryKey(customerId) })
    }
    toast(t('quote.kept'))
    return true
  }

  /** Runs what a dialog asked for; `false` — and said — when it did not work out. */
  const attempt = async (action: () => Promise<boolean | void>): Promise<boolean> => {
    try {
      if ((await action()) !== false) return true
    } catch {
      // Said below, like a save that was not stored.
    }
    toast.error(t('save.failed'))
    return false
  }

  const home = customer.data
    ? {
        street: customer.data.home_street,
        zip: customer.data.home_zip,
        city: customer.data.home_city,
        country: customer.data.home_country ?? defaultCountry,
      }
    : null
  const customerName =
    answer?.customer_name ??
    ([customer.data?.first_name, customer.data?.last_name].filter(Boolean).join(' ') || null)

  // Nothing to type into before the stored quote is there: it would replace what was typed.
  if (!quote.loaded) {
    return quote.loadFailed ? (
      <div className="flex flex-col items-start gap-3" role="alert">
        <p className="text-sm text-danger">{t('list.error')}</p>
        <Button onClick={quote.reload}>{t('save.retry')}</Button>
      </div>
    ) : (
      <p className="text-sm text-ink-faint">{t('list.loading')}</p>
    )
  }

  return (
    <div className="mx-auto max-w-5xl">
      <PageHeader
        title={t('quote.title')}
        actions={
          <>
            {id !== undefined ? <SaveIndicator {...saveStatus(autoSave)} error={null} /> : null}
            {id !== undefined || hasContent(draft) ? (
              <Button onClick={() => void navigate({ to: '/quote', search: {} })}>
                {t('quote.new')}
              </Button>
            ) : null}
            {id !== undefined ? (
              <Button variant="danger" onClick={() => setConfirmDelete(true)}>
                <Trash2 className="size-4" />
                {t('action.delete')}
              </Button>
            ) : null}
          </>
        }
      >
        <p className="text-sm text-ink-soft">{t('quote.intro')}</p>
      </PageHeader>

      <section className="mt-5 grid gap-3 rounded-card border border-line bg-surface p-4 sm:grid-cols-2">
        <TextField
          label={t('quote.name')}
          value={draft.name}
          placeholder={t('quote.namePlaceholder')}
          onChange={(event) => {
            const name = event.target.value
            edit((current) => ({ ...current, name }), 'fields')
          }}
        />
        <TextAreaField
          label={t('quote.note')}
          value={draft.note}
          wrapperClassName="sm:col-span-2"
          onChange={(event) => {
            const note = event.target.value
            edit((current) => ({ ...current, note }), 'fields')
          }}
        />
      </section>

      <section className="mt-4 rounded-card border border-line bg-surface p-4">
        <p className="eyebrow">{t('quote.forWhom')}</p>
        <p className="mt-0.5 mb-2 text-xs text-ink-faint">{t('quote.forWhomHint')}</p>
        <CustomerPicker
          customerId={draft.customerId}
          customerName={customerName}
          // A kept quote stays its customer's.
          locked={kept}
          onPick={(customerId) => edit((current) => setCustomer(current, customerId), 'fields')}
          onClear={() => edit((current) => setCustomer(current, null), 'fields')}
        />
        {home ? (
          <MapsLink className="mt-1.5" address={home}>
            {addressLine(home)}
          </MapsLink>
        ) : null}

        {draft.customerId !== null ? null : (
          <>
            <fieldset className="mt-4 border-0 p-0" onBlur={leaveAddress}>
              <legend className="text-xs font-semibold text-ink-soft">
                {t('quote.addressLegend')}
              </legend>
              <div className="mt-2 grid gap-3 sm:grid-cols-4">
                <TextField
                  label={t('field.street')}
                  value={draft.address.street}
                  wrapperClassName="sm:col-span-4"
                  autoComplete="off"
                  onChange={(event) => {
                    const street = event.target.value
                    edit((current) => setAddress(current, { ...current.address, street }), 'fields')
                  }}
                />
                <TextField
                  label={t('field.zip')}
                  value={draft.address.zip}
                  inputMode="numeric"
                  autoComplete="off"
                  onChange={(event) => {
                    const zip = event.target.value
                    edit((current) => setAddress(current, { ...current.address, zip }), 'fields')
                  }}
                />
                <TextField
                  label={t('field.city')}
                  value={draft.address.city}
                  wrapperClassName="sm:col-span-3"
                  autoComplete="off"
                  onChange={(event) => {
                    const city = event.target.value
                    edit((current) => setAddress(current, { ...current.address, city }), 'fields')
                  }}
                />
              </div>
            </fieldset>
            <div className="mt-2">
              <AddressCheck
                street={draft.address.street}
                zip={draft.address.zip}
                city={draft.address.city}
                country={defaultCountry}
                active={draft.addressDone}
                onApply={(suggestion) =>
                  edit(
                    (current) => ({
                      ...setAddress(current, {
                        street: suggestion.street,
                        zip: suggestion.zip,
                        city: suggestion.city,
                      }),
                      addressDone: true,
                    }),
                    'fields',
                  )
                }
              />
            </div>
          </>
        )}
      </section>

      <section className="mt-6">
        <h2 className="text-sm font-semibold text-ink">{t('quote.positions')}</h2>
        {draft.lines.length > 0 ? (
          <PositionList label={t('quote.positions')}>
            {draft.lines.map((line, index) => (
              <QuoteLineCard
                key={line.key}
                newest={line.key === newestKey}
                onReturnToSearch={() => search.current?.focus()}
                line={line}
                priced={pricedLine(index, line)}
                error={
                  refusal?.index === index
                    ? refusalText(
                        refusal.message,
                        pricedLine(index, line)?.today_rule,
                        pricedLine(index, line)?.unit,
                        t,
                        formatQuantity,
                      )
                    : undefined
                }
                canLookUp={mapsEnabled && destination !== null}
                onChange={(patch) =>
                  edit((current) => updateLine(current, line.key, patch), 'lines')
                }
                onLookUp={() =>
                  edit(
                    (current) =>
                      updateLine(current, line.key, { km: null, kmTyped: false, kmFor: null }),
                    'lines',
                  )
                }
                onRemove={() => edit((current) => removeLine(current, line.key), 'lines')}
              />
            ))}
          </PositionList>
        ) : (
          <p className="mt-2 rounded-card border border-dashed border-line px-3 py-6 text-center text-sm text-ink-faint">
            {t('quote.empty')}
          </p>
        )}
        {/* Under the list: a picked position appears right above the search it came from. */}
        <div className="mt-3">
          <ItemPicker
            onPick={pick}
            inputRef={search}
            onPickTemplate={(template) => void pickGroup(template)}
          />
        </div>
      </section>

      {draft.lines.length > 0 ? (
        <section
          aria-label={t('quote.total')}
          className={cn(
            'sticky z-10 mt-4 rounded-card border border-line-strong bg-cream p-4 shadow-sm',
            // Above the phone's tab bar; on the laptop just off the bottom edge.
            'bottom-[calc(4.25rem+env(safe-area-inset-bottom))] sm:bottom-4',
          )}
        >
          <div className="flex items-baseline justify-between gap-3">
            <span className="eyebrow">{t('quote.total')}</span>
            <span className="numeric text-2xl font-semibold text-ink" aria-live="polite">
              {answer ? money(answer.total_gross) : '—'}
            </span>
          </div>
          {answer ? <TotalDetails quote={answer} /> : null}
          {autoSave.state === 'error' && !refusal ? (
            <p className="mt-1 text-xs text-danger" role="alert">
              {t('quote.failed')}
            </p>
          ) : null}
        </section>
      ) : null}

      <OpenQuotes exclude={id} />

      <KeepQuoteDialog
        open={blocker.status === 'blocked'}
        name={draft.name}
        customerId={draft.customerId}
        address={draft.address}
        onKeep={async (choice) => {
          if (await attempt(() => keep(choice))) blocker.proceed?.()
        }}
        onDiscard={async () => {
          if (await attempt(quote.discard)) blocker.proceed?.()
        }}
        onCancel={() => blocker.reset?.()}
      />
      <ConfirmDialog
        open={confirmDelete}
        onOpenChange={setConfirmDelete}
        title={t('quote.deleteTitle')}
        confirmLabel={t('action.delete')}
        onConfirm={async () => {
          if (!(await attempt(quote.discard))) return
          setConfirmDelete(false)
          skipBlock.current = true
          await navigate({ to: '/quote', search: {} })
        }}
      >
        <p className="text-sm text-ink-soft">{t('quote.deleteBody')}</p>
      </ConfirmDialog>
    </div>
  )
}

/** Net and VAT under the total, and today's total where prices have moved since. */
function TotalDetails({ quote }: { quote: Quote }) {
  const { t } = useTranslation()
  const { money, percent } = useLocaleFormat()
  return (
    <>
      <p className="numeric mt-1 text-right text-xs text-ink-soft">
        {[
          t('quote.net', { amount: money(quote.total_net) }),
          ...quote.vat_groups.map((group) =>
            t('quote.vatGroup', { rate: percent(group.vat_percent), amount: money(group.vat) }),
          ),
        ].join(' · ')}
      </p>
      {quote.prices_changed ? (
        <p className="numeric mt-1 text-right text-xs font-semibold text-rust">
          {t('quote.todayTotal', { amount: money(quote.today_total_gross) })}
        </p>
      ) : null}
    </>
  )
}
