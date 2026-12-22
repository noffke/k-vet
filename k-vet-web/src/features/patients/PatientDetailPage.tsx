import { useQueryClient } from '@tanstack/react-query'
import { Link, useParams } from '@tanstack/react-router'
import { PawPrint, Plus, Upload } from 'lucide-react'
import { useRef } from 'react'
import { useTranslation } from 'react-i18next'
import {
  deletePatient,
  getAttachmentThumbnailUrl,
  getDownloadAttachmentUrl,
  getGetPatientQueryKey,
  getListAppointmentsQueryKey,
  getListPatientFilesQueryKey,
  getListPatientsQueryKey,
  useArchivePatient,
  useGetPatient,
  useListPatientFiles,
  useListPatientTreatmentsOfPatient,
  useListRaces,
  usePatchPatient,
  useUnarchivePatient,
} from '@/api/generated/endpoints'
import type { Patient } from '@/api/generated/model'
import { ArchiveButton } from '@/components/ArchiveButton'
import { BackLink } from '@/components/BackLink'
import { DateInput } from '@/components/DateInput'
import { DeleteDraftButton } from '@/components/DeleteDraftButton'
import { FileDeleteButton } from '@/components/FileDeleteButton'
import { NoteField } from '@/components/NoteField'
import { NumberInput } from '@/components/NumberInput'
import { PageHeader } from '@/components/PageHeader'
import { ArchivedBadge, IncompleteBadge } from '@/components/RecordBadges'
import { SaveIndicator } from '@/components/SaveIndicator'
import { Button } from '@/components/ui/button'
import { CheckboxField, SelectField, TextField } from '@/components/ui/field'
import { WarningBanner } from '@/components/WarningBanner'
import { useAutoSave } from '@/lib/autosave'
import { useLocaleFormat } from '@/lib/locale'
import { invalidatePath } from '@/lib/query'
import { saveStatus } from '@/lib/saveState'
import { useGoBack } from '@/lib/trail'
import { useUpload } from '@/lib/upload'
import { useNewAppointment } from '../appointments/newAppointment'

const SEXES = ['female', 'male', 'unknown'] as const

/**
 * One animal: identity, medical identifiers, photo and the files the customer brought.
 * A recorded date of death archives the record — the practice keeps the history.
 */
