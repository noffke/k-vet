import { useQueryClient } from '@tanstack/react-query'
import { Boxes, Package, RotateCcw, Trash2 } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'
import {
  deletePackaging,
  getListLotsQueryKey,
  getListPackagingsQueryKey,
  useCreatePackaging,
  usePatchPackaging,
} from '@/api/generated/endpoints'
import { type AddressBookEntry, type Drug, DrugUnit, type Packaging } from '@/api/generated/model'
import { ConfirmDialog } from '@/components/ConfirmDialog'
import { DeleteDraftButton } from '@/components/DeleteDraftButton'
import { IncompleteBadge } from '@/components/RecordBadges'
import { SavedNumberInput } from '@/components/SavedNumber'
import { Button } from '@/components/ui/button'
import { SelectField } from '@/components/ui/field'
import { NEW_ENTRY, NewEntryDialog } from '@/features/masterdata/NewEntryDialog'
import { isTemporary } from '@/lib/autosave'
import { useLocaleFormat } from '@/lib/locale'
import { refusalKey } from '@/lib/refusal'

interface PackagingEditorProps {
  drug: Drug
  packagings: Packaging[]
  /** `undefined` while they load: the supplier select waits for them (see there). */
  suppliers: AddressBookEntry[] | undefined
}

/**
 * The packagings of a drug: one original (bought and stocked) and any number of subsets.
 *
 * The sales price is computed per AMPreisV from the purchase price and the VAT rate; the
 * computed value stays visible next to a manual override so the vet can see what the law
 * would charge (FR-014).
 */
