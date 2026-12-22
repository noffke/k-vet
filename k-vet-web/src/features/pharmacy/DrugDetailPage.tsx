import { useQueryClient } from '@tanstack/react-query'
import { useParams } from '@tanstack/react-router'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import {
  deleteDrug,
  getGetDrugQueryKey,
  getListDrugsQueryKey,
  getListPackagingsQueryKey,
  useArchiveDrug,
  useGetDrug,
  useListManufacturers,
  useListPackagings,
  useListSuppliers,
  usePatchDrug,
  useUnarchiveDrug,
} from '@/api/generated/endpoints'
import type { Drug } from '@/api/generated/model'
import { ArchiveButton } from '@/components/ArchiveButton'
import { BackLink } from '@/components/BackLink'
import { DeleteDraftButton } from '@/components/DeleteDraftButton'
import { NumberInput } from '@/components/NumberInput'
import { PageHeader } from '@/components/PageHeader'
import { ArchivedBadge, IncompleteBadge } from '@/components/RecordBadges'
import { SaveIndicator } from '@/components/SaveIndicator'
import { CheckboxField, SelectField, TextField } from '@/components/ui/field'
import { VatSelect } from '@/components/VatSelect'
import { NEW_ENTRY, NewEntryDialog } from '@/features/masterdata/NewEntryDialog'
import { DrugCodes } from '@/features/pharmacy/DrugCodes'
import { PackagingEditor } from '@/features/pharmacy/PackagingEditor'
import { StockPanel } from '@/features/pharmacy/StockPanel'
import { useAutoSave } from '@/lib/autosave'
import { useLocaleFormat } from '@/lib/locale'
import { saveStatus } from '@/lib/saveState'
import { useGoBack } from '@/lib/trail'

/** The regulatory flags of a drug — informational in this version (FR-012). */
const FLAGS = [
  'submission_receipt',
  'narcotic',
  'vaccine',
  'antibiotic',
  'refrigerate',
  'redesignation',
  // Selects the AMPreisV rule: § 3 Abs. 1 Satz 2 instead of the veterinary bands.
  'human_drug',
] as const

