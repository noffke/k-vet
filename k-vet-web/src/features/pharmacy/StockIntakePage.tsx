import { useQueryClient } from '@tanstack/react-query'
import { useNavigate, useParams, useSearch } from '@tanstack/react-router'
import { Link2, PackagePlus, X } from 'lucide-react'
import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import {
  addDrugCode,
  createStockIntake,
  getGetDrugQueryKey,
  getGetIntakeDraftQueryKey,
  getListPackagingsQueryKey,
  readScan,
  useGetDrug,
  useGetIntakeDraft,
  useListPackagings,
} from '@/api/generated/endpoints'
import { BackLink } from '@/components/BackLink'
import { ConfirmDialog } from '@/components/ConfirmDialog'
import { PageHeader } from '@/components/PageHeader'
import { SaveIndicator } from '@/components/SaveIndicator'
import { ScanField } from '@/components/ScanField'
import { Button } from '@/components/ui/button'
import { stockChanged } from '@/lib/stock'
import { useGoBack } from '@/lib/trail'
import { toCamelCase } from '@/lib/utils'
import { IntakeFields } from './IntakeFields'
import { freshIntake, fromDraft, type IntakeDraft, intakeBody, missingForBooking } from './intake'
import { useIntakeDraft } from './useIntakeDraft'

/**
 * A delivery of one drug: what arrived, when, in how many packages, until when it keeps — and
 * its list price, which booking confirms ("Preis korrekt – hinzufügen").
 *
 * A page rather than a dialog — it is a record of goods received, entered while the box is
 * still in hand. Nothing entered is lost (2026-12-15): from the first field typed or code
 * scanned it is kept as an unbooked intake (`useIntakeDraft`), which the drug's page lists until
 * it is booked or deleted, and which `?draft=` opens again. Scanning the pack's Data Matrix
 * fills batch and expiry; a code the drug does not know yet can be added to it from here.
 */
