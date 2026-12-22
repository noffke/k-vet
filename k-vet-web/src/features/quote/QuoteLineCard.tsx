import { Pill, RefreshCw, Stethoscope } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { QuoteLine } from '@/api/generated/model'
import { NumberInput } from '@/components/NumberInput'
import { PositionRow } from '@/components/PositionRow'
import { ValueCell } from '@/components/ValueCell'
import { dispenseBreakdown, dispenseRuleText } from '@/lib/dispense'
import { useLocaleFormat } from '@/lib/locale'
import { cn } from '@/lib/utils'
import type { EditableLine } from './quoteState'

interface QuoteLineCardProps {
  line: EditableLine
  /** The server's price for it; absent while it is being asked. */
  priced: QuoteLine | undefined
  error: string | undefined
  canLookUp: boolean
  /** The line just picked: marked, and a drug's quantity open and focused. */
  newest: boolean
  /** Enter in the newest line's value: back to the search. */
  onReturnToSearch: () => void
  onChange: (patch: Partial<EditableLine>) => void
  /** Asks for the kilometres again. */
  onLookUp: () => void
  onRemove: () => void
}

type QuoteCell = 'quantity' | 'factor' | 'km'

/** One position of the quote: one line — what it is, how much, what it costs — the rest behind. */
export function QuoteLineCard({
  line,
  priced,
  error,
  canLookUp,
  newest,
  onReturnToSearch,
  onChange,
  onLookUp,
  onRemove,
}: QuoteLineCardProps) {
  const { t } = useTranslation()
  const { money, percent, unitPrice, quantity, amount, unitName } = useLocaleFormat()
  const [editing, setEditing] = useState<QuoteCell | null>(null)
  const Icon = line.kind === 'drug_packaging' ? Pill : Stethoscope
  const rule = priced?.today_rule ?? priced?.dispense?.rule
  const travel = priced?.travel_expenses ?? false
  // The drug just picked opens its quantity and takes the focus; a service mostly stays 1 × at
  // 100 % (2026-11-22), so the search keeps it for the next position.
  const typed = newest && line.kind !== 'service'
  const isOpen = (cell: QuoteCell) => typed || editing === cell
  const closeCell = (cell: QuoteCell) => () =>
    setEditing((current) => (current === cell ? null : current))
  const breakdown = priced?.dispense
    ? dispenseBreakdown(priced.dispense, priced.unit, t, { quantity, money, unitPrice })
    : null
  const factor = line.factor ?? priced?.factor ?? null
  const typing = isOpen('quantity') || isOpen('factor') || isOpen('km')
  const meta = priced
    ? `${priced.got_number ? `GOT ${priced.got_number} · ` : ''}${percent(priced.vat_percent)} ${t('field.vat')}`
    : null

  return (
    <PositionRow
      icon={
        <Icon
          className={cn(
            'size-4 shrink-0',
            line.kind === 'drug_packaging' ? 'text-rust' : 'text-ink-soft',
          )}
          aria-hidden
        />
      }
      name={priced?.name ?? line.name}
      newest={newest}
      quantity={
        travel ? (
          <ValueCell
            label={t('field.km')}
            display={line.km != null ? `${quantity(line.km)} km` : t('treatments.kmMissingShort')}
            missing={line.km == null}
            value={line.km}
            unit="km"
            open={isOpen('km')}
            onOpen={() => setEditing('km')}
            onClose={closeCell('km')}
            autoFocus={typed}
            onEnter={typed ? onReturnToSearch : undefined}
            onChange={(value) => onChange({ km: value, kmTyped: value !== null })}
            action={
              canLookUp
                ? {
                    label: t('treatments.recomputeKm'),
                    icon: <RefreshCw className="size-4" />,
                    onClick: onLookUp,
                  }
                : undefined
            }
          />
        ) : (
          <ValueCell
            label={t('field.quantity')}
            display={
              line.kind === 'service'
                ? `${quantity(line.quantity)} ×`
                : amount(line.quantity, priced?.unit)
            }
            value={line.quantity}
            unit={line.kind === 'service' ? undefined : unitName(priced?.unit, line.quantity)}
            open={isOpen('quantity')}
            onOpen={() => setEditing('quantity')}
            onClose={closeCell('quantity')}
            autoFocus={typed}
            onEnter={typed ? onReturnToSearch : undefined}
            onChange={(value) => value && onChange({ quantity: value })}
          />
        )
      }
      factor={
        line.kind === 'service' ? (
          <ValueCell
            label={t('field.factor')}
            display={percent(factor)}
            value={factor}
            decimals={3}
            unit="%"
            open={isOpen('factor')}
            onOpen={() => setEditing('factor')}
            onClose={closeCell('factor')}
            onEnter={typed ? onReturnToSearch : undefined}
            onChange={(value) => onChange({ factor: value })}
          />
        ) : null
      }
      amount={priced ? money(priced.line_gross) : '—'}
      // While a value is typed: the steps, how it bills, and GOT and VAT — said here once.
      hint={
        typing && priced ? (
          <span className="numeric">
            {[
              !travel && rule ? dispenseRuleText(rule, priced.unit, t, quantity) : null,
              breakdown,
              meta,
            ]
              .filter(Boolean)
              .join(' · ')}
          </span>
        ) : undefined
      }
      notice={
        priced?.price_changed || error || (travel && line.km == null) ? (
          <>
            {travel && line.km == null ? (
              <span className="font-medium text-danger">{t('quote.kmMissing')}</span>
            ) : null}
            {priced?.price_changed ? (
              <span className="numeric font-semibold text-rust">
                {priced.today_line_gross
                  ? t('quote.priceChanged', {
                      today: money(priced.today_line_gross),
                      quoted: money(priced.line_gross),
                    })
                  : t('quote.priceGone')}
              </span>
            ) : null}
            {error ? (
              <span className="text-danger" role="alert">
                {error}
              </span>
            ) : null}
          </>
        ) : undefined
      }
      removeLabel={t('quote.removeLine')}
      onRemove={onRemove}
      details={
        <div className="flex flex-col gap-3">
          {travel ? (
            <div className="grid gap-3 sm:grid-cols-3">
              <NumberInput
                label={t('field.quantity')}
                value={line.quantity}
                onChange={(value) => value && onChange({ quantity: value })}
              />
              <NumberInput
                label={t('field.kmMultiplier')}
                value={line.kmMultiplier}
                decimals={3}
                hint={t('treatments.kmHint')}
                onChange={(value) => onChange({ kmMultiplier: value })}
              />
            </div>
          ) : null}
          {/* GOT, VAT and the breakdown — unless the subline is saying them right now. */}
          {typing ? null : (
            <div className="text-xs text-ink-faint">
              {meta ? <p>{meta}</p> : null}
              {breakdown ? <p className="numeric text-ink-soft">{breakdown}</p> : null}
            </div>
          )}
        </div>
      }
    />
  )
}
