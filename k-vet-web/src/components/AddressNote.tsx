import { Signpost } from 'lucide-react'
import { type ReactNode, useState } from 'react'
import { useTranslation } from 'react-i18next'

/**
 * The customer's "Anmerkung Adresse" (2026-12-01) beside the address it belongs to: a signpost
 * that says there is a way to know, its text as the tooltip on the laptop — and, since a phone
 * has no hover, a tap shows it under the address.
 */
export function AddressWithNote({
  note,
  children,
}: {
  note: string | null | undefined
  /** The address, as the page shows it — the drive there in Google Maps. */
  children: ReactNode
}) {
  const { t } = useTranslation()
  const [open, setOpen] = useState(false)
  const text = note?.trim()
  if (!text) return <>{children}</>
  return (
    <div className="min-w-0">
      {/* Beside the address however it wraps: on a phone a long one takes two lines, and the
          signpost on a line of its own read as belonging to nothing. */}
      <div className="flex items-center gap-x-1">
        <div className="min-w-0">{children}</div>
        <button
          type="button"
          title={text}
          aria-label={t('field.addressNote')}
          aria-expanded={open}
          onClick={() => setOpen((shown) => !shown)}
          className="inline-flex min-h-11 min-w-11 shrink-0 items-center justify-center rounded-control text-rust hover:bg-sunken sm:min-h-9 sm:min-w-9"
        >
          <Signpost className="size-4" aria-hidden />
        </button>
      </div>
      {open ? (
        <p className="mb-1 rounded-control bg-sunken/70 px-2.5 py-1.5 text-sm text-ink whitespace-pre-wrap [overflow-wrap:anywhere]">
          {text}
        </p>
      ) : null}
    </div>
  )
}

/** In a list, only the mark: the row itself opens the appointment, where the note is read. */
export function AddressNoteMark({ note }: { note: string | null | undefined }) {
  const { t } = useTranslation()
  const text = note?.trim()
  if (!text) return null
  return (
    <span
      role="img"
      title={text}
      aria-label={`${t('field.addressNote')}: ${text}`}
      className="inline-flex shrink-0 align-[-0.15em] text-rust"
    >
      <Signpost className="size-3.5" aria-hidden />
    </span>
  )
}
