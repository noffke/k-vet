import { useQueryClient } from '@tanstack/react-query'
import { useNavigate } from '@tanstack/react-router'
import { CalendarPlus, Plus } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import {
  getListPatientsQueryKey,
  useCreatePatient,
  useListPatients,
} from '@/api/generated/endpoints'
import type { Customer } from '@/api/generated/model'
import { Button } from '@/components/ui/button'
import { useNewAppointment } from '../appointments/newAppointment'

/** The customer's animals. */
export function CustomerPatients({ customer }: { customer: Customer }) {
  const { t } = useTranslation()
  const client = useQueryClient()
  const navigate = useNavigate()
  const customerId = customer.id
  const patients = useListPatients({ customer_id: customerId })
  const createPatient = useCreatePatient()
  const newAppointment = useNewAppointment()

  return (
    <section className="mt-6">
      <div className="flex items-center justify-between gap-3">
        <h2 className="text-base">{t('customers.patients')}</h2>
        <Button
          variant="accent"
          size="small"
          disabled={customer.draft}
          onClick={() =>
            createPatient.mutate(
              { data: { customer_id: customerId } },
              {
                onSuccess: async (patient) => {
                  await client.invalidateQueries({ queryKey: getListPatientsQueryKey() })
                  await navigate({
                    to: '/patients/$id',
                    params: { id: String(patient.id) },
                  })
                },
              },
            )
          }
        >
          <Plus className="size-4" />
          {t('patients.new')}
        </Button>
      </div>
      <ul className="mt-2 flex flex-col gap-2">
        {(patients.data ?? []).map((patient) => (
          <li key={patient.id} className="flex items-stretch gap-2">
            <button
              type="button"
              onClick={() =>
                void navigate({ to: '/patients/$id', params: { id: String(patient.id) } })
              }
              className="min-w-0 flex-1 rounded-card border border-line bg-surface px-3 py-2 text-left hover:bg-cream-soft"
            >
              <span className="font-medium text-ink">{patient.name ?? t('patients.new')}</span>
              <span className="ml-2 text-sm text-ink-soft">{patient.species ?? ''}</span>
            </button>
            {/* A visit for this animal alone — beside the row, not inside its button. An
                incomplete animal cannot go on a visit yet. */}
            {patient.draft || customer.draft || customer.archived ? null : (
              <Button
                variant="ghost"
                size="icon"
                className="self-center"
                aria-label={t('appointments.newFor', { name: patient.name ?? '' })}
                title={t('appointments.newFor', { name: patient.name ?? '' })}
                disabled={newAppointment.pending}
                onClick={() => newAppointment.open({ customerId, patientId: patient.id })}
              >
                <CalendarPlus className="size-4" />
              </Button>
            )}
          </li>
        ))}
      </ul>
    </section>
  )
}
