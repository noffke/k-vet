import { useQueryClient } from '@tanstack/react-query'
import { useNavigate } from '@tanstack/react-router'
import { CircleDashed, PackagePlus, PencilLine, Trash2 } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import {
  deleteIntakeDraft,
  getListIntakeDraftsQueryKey,
  useListIntakeDrafts,
  useListLots,
} from '@/api/generated/endpoints'
import type { Drug, Packaging, StockIntakeDraft } from '@/api/generated/model'
import { ConfirmDialog } from '@/components/ConfirmDialog'
import { Button } from '@/components/ui/button'
import { CheckboxField } from '@/components/ui/field'
import { useLocaleFormat } from '@/lib/locale'
import { toCamelCase } from '@/lib/utils'

interface StockPanelProps {
  drug: Drug
  original: Packaging | undefined
}

/**
 * Stock of a drug: what arrived, what is left, and the way in — a delivery becomes a lot
 * whose initial quantity is snapshotted from the packaging (FR-015).
 */
export function StockPanel({ drug, original }: StockPanelProps) {
  const { t } = useTranslation()
  const { quantity: formatQuantity, date } = useLocaleFormat()
  const navigate = useNavigate()

  const [showEmpty, setShowEmpty] = useState(false)

  const lots = useListLots({ drug_id: drug.id, empty: showEmpty || undefined })

  return (
    <section className="mt-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h2 className="text-base">
          {t('pharmacy.stock')}
          {/* A consumable "Ohne Bestand" has no stock to show, and takes no Wareneingang; a lot
              from before the flag stays listed among the empty ones, as history. */}
          {drug.without_stock ? (
            <span className="ml-2 text-sm font-normal text-ink-soft">
              {t('pharmacy.withoutStock')}
            </span>
          ) : (
            <span className="numeric ml-2 text-sm font-normal text-ink-soft">
              {formatQuantity(drug.in_stock)} {original?.unit ?? ''}
            </span>
          )}
        </h2>
        <div className="flex items-center gap-3">
          <CheckboxField
            label={t('pharmacy.showEmptyLots')}
            checked={showEmpty}
            onChange={(event) => setShowEmpty(event.target.checked)}
          />
          {drug.without_stock ? null : (
            <Button
              variant="accent"
              size="small"
              disabled={!original || original.draft}
              title={original ? undefined : t('pharmacy.original')}
              onClick={() =>
                void navigate({ to: '/pharmacy/$id/intake', params: { id: String(drug.id) } })
              }
            >
              <PackagePlus className="size-4" />
              {t('pharmacy.intake')}
            </Button>
          )}
        </div>
      </div>

      <UnbookedIntakes drug={drug} />

      <ul className="mt-3 flex flex-col gap-2">
        {(lots.data ?? []).map((lot) => (
          <li key={lot.id}>
            <button
              type="button"
              onClick={() => void navigate({ to: '/lots/$id', params: { id: String(lot.id) } })}
              className="w-full rounded-card border border-line bg-surface px-3 py-2.5 text-left hover:bg-cream-soft"
            >
              {/* What arrived, not what it adds up to: the vet ordered packages. The
                  expiry sits opposite, because that is what decides which lot is used. */}
              <span className="flex flex-wrap items-center justify-between gap-2">
                <span className="numeric font-medium text-ink">
                  {lot.packaging_quantity
                    ? t('pharmacy.packageCount', {
                        count: lot.packages_received,
                        size: `${formatQuantity(lot.packaging_quantity)} ${lot.unit ?? ''}`.trim(),
                      })
                    : t('pharmacy.packageCountOnly', { count: lot.packages_received })}
                </span>
                {lot.expiration_date ? (
                  <span className="numeric text-sm">
                    {t('pharmacy.expiryShort')} {date(lot.expiration_date)}
                  </span>
                ) : null}
              </span>
              <span className="mt-0.5 flex flex-wrap gap-3 text-xs text-ink-faint">
                {lot.batch_number ? (
                  <span className="numeric">
                    {t('pharmacy.batchShort')} {lot.batch_number}
                  </span>
                ) : null}
                <span className="numeric">
                  {t('pharmacy.arrivalShort')} {date(lot.arrival_date)}
                </span>
                <span className="numeric">
                  {t('pharmacy.remaining')}: {formatQuantity(lot.remaining)} {lot.unit ?? ''}
                </span>
              </span>
            </button>
          </li>
        ))}
        {(lots.data ?? []).length === 0 ? (
          <li className="rounded-card border border-dashed border-line-strong px-4 py-6 text-center text-sm text-ink-faint">
            {t('list.empty')}
          </li>
        ) : null}
      </ul>
    </section>
  )
}

