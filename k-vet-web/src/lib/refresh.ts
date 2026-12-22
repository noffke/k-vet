import type { QueryClient } from '@tanstack/react-query'
import {
  getGetDashboardQueryKey,
  getGetInvoiceQueryKey,
  getGetTreatmentQueryKey,
  getListAppointmentsQueryKey,
  getListInvoicesQueryKey,
  getListTreatmentItemsQueryKey,
  getPickerItemsQueryKey,
} from '@/api/generated/endpoints'

/** A treatment's positions changed: read again what shows them, or counts from them. */
export async function treatmentChanged(client: QueryClient, treatmentId: number): Promise<void> {
  await Promise.all([
    client.invalidateQueries({ queryKey: getListTreatmentItemsQueryKey(treatmentId) }),
    client.invalidateQueries({ queryKey: getGetTreatmentQueryKey(treatmentId) }),
    // The lists and the dashboard say whether a PDF still matches; read afresh when shown.
    client.invalidateQueries({ queryKey: getListAppointmentsQueryKey() }),
    client.invalidateQueries({ queryKey: getGetDashboardQueryKey() }),
    // A drug line takes stock off the shelf or puts it back: the picker's figures move with it.
    client.invalidateQueries({ queryKey: getPickerItemsQueryKey() }),
  ])
}

/** An invoice took a step, or its mail did: its own page, its visit, and every list naming it. */
export async function invoiceChanged(
  client: QueryClient,
  { treatmentId, invoiceId }: { treatmentId: number; invoiceId: number },
): Promise<void> {
  await Promise.all([
    client.invalidateQueries({ queryKey: getGetInvoiceQueryKey(invoiceId) }),
    client.invalidateQueries({ queryKey: getGetTreatmentQueryKey(treatmentId) }),
    client.invalidateQueries({ queryKey: getListInvoicesQueryKey() }),
    client.invalidateQueries({ queryKey: getListAppointmentsQueryKey() }),
    client.invalidateQueries({ queryKey: getGetDashboardQueryKey() }),
  ])
}
