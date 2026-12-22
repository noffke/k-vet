import { useState } from 'react'
import { NumberInput, type NumberInputProps } from '@/components/NumberInput'
import { ValueCell, type ValueCellProps } from '@/components/ValueCell'
import { isTemporary, useAutoSave } from '@/lib/autosave'

interface Saved {
  /** Wire value as stored. */
  value: string | null | undefined
  /** Stores it; resolves once `value` is up to date. The caller reports a refusal. */
  onSave: (value: string) => Promise<unknown>
}

/**
 * One number of a record that has no page of its own — a position, a packaging, a line of a
 * Behandlungsgruppe — saved after the typing pause and on leaving the field, never per
 * keystroke: "150" on the way there is 1 and 15, and a drug given in steps of 10 ml refuses both.
 */
function useSavedNumber({ value, onSave }: Saved) {
  // What was typed and is not stored yet, so the old value does not flash up meanwhile.
  const [typed, setTyped] = useState<string | null>(null)
  const autoSave = useAutoSave<{ value: string }>({
    save: async (patch) => {
      const next = patch.value ?? ''
      try {
        await onSave(next)
      } catch (error) {
        // Refused: the field goes back to what is stored.
        if (!isTemporary(error)) settle(next)
        throw error
      }
      return { value: next }
    },
    onSaved: (record) => settle(record.value),
  })
  const settle = (saved: string) => setTyped((current) => (current === saved ? null : current))
  const forget = () => {
    setTyped(null)
    autoSave.reset()
  }

  return {
    value: typed ?? value,
    forget,
    onChange: (next: string | null) => {
      // These numbers cannot be empty: cleared and left, the stored one comes back.
      if (next === null) {
        forget()
        return
      }
      setTyped(next)
      autoSave.set({ value: next })
    },
    flush: () => void autoSave.flush(),
  }
}

export function SavedNumberInput({
  value,
  onSave,
  ...props
}: Omit<NumberInputProps, 'value' | 'onChange' | 'onBlur'> & Saved) {
  const saved = useSavedNumber({ value, onSave })
  return (
    <NumberInput {...props} value={saved.value} onChange={saved.onChange} onBlur={saved.flush} />
  )
}

export function SavedValueCell({
  value,
  onSave,
  display,
  onClose,
  action,
  ...props
}: Omit<ValueCellProps, 'value' | 'onChange' | 'display'> &
  Saved & {
    /** The value as it reads in the row. */
    display: (value: string | null | undefined) => string
  }) {
  const saved = useSavedNumber({ value, onSave })
  return (
    <ValueCell
      {...props}
      value={saved.value}
      display={display(saved.value)}
      onChange={saved.onChange}
      onClose={() => {
        saved.flush()
        onClose()
      }}
      action={
        action && {
          ...action,
          // It fetches the value anew, so one just typed is not to be stored after it.
          onClick: () => {
            saved.forget()
            action.onClick()
          },
        }
      }
    />
  )
}