export function PackagingEditor({ drug, packagings, suppliers }: PackagingEditorProps) {
  const { t } = useTranslation()
  const { money, amount, unitName, currencySymbol } = useLocaleFormat()
  const client = useQueryClient()
  // The fixed list (migration 0051), in the order of its names: what the vet reads.
  const units = Object.values(DrugUnit)
    .map((unit) => ({ unit, label: unitName(unit, 1) }))
    .sort((a, b) => a.label.localeCompare(b.label))

  const refresh = async () => {
    await client.invalidateQueries({ queryKey: getListPackagingsQueryKey(drug.id) })
    await client.invalidateQueries({ queryKey: getListLotsQueryKey() })
  }
  const patchPackaging = usePatchPackaging({
    mutation: {
      onSuccess: refresh,
      onError: (error, { id }) => {
        // One toast per packaging: a save that does not get through is tried again by itself.
        toast.error(t(refusalKey(error)), { id: `packaging-${id}` })
        if (!isTemporary(error)) void refresh()
      },
    },
  })
  const createPackaging = useCreatePackaging({ mutation: { onSuccess: refresh } })

  const hasOriginal = packagings.some((packaging) => packaging.kind === 'original')
  // The Teilmenge whose deletion is being confirmed.
  const [pendingSubset, setPendingSubset] = useState<Packaging | null>(null)
  const subsetLabel = (packaging: Packaging | null) =>
    packaging?.quantity ? amount(packaging.quantity, packaging.unit) : t('pharmacy.subset')
  // The packaging a new supplier is being made for, from its "Neuer Lieferant …".
  const [newSupplierFor, setNewSupplierFor] = useState<number | null>(null)

  return (
    <section className="mt-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h2 className="text-base">{t('pharmacy.packagings')}</h2>
        <div className="flex gap-2">
          <Button
            size="small"
            disabled={hasOriginal || drug.draft}
            title={hasOriginal ? t('packaging.originalAlreadyExists') : undefined}
            onClick={() => createPackaging.mutate({ id: drug.id, data: { kind: 'original' } })}
          >
            <Package className="size-4" />
            {t('pharmacy.original')}
          </Button>
          {/* A drug that is "beliebig teilbar" takes any amount and has no Teilmengen; nor
              does a consumable "Ohne Bestand", billed in whole packs. */}
          <Button
            size="small"
            disabled={!hasOriginal || drug.freely_divisible || drug.without_stock}
            title={
              drug.freely_divisible
                ? t('packaging.freelyDivisible')
                : drug.without_stock
                  ? t('packaging.withoutStock')
                  : undefined
            }
            onClick={() => createPackaging.mutate({ id: drug.id, data: { kind: 'subset' } })}
          >
            <Boxes className="size-4" />
            {t('pharmacy.subset')}
          </Button>
        </div>
      </div>

      <ul className="mt-3 flex flex-col gap-3">
        {packagings.map((packaging) => {
          const isOriginal = packaging.kind === 'original'
          const patch = (data: Parameters<typeof patchPackaging.mutate>[0]['data']) =>
            patchPackaging.mutate({ id: packaging.id, data })
          const store = (data: Parameters<typeof patchPackaging.mutate>[0]['data']) =>
            patchPackaging.mutateAsync({ id: packaging.id, data })

          return (
            <li key={packaging.id} className="rounded-card border border-line bg-surface p-3">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="flex items-center gap-2 text-sm font-semibold text-ink">
                  {isOriginal ? (
                    <Package className="size-4 text-rust" aria-hidden />
                  ) : (
                    <Boxes className="size-4 text-ink-soft" aria-hidden />
                  )}
                  {isOriginal ? t('pharmacy.original') : t('pharmacy.subset')}
                  {packaging.quantity ? (
                    <span className="numeric text-ink-soft">
                      {amount(packaging.quantity, packaging.unit)}
                    </span>
                  ) : null}
                </span>
                <span className="flex flex-wrap items-baseline gap-2">
                  {/*
                    The number the vet reads out to a customer asking what something costs
                    (issues.md 6). It belongs on each packaging, not once on the page: a
                    Teilmenge has its own price, and that is usually the one being quoted.
                  */}
                  {packaging.sales_price_gross ? (
                    <>
                      <span className="eyebrow">{t('field.salesPriceGross')}</span>
                      <span className="numeric text-lg font-semibold text-rust">
                        {money(packaging.sales_price_gross)}
                      </span>
                    </>
                  ) : null}
                  <IncompleteBadge missing={packaging.missing_fields} />
                  {/* A Teilmenge goes whenever the vet wants — to make the drug "beliebig
                      teilbar", say. Lines that billed it keep it (the server archives it). */}
                  {!isOriginal && !packaging.draft ? (
                    <Button
                      size="icon"
                      variant="ghost"
                      aria-label={t('packaging.deleteSubset')}
                      title={t('packaging.deleteSubset')}
                      onClick={() => setPendingSubset(packaging)}
                    >
                      <Trash2 className="size-4 text-danger" />
                    </Button>
                  ) : null}
                  {/* A packaging added by mistake goes again while it is incomplete. */}
                  {packaging.draft ? (
                    <DeleteDraftButton
                      size="small"
                      label={t('packaging.delete')}
                      name={isOriginal ? t('pharmacy.original') : t('pharmacy.subset')}
                      onDelete={async () => {
                        await deletePackaging(packaging.id)
                        await refresh()
                      }}
                    />
                  ) : null}
                </span>
              </div>

              <div className="mt-2 grid gap-3 sm:grid-cols-4">
                {/* One of the fixed list (migration 0051): each has its singular and plural. A
                    packaging without one yet offers "bitte wählen"; once set, there is no way
                    back to none. */}
                <SelectField
                  label={t('field.unit')}
                  defaultValue={packaging.unit ?? ''}
                  onChange={(event) => {
                    const unit = units.find((entry) => entry.unit === event.target.value)?.unit
                    if (unit && unit !== packaging.unit) patch({ unit })
                  }}
                >
                  {packaging.unit ? null : <option value="">{t('packaging.chooseUnit')}</option>}
                  {units.map(({ unit, label }) => (
                    <option key={unit} value={unit}>
                      {label}
                    </option>
                  ))}
                </SelectField>
                {/* The packaging's own unit: this quantity is in base units (100 ml), unlike a
                    line quantity, which counts whole packagings. */}
                <SavedNumberInput
                  label={t('field.quantity')}
                  value={packaging.quantity ?? null}
                  unit={unitName(packaging.unit, packaging.quantity)}
                  onSave={(quantity) => store({ quantity })}
                />
                <SavedNumberInput
                  label={t('field.listPrice')}
                  value={packaging.list_price_net ?? null}
                  unit={currencySymbol}
                  money
                  disabled={!isOriginal}
                  hint={
                    // Not a medicine: no AMPreisV computes from the purchase price.
                    drug.not_a_medicine && isOriginal
                      ? t('pharmacy.listPriceForReference')
                      : isOriginal
                        ? t('field.listPriceHint')
                        : t('pharmacy.subsetPriceDerived')
                  }
                  onSave={(list_price_net) => store({ list_price_net })}
                />
                {/* The vet edits the net price the AMPreisV computes — or, for a product that is
                    no medicine, sets it; the gross it comes to is on this box's headline, so
                    there is no hidden conversion either way. */}
                <SavedNumberInput
                  label={t('field.salesPriceNet')}
                  value={packaging.sales_price_net ?? null}
                  unit={currencySymbol}
                  money
                  onSave={(sales_price_net) => store({ sales_price_net })}
                />

                {isOriginal ? (
                  <SelectField
                    // Uncontrolled: mounted before the suppliers arrive, it would show "—" for
                    // good, so it mounts again once they are in.
                    key={suppliers ? 'ready' : 'loading'}
                    label={t('field.supplier')}
                    defaultValue={packaging.supplier_id ?? ''}
                    wrapperClassName="sm:col-span-2"
                    onChange={(event) => {
                      if (event.target.value === NEW_ENTRY) {
                        // Not a choice yet: the select keeps what it had until the new one exists.
                        event.target.value = String(packaging.supplier_id ?? '')
                        setNewSupplierFor(packaging.id)
                        return
                      }
                      patch({
                        supplier_id: event.target.value ? Number(event.target.value) : null,
                      })
                    }}
                  >
                    <option value="">—</option>
                    {/* Incomplete ones are no choice, unless already set. */}
                    {(suppliers ?? [])
                      .filter(
                        (supplier) => !supplier.draft || supplier.id === packaging.supplier_id,
                      )
                      .map((supplier) => (
                        <option key={supplier.id} value={supplier.id}>
                          {supplier.name ?? ''}
                        </option>
                      ))}
                    <option value={NEW_ENTRY}>{t('pharmacy.newSupplierOption')}</option>
                  </SelectField>
                ) : null}

                <p className="self-end text-xs text-ink-faint sm:col-span-2">
                  {drug.not_a_medicine && isOriginal ? (
                    // No AMPreisV figure to set it against: the pack's price is the vet's.
                    <span>{t('pharmacy.priceByHand')}</span>
                  ) : packaging.price_overridden ? (
                    <span className="flex flex-wrap items-center gap-2">
                      <span className="font-medium text-rust">{t('pharmacy.priceOverride')}</span>
                      <span className="numeric">
                        {t('field.salesPriceNet')}: {money(packaging.computed_price_net)}
                      </span>
                      <Button
                        size="small"
                        variant="ghost"
                        onClick={() => patch({ sales_price_net: null })}
                      >
                        <RotateCcw className="size-3.5" />
                        {t('pharmacy.resetPrice')}
                      </Button>
                    </span>
                  ) : drug.not_a_medicine ? (
                    // A Teilmenge of a product that is no medicine: its share of the pack.
                    <span className="numeric">
                      {t('pharmacy.computedProRata')}: {money(packaging.computed_price_net)}
                    </span>
                  ) : (
                    <span className="numeric">
                      {t('pharmacy.computedPerAmpreisv')}: {money(packaging.computed_price_net)}
                    </span>
                  )}
                </p>
              </div>
            </li>
          )
        })}
        {packagings.length === 0 ? (
          <li className="rounded-card border border-dashed border-line-strong px-4 py-6 text-center text-sm text-ink-faint">
            {t('list.empty')}
          </li>
        ) : null}
      </ul>

      <NewEntryDialog
        kind="supplier"
        open={newSupplierFor !== null}
        onOpenChange={(open) => {
          if (!open) setNewSupplierFor(null)
        }}
        onCreated={async (entry) => {
          if (newSupplierFor === null) return
          await patchPackaging.mutateAsync({
            id: newSupplierFor,
            data: { supplier_id: entry.id },
          })
        }}
      />

      <ConfirmDialog
        open={pendingSubset !== null}
        onOpenChange={(open) => {
          if (!open) setPendingSubset(null)
        }}
        title={t('packaging.deleteSubset')}
        confirmLabel={t('action.delete')}
        onConfirm={() => {
          const subset = pendingSubset
          if (subset) void deletePackaging(subset.id).then(refresh)
        }}
      >
        {t('packaging.deleteSubsetConfirm', { size: subsetLabel(pendingSubset) })}
      </ConfirmDialog>
    </section>
  )
}
