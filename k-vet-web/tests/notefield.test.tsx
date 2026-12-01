import { act, fireEvent, render, screen } from '@testing-library/react'
import { beforeAll, describe, expect, it, vi } from 'vitest'
import { NoteField } from '@/components/NoteField'
import i18n from '@/lib/i18n'

beforeAll(async () => {
  await i18n.changeLanguage('de')
})

function Note({
  value = null,
  onChange = () => undefined,
  onCommit = () => undefined,
}: {
  value?: string | null
  onChange?: (value: string | null) => void
  onCommit?: () => void
}) {
  return (
    <NoteField
      label="Notiz"
      addLabel="Notiz hinzufügen"
      value={value}
      onChange={onChange}
      onCommit={onCommit}
    />
  )
}

/**
 * A rarely written text (2026-12-01): no box until it is asked for, then text until it is
 * clicked — and emptied, the button again.
 */
describe('a note', () => {
  it('is only a button while there is none', () => {
    render(<Note />)
    expect(screen.getByRole('button', { name: 'Notiz hinzufügen' })).toBeInTheDocument()
    expect(screen.queryByRole('textbox')).toBeNull()
  })

  it('is typed into once asked for, and read as text once left', () => {
    const onChange = vi.fn()
    const onCommit = vi.fn()
    render(<Note onChange={onChange} onCommit={onCommit} />)
    fireEvent.click(screen.getByRole('button', { name: 'Notiz hinzufügen' }))
    const field = screen.getByLabelText('Notiz')
    expect(field).toHaveFocus()

    fireEvent.change(field, { target: { value: 'Tor hinten, Hund ängstlich' } })
    expect(onChange).toHaveBeenLastCalledWith('Tor hinten, Hund ängstlich')
    act(() => field.blur())
    expect(onCommit).toHaveBeenCalledTimes(1)

    expect(screen.queryByRole('textbox')).toBeNull()
    const text = screen.getByRole('button', { name: /^Notiz bearbeiten/ })
    expect(text).toHaveTextContent('Tor hinten, Hund ängstlich')
  })

  it('opens again where the text is clicked', () => {
    render(<Note value="Klingel defekt" />)
    fireEvent.click(screen.getByRole('button', { name: /^Notiz bearbeiten/ }))
    expect(screen.getByLabelText('Notiz')).toHaveValue('Klingel defekt')
  })

  it('emptied, is the button again', () => {
    const onChange = vi.fn()
    render(<Note value="Klingel defekt" onChange={onChange} />)
    fireEvent.click(screen.getByRole('button', { name: /^Notiz bearbeiten/ }))
    const field = screen.getByLabelText('Notiz')
    fireEvent.change(field, { target: { value: '   ' } })
    expect(onChange).toHaveBeenLastCalledWith(null)
    act(() => field.blur())
    expect(screen.getByRole('button', { name: 'Notiz hinzufügen' })).toBeInTheDocument()
  })
})