export function StockIntakePage() {
  const { t } = useTranslation()
  const { id } = useParams({ from: '/app/pharmacy/$id/intake' })
  const { draft: draftId } = useSearch({ from: '/app/pharmacy/$id/intake' })
  const drugId = Number(id)
  const client = useQueryClient()
  const navigate = useNavigate({ from: '/pharmacy/$id/intake' })

  const drug = useGetDrug(drugId)
  const packagings = useListPackagings(drugId)
  const original = (packagings.data ?? []).find((packaging) => packaging.kind === 'original')
  const resumed = useGetIntakeDraft(draftId ?? 0, { query: { enabled: draftId !== undefined } })

  // A new intake starts from today, one package and the current price; a resumed one as it was
  // left, once it has loaded.
  const [form, setForm] = useState<IntakeDraft | null>(() =>
    draftId === undefined ? freshIntake() : null,
  )
  const latest = useRef(form)
  latest.current = form
  useEffect(() => {
    if (form === null && resumed.data) setForm(fromDraft(resumed.data))
  }, [form, resumed.data])

  // Whether anything is kept on the server: "Verwerfen" then asks before deleting it.
  const [kept, setKept] = useState(draftId !== undefined)
  const [discarding, setDiscarding] = useState(false)
  const [booking, setBooking] = useState(false)
  const [failure, setFailure] = useState<string | null>(null)
  // Booked or deleted elsewhere (the drug's page, another tab): nothing left here to book.
  const [gone, setGone] = useState(false)
  const [scanProblem, setScanProblem] = useState<string | null>(null)
  // A code of this pack that no drug has yet: offered to be added to this one.
  const [unknownCode, setUnknownCode] = useState<string | null>(null)

  const intake = useIntakeDraft(drugId, {
    initialId: draftId ?? null,
    // The address names the kept intake from now on: a reload comes back to it.
    onCreated: (record) => {
      client.setQueryData(getGetIntakeDraftQueryKey(record.id), record)
      void navigate({ search: { draft: record.id }, replace: true })
    },
    onGone: () => setGone(true),
  })

  // Back where the vet came from — the appointment with its animal's tab — on success and on
  // discard alike, rather than piling another entry onto the history.
  const back = useGoBack({ to: '/pharmacy/$id', params: { id: String(drugId) } })

  const update = (next: IntakeDraft) => {
    setForm(next)
    latest.current = next
    if (original) {
      intake.save(original.id, next)
      setKept(true)
    }
  }

  const scan = async (raw: string) => {
    setScanProblem(null)
    setUnknownCode(null)
    try {
      const scanned = await readScan({ raw })
      if (scanned.drug && scanned.drug.id !== drugId) {
        setScanProblem(t('pharmacy.codeOfOther', { name: scanned.drug.name ?? '' }))
        return
      }
      if (!scanned.gtin && !scanned.batch && !scanned.expiry) {
        setScanProblem(t('code.invalid'))
        return
      }
      const current = latest.current
      if (current) {
        update({
          ...current,
          batch: scanned.batch ?? current.batch,
          expiry: scanned.expiry ?? current.expiry,
        })
      }
      if (scanned.gtin && !scanned.drug) setUnknownCode(raw)
    } catch {
      setScanProblem(t('error.generic'))
    }
  }

  const attachCode = async () => {
    if (!unknownCode) return
    try {
      client.setQueryData(
        getGetDrugQueryKey(drugId),
        await addDrugCode(drugId, { code: unknownCode }),
      )
      setUnknownCode(null)
    } catch {
      setScanProblem(t('error.generic'))
    }
  }

  const book = async () => {
    const current = latest.current
    if (!original || !current) return
    setBooking(true)
    setFailure(null)
    try {
      // The kept intake is booked as the page shows it; one never kept is booked directly.
      const lot = await intake.book()
      if (lot === null) await createStockIntake(original.id, intakeBody(current, original))
      // The stock changed — and with it what Mitbringen is short of (2026-12-14).
      await stockChanged(client)
      // The drug's derived stock changed with the delivery — and a changed list price moved
      // the packagings' prices.
      await client.invalidateQueries({ queryKey: getGetDrugQueryKey(drugId) })
      await client.invalidateQueries({ queryKey: getListPackagingsQueryKey(drugId) })
      await back()
    } catch {
      setFailure(t('error.generic'))
    } finally {
      setBooking(false)
    }
  }

  const discard = async () => {
    try {
      await intake.discard()
      await back()
    } catch {
      setFailure(t('error.generic'))
    }
  }

  if (drug.isPending) return <p className="text-sm text-ink-faint">{t('list.loading')}</p>
  if (!drug.data) return <p className="text-sm text-danger">{t('error.notFound')}</p>
  const record = drug.data
  if (form === null || gone) {
    // A kept intake that is gone — booked or deleted meanwhile — is not shown as a new one.
    return gone || resumed.isError ? (
      <p className="text-sm text-danger">{t('intake.draftGone')}</p>
    ) : (
      <p className="text-sm text-ink-faint">{t('list.loading')}</p>
    )
  }
  const missing = original ? missingForBooking(form, original) : []

  return (
    <div className="mx-auto max-w-2xl">
      <PageHeader
        back={
          <BackLink
            to="/pharmacy/$id"
            params={{ id: String(drugId) }}
            label={record.name ?? t('pharmacy.title')}
          />
        }
        eyebrow={record.name ?? undefined}
        title={t('pharmacy.intake')}
        actions={<SaveIndicator state={intake.state} error={intake.error} onRetry={intake.retry} />}
      />

      <section className="mt-5 flex flex-col gap-2 rounded-card border border-line bg-surface p-4">
        <ScanField
          label={t('intake.scan')}
          placeholder={t('intake.scanPlaceholder')}
          error={scanProblem ?? undefined}
          autoFocus
          onScan={(raw) => void scan(raw)}
        />
        {unknownCode ? (
          <div className="flex flex-wrap items-center gap-2 text-sm text-ink-soft">
            {t('intake.unknownCode')}
            <Button size="small" onClick={() => void attachCode()}>
              <Link2 className="size-4" />
              {t('intake.attachCode', { name: record.name ?? '' })}
            </Button>
          </div>
        ) : null}
      </section>

      {original ? (
        <section className="mt-4 rounded-card border border-line bg-surface p-4">
          <IntakeFields drug={record} original={original} value={form} onChange={update} />
        </section>
      ) : null}

      {kept ? <p className="mt-3 text-xs text-ink-soft">{t('intake.kept')}</p> : null}
      {failure ? (
        <p role="alert" className="mt-3 text-sm text-danger">
          {failure}
        </p>
      ) : null}

      {/* One button confirms the list price and books (2026-12-15): what the field holds is the
          price confirmed. */}
      <div className="mt-4 flex flex-wrap items-center justify-end gap-2">
        {missing.length > 0 ? (
          <p className="text-xs text-rust">
            {t('intake.missing', {
              fields: missing.map((field) => t(`field.${toCamelCase(field)}`)).join(', '),
            })}
          </p>
        ) : null}
        <Button
          variant="ghost"
          onClick={() => (kept ? setDiscarding(true) : void back())}
          disabled={booking}
        >
          <X className="size-4" />
          {t('intake.discard')}
        </Button>
        <Button
          variant="primary"
          disabled={!original || missing.length > 0 || booking}
          onClick={() => void book()}
        >
          <PackagePlus className="size-4" />
          {t('intake.book')}
        </Button>
      </div>

      <ConfirmDialog
        open={discarding}
        onOpenChange={setDiscarding}
        title={t('intake.deleteTitle')}
        confirmLabel={t('intake.discard')}
        variant="danger"
        onConfirm={() => void discard()}
      >
        <p>{t('intake.deleteBody')}</p>
      </ConfirmDialog>
    </div>
  )
}
