import i18next from 'i18next'
import { describe, expect, it } from 'vitest'
import '@/lib/i18n'
import { formatQuantity, type Locale } from '@/lib/format'
import { unitName, withUnit } from '@/lib/units'

/**
 * A drug's unit agrees with its number (2026-12-16): the singular for exactly one, the plural
 * for anything else — decimals and zero too — as the invoice PDF has it (`DrugUnit::de`).
 */
describe('a quantity in a drug unit', () => {
  const amount = (locale: Locale, value: string, unit: Parameters<typeof withUnit>[3]) =>
    withUnit(i18next.getFixedT(locale), formatQuantity(value, locale), value, unit)

  it('is singular for one and plural otherwise, in German', () => {
    expect(amount('de-DE', '1.00', 'tablet')).toBe('1 Tablette')
    expect(amount('de-DE', '2', 'tablet')).toBe('2 Tabletten')
    expect(amount('de-DE', '1.5', 'tablet')).toBe('1,5 Tabletten')
    expect(amount('de-DE', '0', 'tablet')).toBe('0 Tabletten')
    expect(amount('de-DE', '1', 'dose')).toBe('1 Dosis')
    expect(amount('de-DE', '3', 'dose')).toBe('3 Dosen')
    expect(amount('de-DE', '1', 'piece')).toBe('1 Stück')
    expect(amount('de-DE', '5', 'piece')).toBe('5 Stück')
    expect(amount('de-DE', '250', 'ml')).toBe('250 ml')
    expect(amount('de-DE', '5', 'gram')).toBe('5 g')
    expect(amount('de-DE', '2', 'original_pack')).toBe('2 Originalpackungen')
  })

  it('is singular for one and plural otherwise, in English', () => {
    expect(amount('en-US', '1', 'tablet')).toBe('1 tablet')
    expect(amount('en-US', '1.5', 'tablet')).toBe('1.5 tablets')
    expect(amount('en-US', '2', 'ampoule')).toBe('2 ampoules')
    expect(amount('en-US', '1', 'original_pack')).toBe('1 original pack')
  })

  it('is the bare number without a unit', () => {
    expect(amount('de-DE', '3', null)).toBe('3')
  })
})

describe('a drug unit alone', () => {
  it('names one for one, and many otherwise or without a count', () => {
    const t = i18next.getFixedT('de-DE')
    expect(unitName(t, 'tablet', 1)).toBe('Tablette')
    expect(unitName(t, 'tablet', '1.00')).toBe('Tablette')
    expect(unitName(t, 'tablet', '2')).toBe('Tabletten')
    expect(unitName(t, 'tablet')).toBe('Tabletten')
    expect(unitName(t, 'capsule', null)).toBe('Kapseln')
    expect(unitName(t, null, 1)).toBe('')
    expect(unitName(i18next.getFixedT('en-US'), 'bottle', 1)).toBe('bottle')
  })
})
