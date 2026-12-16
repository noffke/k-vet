import type { TFunction } from 'i18next'
import type { DrugUnit } from '@/api/generated/model'

/**
 * A drug's unit is one of a fixed list (migration 0051), each with its singular and plural in
 * both languages: "1 Tablette", "2 Tabletten", "1,5 Tabletten". The singular is for exactly one,
 * as the invoice PDF has it (`DrugUnit::de`). Pages reach these through `useLocaleFormat`
 * (`amount`, `unitName`); the plain functions are for code that is handed `t`.
 */

type Value = string | number | null | undefined

/** How many, for the plural: one is one, anything else — nothing too — is many. */
function countOf(value: Value): number {
  const number = typeof value === 'number' ? value : Number.parseFloat(value ?? '')
  return Number.isFinite(number) ? number : 0
}

/** The unit alone, as many as `value` says: "Tablette" for 1, else "Tabletten". */
export function unitName(t: TFunction, unit: DrugUnit | null | undefined, value?: Value): string {
  if (!unit) return ''
  return t(`unitName.${unit}`, { count: countOf(value) })
}

/** `formatted` — the quantity as the page shows it — with its unit: "2 Tabletten", "1 Tablette". */
export function withUnit(
  t: TFunction,
  formatted: string,
  value: Value,
  unit: DrugUnit | null | undefined,
): string {
  if (!unit) return formatted
  return t(`unit.${unit}`, { count: countOf(value), amount: formatted })
}