export function PatientDetailPage() {
  const { t } = useTranslation()
  const { id } = useParams({ from: '/app/patients/$id' })
  const patientId = Number(id)
  const client = useQueryClient()
  const { date, dateTime } = useLocaleFormat()
  const photoInput = useRef<HTMLInputElement>(null)
  const fileInput = useRef<HTMLInputElement>(null)

  const patient = useGetPatient(patientId)
  const files = useListPatientFiles(patientId)
  const treatments = useListPatientTreatmentsOfPatient(patientId)
  const races = useListRaces({ species: patient.data?.species ?? undefined })
  const patchPatient = usePatchPatient()
  const archive = useArchivePatient()
  const unarchive = useUnarchivePatient()

  const store = (updated: Patient) => {
    client.setQueryData(getGetPatientQueryKey(patientId), updated)
    void client.invalidateQueries({ queryKey: getListPatientsQueryKey() })
    // Once complete, a customer's only animal goes onto their visits still waiting for one (the
    // server does it); the appointment the vet goes back to must not show the visit without it.
    if (!updated.draft) {
      void invalidatePath(client, '/api/treatments/')
      void client.invalidateQueries({ queryKey: getListAppointmentsQueryKey() })
    }
  }

  const autoSave = useAutoSave<Patient>({
    save: (patch) =>
      patchPatient.mutateAsync({
        id: patientId,
        data: patch as Parameters<typeof patchPatient.mutateAsync>[0]['data'],
      }),
    onSaved: store,
  })

  /** Uploads a file, saying how it went; `null` when it did not arrive. */
  const upload = useUpload()

  // Where a deleted draft leaves to: back the way the vet came, else the customer.
  const newAppointment = useNewAppointment()
  const leave = useGoBack(
    patient.data?.customer_id
      ? { to: '/customers/$id', params: { id: String(patient.data.customer_id) } }
      : { to: '/customers' },
  )

  if (patient.isPending) return <p className="text-sm text-ink-faint">{t('list.loading')}</p>
  if (!patient.data) return <p className="text-sm text-danger">{t('error.notFound')}</p>
  const record = patient.data

  const field = (key: keyof Patient & string, label: string) => (
    <TextField
      label={label}
      defaultValue={(record[key] as string | null) ?? ''}
      error={autoSave.fieldErrors[key] ? t(autoSave.fieldErrors[key] ?? '') : undefined}
      onChange={(event) => autoSave.set({ [key]: event.target.value || null } as Partial<Patient>)}
      onBlur={() => void autoSave.flush()}
    />
  )

  return (
    <div className="mx-auto max-w-3xl">
      <PageHeader
        // An animal is reached through its customer — there is no patient list to go back to
        // (issues.md 9). A patient without an owner is a draft; that one falls back to the
        // customer index.
        back={
          record.customer_id ? (
            <BackLink
              to="/customers/$id"
              params={{ id: String(record.customer_id) }}
              label={record.customer_name ?? t('customers.title')}
            />
          ) : (
            <BackLink to="/customers" label={t('customers.title')} />
          )
        }
        eyebrow={t('patients.title')}
        title={record.name ?? t('patients.new')}
        actions={
          <>
            <SaveIndicator {...saveStatus(autoSave)} />
            {record.draft ? (
              <DeleteDraftButton
                name={record.name ?? t('patients.new')}
                onDelete={async () => {
                  await deletePatient(patientId)
                  await client.invalidateQueries({ queryKey: getListPatientsQueryKey() })
                  await leave()
                }}
              />
            ) : (
              <ArchiveButton
                archived={record.archived}
                name={record.name ?? t('patients.new')}
                onArchive={() => archive.mutate({ id: patientId }, { onSuccess: store })}
                onUnarchive={() => unarchive.mutate({ id: patientId }, { onSuccess: store })}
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

      <WarningBanner className="mt-4" remark={record.warning_remark ?? ''} />

      {/* The photo sits on top, in a circle (FR-008). */}
      <div className="mt-5 flex flex-col items-center gap-2">
        <button
          type="button"
          onClick={() => photoInput.current?.click()}
          className="flex size-24 items-center justify-center overflow-hidden rounded-full border-2 border-line-strong bg-sunken"
          aria-label={t('patients.photo')}
        >
          {record.photo_attachment_id ? (
            <img
              src={getAttachmentThumbnailUrl(record.photo_attachment_id)}
              alt={record.name ?? t('patients.photo')}
              className="size-full object-cover"
            />
          ) : (
            <PawPrint className="size-8 text-ink-faint" />
          )}
        </button>
        <input
          ref={photoInput}
          type="file"
          accept="image/*"
          className="hidden"
          onChange={async (event) => {
            const file = event.target.files?.[0]
            // Cleared, so the same photo can be picked again after a failed upload.
            event.target.value = ''
            if (!file) return
            const attachment = await upload(file, { kind: 'referenced' })
            if (!attachment) return
            autoSave.set({ photo_attachment_id: attachment.id })
            await autoSave.flush()
          }}
        />
        <span className="text-xs text-ink-faint">{t('patients.photo')}</span>
      </div>

      <section className="mt-5 grid gap-4 rounded-card border border-line bg-surface p-4 sm:grid-cols-2">
        {field('name', t('field.name'))}
        <SelectField
          label={t('field.sex')}
          defaultValue={record.sex ?? ''}
          onChange={(event) => autoSave.set({ sex: event.target.value || null })}
        >
          <option value="">—</option>
          {SEXES.map((sex) => (
            <option key={sex} value={sex}>
              {t(`sex.${sex}`)}
            </option>
          ))}
        </SelectField>

        {/* Cat and Dog are offered, anything else can be typed (FR-008). */}
        <TextField
          label={t('field.species')}
          list="species-options"
          defaultValue={record.species ?? ''}
          onChange={(event) => autoSave.set({ species: event.target.value || null })}
          onBlur={() => void autoSave.flush()}
        />
        <datalist id="species-options">
          <option value={t('species.cat')} />
          <option value={t('species.dog')} />
        </datalist>
        {/* The breeds the practice has already seen for this Tierart — a dog's are no help
            while entering a rabbit — plus free text for the first of a kind. */}
        <TextField
          label={t('field.race')}
          list="race-options"
          defaultValue={record.race ?? ''}
          error={autoSave.fieldErrors.race ? t(autoSave.fieldErrors.race ?? '') : undefined}
          onChange={(event) => autoSave.set({ race: event.target.value || null })}
          onBlur={() => void autoSave.flush()}
        />
        <datalist id="race-options">
          {(races.data ?? []).map((race) => (
            <option key={race} value={race} />
          ))}
        </datalist>
        {field('colour', t('field.colour'))}
        {/* One decimal: NumberInput emits toFixed(decimals), so a second one never reaches the
            wire — the column is NUMERIC(5,1) and would otherwise round it away silently. */}
        <NumberInput
          label={t('field.weight')}
          value={record.weight_kg ?? null}
          decimals={1}
          unit="kg"
          onChange={(value) => {
            autoSave.set({ weight_kg: value })
            void autoSave.flush()
          }}
        />
        <DateInput
          label={t('field.dateOfBirth')}
          value={record.date_of_birth ?? null}
          onChange={(value) => {
            autoSave.set({ date_of_birth: value })
            void autoSave.flush()
          }}
        />
        {field('chip_number', t('field.chipNumber'))}
        {field('eu_passport_number', t('field.euPassportNumber'))}
        <DateInput
          label={t('field.dateOfDeath')}
          value={record.date_of_death ?? null}
          hint={record.date_of_death ? t('patients.deceasedArchived') : undefined}
          onChange={(value) => {
            autoSave.set({ date_of_death: value })
            void autoSave.flush()
          }}
        />
        <div className="flex flex-wrap items-center gap-4">
          <CheckboxField
            label={t('field.neutered')}
            defaultChecked={record.neutered}
            onChange={(event) => {
              autoSave.set({ neutered: event.target.checked })
              void autoSave.flush()
            }}
          />
          <CheckboxField
            label={t('field.insured')}
            defaultChecked={record.insured}
            onChange={(event) => {
              autoSave.set({ insured: event.target.checked })
              void autoSave.flush()
            }}
          />
        </div>
        <NoteField
          label={t('field.warningRemark')}
          addLabel={t('warning.add')}
          value={record.warning_remark}
          className="sm:col-span-2"
          onChange={(warning_remark) => autoSave.set({ warning_remark })}
          onCommit={() => void autoSave.flush()}
        />
      </section>

      <section className="mt-6">
        <div className="flex items-center justify-between gap-3">
          <h2 className="text-base">{t('patients.files')}</h2>
          <Button size="small" onClick={() => fileInput.current?.click()}>
            <Upload className="size-4" />
            {t('action.upload')}
          </Button>
          <input
            ref={fileInput}
            type="file"
            className="hidden"
            onChange={async (event) => {
              const file = event.target.files?.[0]
              event.target.value = ''
              if (!file) return
              const stored = await upload(file, {
                kind: 'patient_file',
                patient_id: String(patientId),
              })
              if (!stored) return
              await client.invalidateQueries({
                queryKey: getListPatientFilesQueryKey(patientId),
              })
            }}
          />
        </div>

        <ul className="mt-2 flex flex-col gap-2">
          {(files.data ?? []).map((file) => (
            <li
              key={file.id}
              className="flex items-center justify-between gap-2 rounded-card border border-line bg-surface py-1 pr-1 pl-3"
            >
              {/* The server sends these inline with their own content type, so the browser
                  shows a PDF or a photo rather than downloading it. */}
              <div className="flex min-w-0 flex-1 flex-col gap-0.5 sm:flex-row sm:items-center sm:justify-between sm:gap-3">
                <a
                  href={getDownloadAttachmentUrl(file.id)}
                  target="_blank"
                  rel="noreferrer"
                  className="min-w-0 text-rust [overflow-wrap:anywhere] hover:underline"
                >
                  {file.orig_name}
                </a>
                <span className="min-w-0 text-xs text-ink-faint [overflow-wrap:anywhere]">
                  {file.reference_date ? date(file.reference_date) : date(file.created_at)}
                  {file.note ? ` · ${file.note}` : ''}
                </span>
              </div>
              <FileDeleteButton
                attachmentId={file.id}
                name={file.orig_name}
                onDeleted={() =>
                  client.invalidateQueries({ queryKey: getListPatientFilesQueryKey(patientId) })
                }
              />
            </li>
          ))}
          {(files.data ?? []).length === 0 ? (
            <li className="rounded-card border border-dashed border-line-strong px-4 py-6 text-center text-sm text-ink-faint">
              {t('list.empty')}
            </li>
          ) : null}
        </ul>
      </section>

      {/*
        Every visit this animal was part of, newest first (issues.md 19) — the history the vet
        reads before a consultation, and the way back into a record from the animal rather than
        from the calendar.
      */}
      <section className="mt-6">
        <div className="flex items-center justify-between gap-3">
          <h2 className="text-base">{t('patients.treatments')}</h2>
          {/* The next visit, for this animal alone. Not for one that is incomplete, archived or
              dead, nor without an owner: a visit is a customer's. */}
          {record.customer_id && !record.draft && !record.archived && !record.date_of_death ? (
            <Button
              variant="accent"
              size="small"
              disabled={newAppointment.pending}
              onClick={() =>
                newAppointment.open({
                  customerId: record.customer_id ?? undefined,
                  patientId: record.id,
                })
              }
            >
              <Plus className="size-4" />
              {t('appointments.new')}
            </Button>
          ) : null}
        </div>
        <ul className="mt-2 flex flex-col gap-2">
          {(treatments.data ?? []).map((visit) => (
            <li key={visit.id}>
              {/* The visit's page, with this animal's tab open. */}
              <Link
                to="/appointments/$id"
                params={{ id: String(visit.appointment_id) }}
                search={{ tier: visit.id }}
                className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1 rounded-card border border-line bg-surface px-3 py-2 hover:bg-cream-soft"
              >
                <span className="numeric text-sm font-medium text-ink">
                  {visit.starts_at ? dateTime(visit.starts_at) : '—'}
                </span>
                {visit.treatment_reason ? (
                  <span className="min-w-0 flex-1 truncate text-sm text-ink-soft">
                    {visit.treatment_reason}
                  </span>
                ) : null}
                {visit.invoice_number ? (
                  <span className="numeric text-xs text-ink-faint">
                    {visit.invoice_number} · {t(`invoices.status_${visit.invoice_status}`)}
                  </span>
                ) : (
                  <span className="text-xs text-ink-faint">{t('invoices.noInvoice')}</span>
                )}
              </Link>
            </li>
          ))}
          {(treatments.data ?? []).length === 0 ? (
            <li className="rounded-card border border-dashed border-line-strong px-4 py-6 text-center text-sm text-ink-faint">
              {t('list.empty')}
            </li>
          ) : null}
        </ul>
      </section>
    </div>
  )
}
