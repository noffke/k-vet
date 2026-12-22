import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { act, fireEvent, render, screen } from '@testing-library/react'
import { useState } from 'react'
import { describe, expect, it, vi } from 'vitest'
import { DateInput } from '@/components/DateInput'

interface PageProps {
  initial: string | null
  onChange: (value: string | null) => void
}

function Page({ initial, onChange }: PageProps) {
  const [value, setValue] = useState(initial)
  return (
    <DateInput
      label="Datum"
      value={value}
      onChange={(next) => {
        onChange(next)
        setValue(next)
      }}
    />
  )
}

function setup(initial: string | null) {
  const onChange = vi.fn()
  render(
    <QueryClientProvider client={new QueryClient()}>
      <Page initial={initial} onChange={onChange} />
    </QueryClientProvider>,
  )
  const input = screen.getByLabelText('Datum')
  act(() => input.focus())
  /** Key by key, as it is typed. */
  const type = (text: string) => {
    for (let end = 1; end <= text.length; end += 1) {
      fireEvent.change(input, { target: { value: text.slice(0, end) } })
    }
  }
  return { input, onChange, type }
}

describe('DateInput', () => {
  it('does not take 2020 for the date on the way to 2026', () => {
    const { input, onChange, type } = setup('2026-01-01')
    type('04.05.2026')
    expect(onChange.mock.calls).toEqual([['2026-05-04']])
    act(() => input.blur())
    expect(onChange).toHaveBeenCalledTimes(1)
    expect(input).toHaveValue('04.05.2026')
  })

  it('takes a two-digit year when the field is left', () => {
    const { input, onChange, type } = setup(null)
    type('4.5.26')
    expect(onChange).not.toHaveBeenCalled()
    act(() => input.blur())
    expect(onChange.mock.calls).toEqual([['2026-05-04']])
    expect(input).toHaveValue('04.05.2026')
  })

  it('clears the date when left empty, not while it is retyped', () => {
    const { input, onChange } = setup('2026-01-01')
    fireEvent.change(input, { target: { value: '' } })
    expect(onChange).not.toHaveBeenCalled()
    act(() => input.blur())
    expect(onChange.mock.calls).toEqual([[null]])
  })
})
