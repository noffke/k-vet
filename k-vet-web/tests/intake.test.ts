import { describe, expect, it } from 'vitest'
import type { Packaging, StockIntakeDraft } from '@/api/generated/model'
import {
  draftFields,
  freshIntake,
  fromDraft,
  intakeBody,
  missingForBooking,
} from '@/features/pharmacy/intake'

const original = { id: 3, kind: 'original', list_price_net: '10.00' } as Packaging

/**
 * A Wareneingang as the page holds it (2026-12-15): the list price is a field, booking confirms
 * it, and what is entered is kept on the server as it is shown.
 */
describe('intake', () => {
  it('books with the current list price unless one was typed', () => {
    const fresh = freshIntake()
    expect(missingForBooking(fresh, original)).toEqual([])
    expect(intakeBody(fresh, original).list_price_net).toBe('10.00')
    expect(intakeBody({ ...fresh, listPrice: '12.40' }, original).list_price_net).toBe('12.40')
  })

  it('names what booking still needs: whole packages and a price above zero', () => {
    const fresh = freshIntake()
    expect(missingForBooking({ ...fresh, packages: null }, original)).toEqual(['packages_received'])
    expect(missingForBooking({ ...fresh, packages: '0' }, original)).toEqual(['packages_received'])
    expect(missingForBooking({ ...fresh, listPrice: '0' }, original)).toEqual(['list_price_net'])
    expect(missingForBooking(fresh, { ...original, list_price_net: null } as Packaging)).toEqual([
      'list_price_net',
    ])
  })

  it('keeps every field on the server, and resumes it as it was left', () => {
    const typed = {
      arrivalDate: '2026-12-14',
      packages: '3',
      batch: 'CH-1',
      expiry: '2029-01-31',
      listPrice: '12.00',
    }
    const fields = draftFields(typed)
    expect(fields).toEqual({
      arrival_date: '2026-12-14',
      packages_received: 3,
      batch_number: 'CH-1',
      expiration_date: '2029-01-31',
      list_price_net: '12.00',
    })
    expect(draftFields({ ...typed, packages: null }).packages_received).toBeNull()

    const kept = { id: 9, ...fields, missing_fields: [] } as unknown as StockIntakeDraft
    expect(fromDraft(kept)).toEqual(typed)
    expect(fromDraft({ ...kept, packages_received: null, batch_number: null })).toMatchObject({
      packages: null,
      batch: '',
    })
  })
})
