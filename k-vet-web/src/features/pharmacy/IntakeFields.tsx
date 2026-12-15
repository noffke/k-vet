import { Check } from 'lucide-react'
import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { previewPrice } from '@/api/generated/endpoints'
import type { Drug, Packaging, PricePreview } from '@/api/generated/model'
import { DateInput } from '@/components/DateInput'
import { NumberInput } from '@/components/NumberInput'
import { TextField } from '@/components/ui/field'
import { useLocaleFormat } from '@/lib/locale'
import type { IntakeDraft } from './intake'

interface IntakeFieldsProps {
  drug: Drug
  original: Packaging
  value: IntakeDraft
  onChange: (next: IntakeDraft) => void
  /** The delivery page: this drug's list price was booked earlier in the same delivery. */
  confirmedEarlier?: boolean
}

/**
 * What a Wareneingang asks: arrival, packages, batch and expiry — the last two often filled from
 * a scanned Data Matrix — and the list price. Shared by the single drug's Wareneingang and the
 * delivery page, so both ask the same.
 */
export function IntakeFields({
  drug,
  original,
  value,
  onChange,
  confirmedEarlier = false,
}: IntakeFieldsProps) {
  const { t } = useTranslation()
  const { quantity: formatQuantity } = useLocaleFormat()
  const set = (patch: Partial<IntakeDraft>) => onChange({ ...value, ...patch })

  return (
    <div className="grid gap-4 sm:grid-cols-2">
      <DateInput
        label={t('field.arrivalDate')}
        value={value.arrivalDate}
        onChange={(arrivalDate) => set({ arrivalDate })}
      />
      <NumberInput
        label={t('field.packagesReceived')}
        value={value.packages}
        decimals={0}
        step={1}
        min={1}
        onChange={(packages) => set({ packages })}
      />
      <TextField
        label={t('field.batchNumber')}
        value={value.batch}
        onChange={(event) => set({ batch: event.target.value })}
      />
      {/* Packages print the expiry as month and year; that is the month's last day. */}
      <DateInput
        label={t('field.expirationDate')}
        value={value.expiry}
        onChange={(expiry) => set({ expiry })}
        monthEnd
      />
      {original.quantity && value.packages ? (
        <p className="numeric text-xs text-ink-faint sm:col-span-2">
          {t('pharmacy.intakeResult', {
            quantity: formatQuantity(String(Number(original.quantity) * Number(value.packages))),
            unit: original.unit ?? '',
          })}
        </p>
      ) : null}
      <ListPrice
        drug={drug}
        original={original}
        value={value.listPrice}
        onChange={(listPrice) => set({ listPrice })}
        confirmedEarlier={confirmedEarlier}
      />
    </div>
  )
}

/**
 * The list price, always open to typing (2026-12-15): it shows the original's current price, and
 * booking the intake confirms whatever it holds ("Preis korrekt – hinzufügen"). A changed
 * wholesaler price is a common error — it goes unnoticed, and every sale after it is priced from
 * the old one — so it sits in plain sight with the intake, and a new price shows what the sales
 * price becomes before anything is booked. The price is stored together with the lot.
 */
function ListPrice({
  drug,
  original,
  value,
  onChange,
  confirmedEarlier,
}: {
  drug: Drug
  original: Packaging
  value: string | null
  onChange: (next: string | null) => void
  confirmedEarlier: boolean
}) {
  const { t } = useTranslation()
  const { money, currencySymbol } = useLocaleFormat()
  const [preview, setPreview] = useState<PricePreview | null>(null)

  const current = original.list_price_net ?? null
  // Typed and different from the current price: a new one, whose sales price is shown.
  const changedTo =
    value !== null && Number(value) > 0 && Number(value) !== Number(current) ? value : null
  useEffect(() => {
    setPreview(null)
    // A product that is no medicine is not priced from its list price: nothing to preview.
    if (!changedTo || !drug.vat_percent || drug.not_a_medicine) return
    let live = true
    void previewPrice({
      kind: 'original',
      list_price_net: changedTo,
      vat_percent: drug.vat_percent,
      human_drug: drug.human_drug,
    })
      .then((result) => {
        if (live) setPreview(result)
      })
      .catch(() => undefined)
    return () => {
      live = false
    }
  }, [changedTo, drug.vat_percent, drug.human_drug, drug.not_a_medicine])

  return (
    <div className="flex flex-col gap-1 rounded-card border border-line bg-cream-soft/40 p-3 sm:col-span-2">
      <NumberInput
        label={t('field.listPriceNet')}
        value={value ?? current}
        unit={currencySymbol}
        money
        onChange={onChange}
      />
      {changedTo ? (
        <>
          <p className="numeric text-sm text-ink-soft">
            {t('intake.listPriceWas', { price: money(current) })}
          </p>
          {drug.not_a_medicine ? (
            <p className="numeric text-sm text-ink-soft">
              {t('intake.salesPriceByHand', { price: money(original.sales_price_gross) })}
            </p>
          ) : preview ? (
            <p className="numeric text-sm text-ink-soft">
              {original.price_overridden
                ? t('intake.salesPriceManual', { price: money(original.sales_price_gross) })
                : t('intake.salesPriceBecomes', {
                    price: money(preview.gross),
                    before: money(original.sales_price_gross),
                  })}
            </p>
          ) : null}
        </>
      ) : confirmedEarlier ? (
        <p className="flex items-center gap-1.5 text-xs text-ink-soft">
          <Check className="size-3.5 text-sage-deep" aria-hidden />
          {t('intake.priceConfirmedEarlier')}
        </p>
      ) : (
        <p className="text-xs text-ink-faint">{t('field.listPriceHint')}</p>
      )}
    </div>
  )
}