/** One drug: identity, VAT, flags, its packagings and its stock. */
export function DrugDetailPage() {
  const { t } = useTranslation()
  const { quantity, amount, unitName } = useLocaleFormat()
  const { id } = useParams({ from: '/app/pharmacy/$id' })
  const drugId = Number(id)
  const client = useQueryClient()

  const drug = useGetDrug(drugId)
  const packagings = useListPackagings(drugId)
  const manufacturers = useListManufacturers()
  const suppliers = useListSuppliers()
  const patchDrug = usePatchDrug()
  const archive = useArchiveDrug()
  const unarchive = useUnarchiveDrug()
  const [newManufacturer, setNewManufacturer] = useState(false)

  const store = (updated: Drug) => {
    client.setQueryData(getGetDrugQueryKey(drugId), updated)
    void client.invalidateQueries({ queryKey: getListDrugsQueryKey() })
  }

  const autoSave = useAutoSave<Drug>({
    save: (patch) =>
      patchDrug.mutateAsync({
        id: drugId,
        data: patch as Parameters<typeof patchDrug.mutateAsync>[0]['data'],
      }),
    onSaved: (updated) => {
      store(updated)
      // A changed VAT rate — or the Humanpräparat flag, which picks the AMPreisV rule, or
      // "Kein Medikament", which leaves it — moves every computed packaging price. Use the generated key: a hand-written one silently
      // matches nothing, which is why this refresh never actually happened.
      void client.invalidateQueries({ queryKey: getListPackagingsQueryKey(drugId) })
    },
  })

  // Where a deleted draft leaves to: back the way the vet came, else the drug list.
  const leave = useGoBack({ to: '/pharmacy' })

  if (drug.isPending) return <p className="text-sm text-ink-faint">{t('list.loading')}</p>
  if (!drug.data) return <p className="text-sm text-danger">{t('error.notFound')}</p>
  const record = drug.data
  const original = (packagings.data ?? []).find((packaging) => packaging.kind === 'original')
  const hasSubsets = (packagings.data ?? []).some((packaging) => packaging.kind === 'subset')
  // What the Mindestbestand is in portions the vet hands out: the smallest Teilmenge, else the
  // Originalpackung — "= 3 × 10 ml".
  const portion = (packagings.data ?? [])
    .filter(
      (packaging) => !packaging.archived && packaging.quantity && Number(packaging.quantity) > 0,
    )
    .filter((packaging, _, all) =>
      all.some((other) => other.kind === 'subset') ? packaging.kind === 'subset' : true,
    )
    .map((packaging) => Number(packaging.quantity))
    .reduce<number | null>(
      (smallest, size) => (smallest === null ? size : Math.min(smallest, size)),
      null,
    )
  // "Ohne Bestand" waits for what it excludes (migration 0043): stock left on the shelf, a
  // Teilmenge, "Beliebig teilbar". The first in the way is said under the box.
  const withoutStockBlocked = record.without_stock
    ? null
    : Number(record.in_stock) > 0
      ? t('pharmacy.withoutStockNeedsNoStock')
      : record.min_stock != null
        ? t('pharmacy.withoutStockNeedsNoMinStock')
        : hasSubsets
          ? t('pharmacy.withoutStockNeedsNoSubsets')
          : record.freely_divisible
            ? t('pharmacy.withoutStockNotDivisible')
            : null

  return (
    <div className="mx-auto max-w-3xl">
      <PageHeader
        back={<BackLink to="/pharmacy" label={t('pharmacy.title')} />}
        title={record.name ?? t('pharmacy.newDrug')}
        actions={
          <>
            <SaveIndicator {...saveStatus(autoSave)} />
            {record.draft ? (
              <DeleteDraftButton
                name={record.name ?? t('pharmacy.newDrug')}
                onDelete={async () => {
                  await deleteDrug(drugId)
                  await client.invalidateQueries({ queryKey: getListDrugsQueryKey() })
                  await leave()
                }}
              />
            ) : (
              <ArchiveButton
                archived={record.archived}
                name={record.name ?? t('pharmacy.newDrug')}
                onArchive={() => archive.mutate({ id: drugId }, { onSuccess: store })}
                onUnarchive={() => unarchive.mutate({ id: drugId }, { onSuccess: store })}
              />
            )}
          </>
        }
      >
        <span className="flex gap-1">
          <IncompleteBadge missing={record.missing_fields} />
          <ArchivedBadge archived={record.archived} />
        </span>
      </PageHeader>

      <section className="mt-5 grid gap-4 rounded-card border border-line bg-surface p-4 sm:grid-cols-2">
        <TextField
          label={t('field.name')}
          defaultValue={record.name ?? ''}
          onChange={(event) => autoSave.set({ name: event.target.value || null })}
          onBlur={() => void autoSave.flush()}
        />
        <SelectField
          // Uncontrolled, so it takes its default once, when it mounts. Mounted before the
          // manufacturers arrive it showed "—" for good, so it mounts again once they are in.
          key={manufacturers.data ? 'ready' : 'loading'}
          label={t('field.manufacturer')}
          defaultValue={record.manufacturer_id ?? ''}
          onChange={(event) => {
            if (event.target.value === NEW_ENTRY) {
              // Not a choice yet: the select keeps what it had until the new one exists.
              event.target.value = String(record.manufacturer_id ?? '')
              setNewManufacturer(true)
              return
            }
            autoSave.set({
              manufacturer_id: event.target.value ? Number(event.target.value) : null,
            })
            void autoSave.flush()
          }}
        >
          <option value="">—</option>
          {/* Incomplete ones are no choice (requirements/datamodel.md), unless already set. */}
          {(manufacturers.data ?? [])
            .filter(
              (manufacturer) => !manufacturer.draft || manufacturer.id === record.manufacturer_id,
            )
            .map((manufacturer) => (
              <option key={manufacturer.id} value={manufacturer.id}>
                {manufacturer.name ?? ''}
              </option>
            ))}
          <option value={NEW_ENTRY}>{t('pharmacy.newManufacturerOption')}</option>
        </SelectField>
        <NewEntryDialog
          kind="manufacturer"
          open={newManufacturer}
          onOpenChange={setNewManufacturer}
          onCreated={async (entry) => {
            autoSave.set({ manufacturer_id: entry.id })
            await autoSave.flush()
          }}
        />

        {/* The VAT choices come from the operator's configuration; the rate is pinned per
            drug and again per invoice line. */}
        <VatSelect
          value={record.vat_percent}
          onChange={(value) => {
            autoSave.set({ vat_percent: value })
            void autoSave.flush()
          }}
        />
        <TextField
          label={t('pharmacy.approvalNumber')}
          defaultValue={record.approval_number ?? ''}
          onChange={(event) => autoSave.set({ approval_number: event.target.value || null })}
          onBlur={() => void autoSave.flush()}
        />
        {/* Below it, the dashboard lists the drug to reorder. In the drug's unit, as the vet
            counts the shelf (migration 0050); none for a consumable "Ohne Bestand". */}
        <NumberInput
          label={t('pharmacy.minStock')}
          value={record.min_stock ?? null}
          unit={unitName(original?.unit, record.min_stock)}
          disabled={record.without_stock}
          hint={
            record.without_stock
              ? t('pharmacy.minStockWithoutStock')
              : record.min_stock != null && portion
                ? t('pharmacy.minStockIs', {
                    count: quantity(Number(record.min_stock) / portion),
                    size: amount(portion, original?.unit),
                  })
                : t('pharmacy.minStockHint')
          }
          error={autoSave.fieldErrors.min_stock ? t(autoSave.fieldErrors.min_stock) : undefined}
          onChange={(value) => autoSave.set({ min_stock: value })}
          onBlur={() => void autoSave.flush()}
        />

        <fieldset className="border-0 p-0 sm:col-span-2">
          <legend className="eyebrow">{t('pharmacy.flagsLegend')}</legend>
          <div className="mt-1 flex flex-wrap gap-x-5">
            {FLAGS.map((flag) => (
              <CheckboxField
                key={flag}
                label={t(`pharmacy.flags.${camelCase(flag)}`)}
                defaultChecked={record[flag]}
                // A product that is no medicine is not priced by the AMPreisV at all, so which
                // of its rules applies does not arise.
                disabled={flag === 'human_drug' && record.not_a_medicine}
                onChange={(event) => {
                  autoSave.set({ [flag]: event.target.checked } as Partial<Drug>)
                  void autoSave.flush()
                }}
              />
            ))}
          </div>
          {/* Not informational like the others: it acts, on the animal, when an invoice is
              released — so it says so. */}
          <div className="mt-2 flex flex-col gap-1">
            <CheckboxField
              label={t('pharmacy.flags.euthanasia')}
              defaultChecked={record.euthanasia}
              onChange={(event) => {
                autoSave.set({ euthanasia: event.target.checked })
                void autoSave.flush()
              }}
            />
            <p className="text-xs text-ink-faint">{t('pharmacy.euthanasiaHint')}</p>
          </div>
          {/* Not informational either: it takes the drug out of the AMPreisV (migration 0045).
              The vet types the net sales price; a Teilmenge is proposed pro rata. */}
          <div className="mt-2 flex flex-col gap-1">
            <CheckboxField
              label={t('pharmacy.flags.notAMedicine')}
              defaultChecked={record.not_a_medicine}
              onChange={(event) => {
                autoSave.set({ not_a_medicine: event.target.checked })
                void autoSave.flush()
              }}
            />
            <p className="text-xs text-ink-faint">{t('pharmacy.notAMedicineHint')}</p>
          </div>
          {/* Not informational either: it decides which quantities a position can take. It
              excludes Teilmengen (migration 0041), so it waits until they are deleted. */}
          <div className="mt-2 flex flex-col gap-1">
            <CheckboxField
              label={t('pharmacy.flags.freelyDivisible')}
              defaultChecked={record.freely_divisible}
              disabled={(hasSubsets || record.without_stock) && !record.freely_divisible}
              onChange={(event) => {
                autoSave.set({ freely_divisible: event.target.checked })
                void autoSave.flush()
              }}
            />
            <p className="text-xs text-ink-faint">
              {record.without_stock && !record.freely_divisible
                ? t('pharmacy.freelyDivisibleNotWithoutStock')
                : hasSubsets && !record.freely_divisible
                  ? t('pharmacy.freelyDivisibleNeedsNoSubsets')
                  : t('pharmacy.freelyDivisibleHint')}
            </p>
            {autoSave.fieldErrors.freely_divisible ? (
              <p className="text-xs text-danger" role="alert">
                {t(autoSave.fieldErrors.freely_divisible)}
              </p>
            ) : null}
          </div>
          {/* A consumable — syringe, needle, bandage: on the invoice without any stock kept,
              in whole packs (migration 0043). How it is priced is "Kein Medikament"'s call. */}
          <div className="mt-2 flex flex-col gap-1">
            <CheckboxField
              label={t('pharmacy.flags.withoutStock')}
              defaultChecked={record.without_stock}
              disabled={withoutStockBlocked !== null}
              onChange={(event) => {
                autoSave.set({ without_stock: event.target.checked })
                void autoSave.flush()
              }}
            />
            <p className="text-xs text-ink-faint">
              {withoutStockBlocked ?? t('pharmacy.withoutStockHint')}
            </p>
            {autoSave.fieldErrors.without_stock ? (
              <p className="text-xs text-danger" role="alert">
                {t(autoSave.fieldErrors.without_stock)}
              </p>
            ) : null}
          </div>
        </fieldset>
      </section>

      <PackagingEditor
        drug={record}
        packagings={packagings.data ?? []}
        suppliers={suppliers.data}
      />

      <StockPanel drug={record} original={original} />

      <DrugCodes drug={record} />
    </div>
  )
}

function camelCase(value: string): string {
  return value.replace(/_([a-z])/g, (_, letter: string) => letter.toUpperCase())
}
