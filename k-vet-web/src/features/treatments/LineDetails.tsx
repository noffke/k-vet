import { ChevronDown, ChevronsDown, ChevronsUp, ChevronUp } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import type {
  MoveDirection,
  PatchTreatmentItem,
  Treatment,
  TreatmentItem,
} from '@/api/generated/model'
import { SavedNumberInput } from '@/components/SavedNumber'
import { Button } from '@/components/ui/button'
import { CheckboxField } from '@/components/ui/field'
import { useLocaleFormat } from '@/lib/locale'

/** A position from the GOT itself — not a self-defined service charged by analogy (§ 8). */
function gotPosition(item: TreatmentItem): boolean {
  return item.got_number != null && !item.got_analogous
}

interface LineDetailsProps {
  item: TreatmentItem
  index: number
  count: number
  treatment: Treatment
  /** What the invoice prints for the quantity, already composed. */
  breakdown: string | null
  /** "GOT 25 · 19 % USt." — `null` while the row's subline already says it, with the breakdown. */
  meta: string | null
  /** Rejects when it was not stored, which is said already. */
  onPatch: (data: PatchTreatmentItem) => Promise<unknown>
  onMove: (direction: MoveDirection) => void
}

/** Everything of a line that waits behind its name: rename, prices, animal, notes, order. */
export function LineDetails({
  item,
  index,
  count,
  treatment,
  breakdown,
  meta,
  onPatch,
  onMove,
}: LineDetailsProps) {
  const { t } = useTranslation()
  const { money, currencySymbol, amount, unitName } = useLocaleFormat()
  /** A choice made in one step, with nothing left to do here when it is refused. */
  const change = (data: PatchTreatmentItem) => void onPatch(data).catch(() => undefined)

  return (
    <div className="flex flex-col gap-3">
      <div className="grid gap-3 sm:grid-cols-3">
        <label className="flex flex-col gap-1 sm:col-span-3">
          <span className="text-xs font-semibold text-ink-soft">{t('field.name')}</span>
          <input
            defaultValue={item.name}
            onBlur={(event) => {
              if (event.target.value !== item.name) change({ name: event.target.value })
            }}
            className="min-h-11 rounded-control border border-line-strong bg-surface px-3 py-2 text-ink disabled:bg-sunken disabled:text-ink-faint sm:min-h-9"
          />
        </label>
        {/* A Wegegeld line shows its kilometres in the row; its count is here. */}
        {item.travel_expenses ? (
          <SavedNumberInput
            label={t('field.quantity')}
            value={item.quantity}
            onSave={(quantity) => onPatch({ quantity })}
          />
        ) : null}
        {/* A GOT position costs what the schedule says, net as the GOT publishes it; the
            factor adjusts it, the price stays (the server refuses one). */}
        {gotPosition(item) ? (
          // Not a field: nothing to type, so nothing greyed out either.
          <div className="flex flex-col gap-1">
            <span className="text-xs font-semibold text-ink-soft">{t('field.priceNet')}</span>
            <p className="flex min-h-11 flex-wrap items-center gap-x-2 text-ink sm:min-h-9">
              <span className="numeric">{money(item.price_net)}</span>
              <span className="text-ink-soft">
                · {t('field.priceGross')}:{' '}
                <span className="numeric">{money(item.price_gross)}</span>
              </span>
            </p>
            <p className="text-xs text-ink-faint">{t('treatments.gotPriceHint')}</p>
          </div>
        ) : (
          // Every other position is priced as the customer sees it: gross, after the factor,
          // with the net underneath. The server stores the net that comes closest.
          <SavedNumberInput
            label={item.dispense ? t('dispense.packPrice') : t('field.priceGross')}
            value={item.price_gross}
            unit={currencySymbol}
            money
            hint={`${t('field.priceNet')}: ${money(item.unit_net)}`}
            onSave={(price_gross) => onPatch({ price_gross })}
          />
        )}
        {/* The rest's price per unit, when there is a rest: stored for the Teilmenge. */}
        {item.dispense?.remainder ? (
          <SavedNumberInput
            label={t('dispense.subsetPrice', { unit: unitName(item.unit, 1) })}
            value={item.dispense.remainder.price_gross}
            unit={currencySymbol}
            decimals={4}
            onSave={(subset_price_gross) => onPatch({ subset_price_gross })}
          />
        ) : null}
        {item.travel_expenses ? (
          <SavedNumberInput
            label={t('field.kmMultiplier')}
            value={item.km_multiplier ?? null}
            decimals={3}
            hint={t('treatments.kmHint')}
            onSave={(km_multiplier) => onPatch({ km_multiplier })}
          />
        ) : null}
        {/* Moving a line to the animal it belongs to, when it was entered under the wrong
            one. Never between an animal and the visit: that is the service's to say. */}
        {treatment.patients.length > 1 && item.patient_treatment_id !== null ? (
          <label className="flex flex-col gap-1">
            <span className="text-xs font-semibold text-ink-soft">{t('field.patient')}</span>
            <select
              value={item.patient_treatment_id}
              onChange={(event) => change({ patient_treatment_id: Number(event.target.value) })}
              className="min-h-11 rounded-control border border-line-strong bg-surface px-2 py-2 sm:min-h-9"
            >
              {treatment.patients.map((patient) => (
                <option key={patient.id} value={patient.id}>
                  {patient.name}
                </option>
              ))}
            </select>
          </label>
        ) : null}
      </div>

      {item.kind === 'drug_packaging' ? (
        // Ad-hoc Umwidmung — an eye preparation used in an ear. Documentation only: it is
        // recorded on this line and never touches the price.
        <div>
          <CheckboxField
            label={t('treatments.redesignation')}
            defaultChecked={item.redesignation}
            onChange={(event) => change({ redesignation: event.target.checked })}
          />
          <p className="text-xs text-ink-faint">{t('treatments.redesignationHint')}</p>
        </div>
      ) : null}

      <div className="flex flex-wrap items-end justify-between gap-2">
        <div className="min-w-0 text-xs text-ink-faint">
          {/* GOT, VAT and what the invoice prints for the quantity — unless the row's subline
              is saying them right now. */}
          {meta ? <p>{meta}</p> : null}
          {meta && breakdown ? <p className="numeric text-ink-soft">{breakdown}</p> : null}
          {item.lots.length > 0 ? (
            <p>
              {t('treatments.lots')}:{' '}
              {item.lots
                .map(
                  (lot) => `${lot.batch_number ?? lot.lot_id} (${amount(lot.quantity, item.unit)})`,
                )
                .join(', ')}
            </p>
          ) : null}
        </div>
        <div className="flex gap-1">
          <Button
            size="icon"
            variant="ghost"
            aria-label={t('action.moveTop')}
            disabled={index === 0}
            onClick={() => onMove('top')}
          >
            <ChevronsUp className="size-4" />
          </Button>
          <Button
            size="icon"
            variant="ghost"
            aria-label={t('action.moveUp')}
            disabled={index === 0}
            onClick={() => onMove('up')}
          >
            <ChevronUp className="size-4" />
          </Button>
          <Button
            size="icon"
            variant="ghost"
            aria-label={t('action.moveDown')}
            disabled={index === count - 1}
            onClick={() => onMove('down')}
          >
            <ChevronDown className="size-4" />
          </Button>
          <Button
            size="icon"
            variant="ghost"
            aria-label={t('action.moveBottom')}
            disabled={index === count - 1}
            onClick={() => onMove('bottom')}
          >
            <ChevronsDown className="size-4" />
          </Button>
        </div>
      </div>
    </div>
  )
}
