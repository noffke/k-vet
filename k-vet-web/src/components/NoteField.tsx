import { PencilLine, Plus } from 'lucide-react'
import { type FocusEvent, useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { TextAreaField } from '@/components/ui/field'
import { closeWhenReleased } from '@/lib/pointer'
import { cn } from '@/lib/utils'

interface NoteFieldProps {
  /** What the note is — "Notiz", "Warnhinweis", "Anmerkung Adresse": its heading and label. */
  label: string
  /** What starts an empty one: "Notiz hinzufügen". */
  addLabel: string
  value: string | null | undefined
  /** Every change, `null` once nothing but blanks is left — the caller's auto-save takes it. */
  onChange: (value: string | null) => void
  /** The text was left: the caller saves now. */
  onCommit: () => void
  error?: string | undefined
  className?: string | undefined
}

/**
 * A free text that is rarely written (2026-12-01): no box until it is asked for — "+ Notiz
 * hinzufügen" — then the text as text, the whole of it the button that opens it again, as a
 * position's value is. Typed into, it is the usual growing field; left, it is text once more,
 * and emptied it is the button again.
 */
export function NoteField({
  label,
  addLabel,
  value,
  onChange,
  onCommit,
  error,
  className,
}: NoteFieldProps) {
  const { t } = useTranslation()
  const [editing, setEditing] = useState(false)
  // What was typed shows at once; the record catches up with the save. It is followed when it
  // changes (another tab, a reload) — not when the field is left: the save is still on its way
  // then, and the note would vanish until it came back.
  const [text, setText] = useState(value ?? '')
  const typing = useRef(false)
  typing.current = editing
  useEffect(() => {
    if (!typing.current) setText(value ?? '')
  }, [value])

  if (editing || error) {
    return (
      <TextAreaField
        label={label}
        wrapperClassName={className}
        defaultValue={text}
        error={error}
        autoFocus
        // The cursor at the end: what is opened is usually added to.
        onFocus={(event: FocusEvent<HTMLTextAreaElement>) => {
          const end = event.currentTarget.value.length
          event.currentTarget.setSelectionRange(end, end)
        }}
        onChange={(event) => {
          setText(event.target.value)
          onChange(event.target.value.trim() ? event.target.value : null)
        }}
        onKeyDown={(event) => {
          if (event.key === 'Escape') event.currentTarget.blur()
        }}
        onBlur={() => {
          onCommit()
          // Left by a press elsewhere: the text shrinks only once that press is released.
          closeWhenReleased(() => setEditing(false))
        }}
      />
    )
  }

  if (!text.trim()) {
    return (
      <div className={className}>
        <Button size="small" variant="ghost" onClick={() => setEditing(true)}>
          <Plus className="size-4" />
          {addLabel}
        </Button>
      </div>
    )
  }

  return (
    <div className={cn('min-w-0', className)}>
      <p className="eyebrow">{label}</p>
      <button
        type="button"
        onClick={() => setEditing(true)}
        className={cn(
          'group -mx-2 mt-0.5 flex min-h-11 w-[calc(100%+1rem)] items-start gap-2 rounded-control px-2 py-1.5 text-left text-sm text-ink sm:min-h-9',
          'transition-colors hover:bg-sunken',
        )}
      >
        {/* Named by its content: the label alone must find the field, not this button. */}
        <span className="sr-only">{t('note.edit', { label })}: </span>
        <span className="min-w-0 flex-1 whitespace-pre-wrap [overflow-wrap:anywhere]">{text}</span>
        <PencilLine
          className="mt-0.5 size-3.5 shrink-0 text-ink-faint group-hover:text-rust"
          aria-hidden
        />
      </button>
    </div>
  )
}
