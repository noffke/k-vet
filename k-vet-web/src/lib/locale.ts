import { useTranslation } from 'react-i18next'
import type { DrugUnit } from '@/api/generated/model'
import { useOperatorConfig } from '@/lib/config'
import {
  currencySymbol,
  formatDate,
  formatDateTime,
  formatMoney,
  formatNumber,
  formatPercent,
  formatQuantity,
  formatTime,
  formatUnitPrice,
  type Locale,
  parseDate,
  parseNumber,
  parseNumberToWire,
} from '@/lib/format'
import { currentLocale } from '@/lib/i18n'
import { unitName, withUnit } from '@/lib/units'

/**
 * Locale-bound formatters and parsers for components.
 *
 * Every screen formats through this hook, so switching the language re-renders
 * numbers, dates and money in the new locale's conventions (SC-010).
 */
export function useLocaleFormat() {
  // Subscribing to i18next re-renders the caller on a language switch.
  const { i18n, t } = useTranslation()
  const locale: Locale = (['de-DE', 'en-US'] as string[]).includes(i18n.language)
    ? (i18n.language as Locale)
    : currentLocale()
  // The operator's currency, not a hardcoded euro: the practice could be billed in CHF.
  const { currency } = useOperatorConfig()

  return {
    locale,
    /** ISO 4217 code, for the few places that need the currency itself. */
    currency,
    /** The currency sign alone — for a field that holds the amount without it. */
    currencySymbol: currencySymbol(locale, currency),
    number: (value: string | number | null | undefined, options?: Intl.NumberFormatOptions) =>
      formatNumber(value, locale, options),
    quantity: (value: string | number | null | undefined) => formatQuantity(value, locale),
    /** A quantity in a drug's unit, singular for exactly one: "2 Tabletten", "1 Tablette". */
    amount: (value: string | number | null | undefined, unit: DrugUnit | null | undefined) =>
      withUnit(t, formatQuantity(value, locale), value, unit),
    /**
     * A drug's unit alone, as many as `value` says — "Tablette" for one, else (and without a
     * value) "Tabletten": the suffix of a quantity field, "je Tablette" with 1.
     */
    unitName: (unit: DrugUnit | null | undefined, value?: string | number | null) =>
      unitName(t, unit, value),
    money: (value: string | number | null | undefined) => formatMoney(value, locale, currency),
    /** A price per tablet or ml, to up to four decimals. */
    unitPrice: (value: string | number | null | undefined) =>
      formatUnitPrice(value, locale, currency),
    percent: (value: string | number | null | undefined) => formatPercent(value, locale),
    date: (value: string | null | undefined) => formatDate(value, locale),
    dateTime: (value: string | null | undefined) => formatDateTime(value, locale),
    time: (value: string | null | undefined) => formatTime(value, locale),
    parseNumber: (input: string) => parseNumber(input, locale),
    parseNumberToWire: (input: string, decimals?: number) =>
      parseNumberToWire(input, locale, decimals),
    parseDate: (input: string, options?: { monthEnd?: boolean }) =>
      parseDate(input, locale, options),
  }
}
