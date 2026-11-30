import { Link } from '@tanstack/react-router'
import { Command } from 'cmdk'
import { ChevronRight, Plus, UserRound, X } from 'lucide-react'
import type { ReactNode } from 'react'
import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useListCustomers } from '@/api/generated/endpoints'
import { Button } from '@/components/ui/button'
import { unmarkCmdkInput } from '@/lib/cmdk'
import { cn } from '@/lib/utils'

const SEARCH_DEBOUNCE_MS = 200

interface CustomerPickerProps {
  /** The customer currently chosen, if any. */
  customerId: number | null
  /** Shown instead of the search box once one is chosen. */
  customerName: string | null
  onPick: (customerId: number) => void
  onClear: () => void
  /** Once a treatment exists the answer is settled — changing it would move its animals. */
  locked?: boolean | undefined
  /**
   * Offers "Neuer Kunde …" at the foot of the list, called with what was typed — for a caller
   * who is not a customer yet. Without it the picker only chooses.
   */
  onCreate?: ((term: string) => void) | undefined
  /** The chosen customer's name leads to their page — not from a quote, which guards leaving. */
  link?: boolean | undefined
  /** Under the chosen customer's name: where they live, as the appointment's drive there. */
  detail?: ReactNode
}

/**
 * Whose visit an appointment is.
 *
 * It has to be answered before animals can be attached, because it is what limits them to one
 * customer (FR-027, issues.md 7) — an appointment with no customer used to offer every animal
 * in the practice until the first was picked.
 */
export function CustomerPicker({
  customerId,
  customerName,
  onPick,
  onClear,
  locked,
  onCreate,
  link,
  detail,
}: CustomerPickerProps) {
  const { t } = useTranslation()
  const [term, setTerm] = useState('')
  const [debounced, setDebounced] = useState('')

  useEffect(() => {
    const timer = setTimeout(() => setDebounced(term), SEARCH_DEBOUNCE_MS)
    return () => clearTimeout(timer)
  }, [term])

  const customers = useListCustomers(
    { q: debounced || undefined },
    { query: { enabled: customerId === null } },
  )
  const options = (customers.data ?? []).filter((customer) => !customer.draft)

  if (customerId !== null) {
    const name = customerName ?? '—'
    // One customer, one block: the name — a way to their page where that makes sense — and
    // what belongs to them under it. A chip read as one of several (2026-11-30).
    return (
      <div className="flex items-start gap-2.5 rounded-card border border-line bg-surface py-1.5 pr-1.5 pl-3">
        <UserRound className="mt-3 size-4 shrink-0 text-rust sm:mt-2" aria-hidden />
        <div className="min-w-0 flex-1 py-0.5">
          {link ? (
            <Link
              to="/customers/$id"
              params={{ id: String(customerId) }}
              className="inline-flex min-h-11 items-center gap-0.5 font-semibold text-rust [overflow-wrap:anywhere] hover:underline sm:min-h-9"
            >
              {name}
              <ChevronRight className="size-4 shrink-0" aria-hidden />
            </Link>
          ) : (
            <p className="flex min-h-11 items-center font-semibold text-ink [overflow-wrap:anywhere] sm:min-h-9">
              {name}
            </p>
          )}
          {detail}
        </div>
        {locked ? null : (
          // It takes the customer off the record; it does not delete the customer. Calling
          // it "Löschen" told a screen reader otherwise, and put a second button of that
          // name beside the one that really does delete.
          <Button size="icon" variant="ghost" aria-label={t('action.remove')} onClick={onClear}>
            <X className="size-4" />
          </Button>
        )}
      </div>
    )
  }

  return (
    <Command shouldFilter={false} className="rounded-card border border-line-strong bg-surface">
      <Command.Input
        ref={unmarkCmdkInput}
        value={term}
        onValueChange={setTerm}
        placeholder={t('appointments.pickCustomer')}
        className={cn(
          'w-full rounded-t-card border-b border-line bg-transparent px-3 py-2.5 text-ink',
          'placeholder:text-ink-faint focus:outline-none',
        )}
      />
      <Command.List className="max-h-48 overflow-y-auto p-1">
        <Command.Empty className="px-2 py-3 text-sm text-ink-faint">
          {t('list.empty')}
        </Command.Empty>
        {/* With "Neuer Kunde …" there is always an item, so cmdk's empty line never shows. */}
        {onCreate && customers.isSuccess && options.length === 0 ? (
          <p className="px-2 py-2 text-sm text-ink-faint">{t('list.empty')}</p>
        ) : null}
        {options.map((customer) => (
          <Command.Item
            key={customer.id}
            value={String(customer.id)}
            onSelect={() => {
              setTerm('')
              onPick(customer.id)
            }}
            className="flex cursor-pointer items-center justify-between gap-2 rounded-control px-2 py-2 text-sm text-ink data-[selected=true]:bg-cream-soft"
          >
            <span>{[customer.first_name, customer.last_name].filter(Boolean).join(' ')}</span>
            <span className="text-xs text-ink-faint">{customer.home_city ?? ''}</span>
          </Command.Item>
        ))}
        {onCreate ? (
          // Last, so Enter still takes the first match; held at the foot of the scrolling list
          // so it is in reach without scrolling through every customer first.
          <Command.Item
            value="new-customer"
            onSelect={() => {
              const typed = term.trim()
              setTerm('')
              onCreate(typed)
            }}
            className="sticky bottom-0 mt-1 flex min-h-11 cursor-pointer sm:min-h-9 items-center gap-2 rounded-control border-t border-line bg-surface px-2 py-2 text-sm font-semibold text-rust data-[selected=true]:bg-cream-soft"
          >
            <Plus className="size-4" aria-hidden />
            {t('customers.newEntry')}
          </Command.Item>
        ) : null}
      </Command.List>
    </Command>
  )
}
