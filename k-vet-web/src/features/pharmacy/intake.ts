import type {
  CreateIntake,
  Packaging,
  PatchStockIntakeDraft,
  StockIntakeDraft,
} from '@/api/generated/model'
import { todayIso } from '@/lib/format'

/**
 * One Wareneingang as it is being entered: what arrived, and the list price.
 *
 * The list price is a field like the others (2026-12-15): it shows the original's current price,
 * and whatever is in it when the intake is booked is the price confirmed — booking *is* saying
 * "Preis korrekt". A wholesaler price that changed is typed over it; `null` means untouched, so
 * the current one stands.
 */
export interface IntakeDraft {
  arrivalDate: string | null
  packages: string | null
  batch: string
  expiry: string | null
  listPrice: string | null
}

export function freshIntake(): IntakeDraft {
  return { arrivalDate: todayIso(), packages: '1', batch: '', expiry: null, listPrice: null }
}

/** The list price the intake would book: the one typed, else the original's current one. */
function bookedListPrice(draft: IntakeDraft, original: Packaging): string | null {
  return draft.listPrice ?? original.list_price_net ?? null
}

/**
 * What booking still needs, by the server's field names (so `IncompleteBadge` and the field
 * labels name them): at least one whole package, and a list price above zero.
 */
export function missingForBooking(draft: IntakeDraft, original: Packaging): string[] {
  const missing: string[] = []
  const packages = Number(draft.packages)
  if (!draft.packages || !Number.isInteger(packages) || packages <= 0) {
    missing.push('packages_received')
  }
  if (!(Number(bookedListPrice(draft, original)) > 0)) missing.push('list_price_net')
  return missing
}

export function canBook(draft: IntakeDraft, original: Packaging): boolean {
  return missingForBooking(draft, original).length === 0
}

/** The request: the list price goes with it and is stored together with the lot. */
export function intakeBody(draft: IntakeDraft, original: Packaging): CreateIntake {
  return {
    arrival_date: draft.arrivalDate,
    packages_received: Number(draft.packages),
    batch_number: draft.batch.trim() || null,
    expiration_date: draft.expiry,
    list_price_net: bookedListPrice(draft, original),
  }
}

/**
 * What is kept on the server while the intake is entered (2026-12-15): every field as the page
 * shows it, so a draft resumed later is the intake as it was left. A package count that is no
 * whole number yet is kept as missing.
 */
export function draftFields(draft: IntakeDraft): PatchStockIntakeDraft {
  const packages = Number(draft.packages)
  return {
    arrival_date: draft.arrivalDate,
    packages_received: draft.packages && Number.isInteger(packages) ? packages : null,
    batch_number: draft.batch,
    expiration_date: draft.expiry,
    list_price_net: draft.listPrice,
  }
}

/** An intake kept as a draft, back on the page. */
export function fromDraft(record: StockIntakeDraft): IntakeDraft {
  return {
    arrivalDate: record.arrival_date ?? null,
    packages:
      record.packages_received === null || record.packages_received === undefined
        ? null
        : String(record.packages_received),
    batch: record.batch_number ?? '',
    expiry: record.expiration_date ?? null,
    listPrice: record.list_price_net ?? null,
  }
}
