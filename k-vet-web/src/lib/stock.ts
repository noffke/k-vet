import type { QueryClient } from '@tanstack/react-query'
import {
  getGetDashboardQueryKey,
  getListAppointmentsQueryKey,
  getListDrugsQueryKey,
  getListLotsQueryKey,
} from '@/api/generated/endpoints'

/** An appointment, or its Mitbringen list: `/api/appointments/{id}[/reminders]`. */
const APPOINTMENT_OR_REMINDERS = /^\/api\/appointments\/\d+(\/reminders)?$/

/**
 * The stock changed — a Wareneingang, a delivery, a correction, a reminder taken into a
 * position. What reads the stock is read again: the Apotheke, and what Mitbringen counts from it
 * (2026-12-14) — the reminders' "Bestand reicht nicht", the Termine list's chip and the
 * dashboard's "Für Mitbringen bestellen", which a covering intake makes disappear.
 */
export async function stockChanged(client: QueryClient): Promise<void> {
  await Promise.all([
    client.invalidateQueries({ queryKey: getListLotsQueryKey() }),
    client.invalidateQueries({ queryKey: getListDrugsQueryKey() }),
    client.invalidateQueries({ queryKey: getGetDashboardQueryKey() }),
    client.invalidateQueries({ queryKey: getListAppointmentsQueryKey() }),
    client.invalidateQueries({
      predicate: (query) => {
        const [key] = query.queryKey
        return typeof key === 'string' && APPOINTMENT_OR_REMINDERS.test(key)
      },
    }),
  ])
}