/**
 * Wareneingänge entered but not booked (2026-12-15): kept as the vet left them — a forgotten
 * "Preis korrekt – hinzufügen" loses nothing — and shown here, above the lots and marked as not
 * stock yet, to be resumed or deleted. Nothing removes them by itself.
 */
function UnbookedIntakes({ drug }: { drug: Drug }) {
  const { t } = useTranslation()
  const { quantity: formatQuantity, date, money } = useLocaleFormat()
  const navigate = useNavigate()
  const client = useQueryClient()
  const drafts = useListIntakeDrafts(drug.id)
  const [deleting, setDeleting] = useState<StockIntakeDraft | null>(null)
  const [busy, setBusy] = useState(false)

  const remove = async (draft: StockIntakeDraft) => {
    setBusy(true)
    try {
      await deleteIntakeDraft(draft.id)
      await client.invalidateQueries({ queryKey: getListIntakeDraftsQueryKey(drug.id) })
    } finally {
      setBusy(false)
      setDeleting(null)
    }
  }

  const list = drafts.data ?? []
  if (list.length === 0) return null
  return (
    <>
      <ul className="mt-3 flex flex-col gap-2">
        {list.map((draft) => {
          const missing = draft.missing_fields
          const facts = [
            draft.packages_received
              ? draft.packaging_quantity
                ? t('pharmacy.packageCount', {
                    count: draft.packages_received,
                    size: `${formatQuantity(draft.packaging_quantity)} ${draft.unit ?? ''}`.trim(),
                  })
                : t('pharmacy.packageCountOnly', { count: draft.packages_received })
              : null,
            draft.batch_number ? `${t('pharmacy.batchShort')} ${draft.batch_number}` : null,
            draft.expiration_date
              ? `${t('pharmacy.expiryShort')} ${date(draft.expiration_date)}`
              : null,
            draft.arrival_date ? `${t('pharmacy.arrivalShort')} ${date(draft.arrival_date)}` : null,
            draft.list_price_net
              ? t('intake.draftListPrice', { price: money(draft.list_price_net) })
              : null,
          ].filter((fact): fact is string => fact !== null)
          return (
            <li
              key={draft.id}
              className="min-w-0 rounded-card border border-rust/50 bg-rust-soft/30 px-3 py-2.5"
            >
              <p className="flex items-center gap-1.5 text-sm font-semibold text-rust">
                <CircleDashed className="size-4 shrink-0" aria-hidden />
                {missing.length > 0 ? t('intake.draftIncomplete') : t('intake.draftNotBooked')}
              </p>
              {facts.length > 0 ? (
                <p className="numeric mt-0.5 flex flex-wrap gap-x-3 text-xs text-ink-soft [overflow-wrap:anywhere]">
                  {facts.map((fact) => (
                    <span key={fact}>{fact}</span>
                  ))}
                </p>
              ) : null}
              {missing.length > 0 ? (
                <p className="mt-0.5 text-xs text-rust">
                  {t('intake.missing', {
                    fields: missing.map((field) => t(`field.${toCamelCase(field)}`)).join(', '),
                  })}
                </p>
              ) : null}
              <div className="mt-2 flex flex-wrap gap-2">
                <Button
                  size="small"
                  variant="primary"
                  onClick={() =>
                    void navigate({
                      to: '/pharmacy/$id/intake',
                      params: { id: String(drug.id) },
                      search: { draft: draft.id },
                    })
                  }
                >
                  <PencilLine className="size-4" />
                  {t('intake.resume')}
                </Button>
                <Button size="small" variant="ghost" onClick={() => setDeleting(draft)}>
                  <Trash2 className="size-4" />
                  {t('action.delete')}
                </Button>
              </div>
            </li>
          )
        })}
      </ul>
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(open) => {
          if (!open) setDeleting(null)
        }}
        title={t('intake.deleteTitle')}
        confirmLabel={t('action.delete')}
        variant="danger"
        busy={busy}
        onConfirm={() => {
          if (deleting) void remove(deleting)
        }}
      >
        <p>{t('intake.deleteBody')}</p>
      </ConfirmDialog>
    </>
  )
}
