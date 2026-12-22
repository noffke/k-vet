import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { act, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { ApiError } from '@/api/fetcher'
import { SavedNumberInput } from '@/components/SavedNumber'
import { AUTOSAVE_DEBOUNCE_MS } from '@/lib/autosave'

function show(onSave: (value: string) => Promise<unknown>) {
  render(
    <QueryClientProvider client={new QueryClient()}>
      <SavedNumberInput label="Menge" value="10" onSave={onSave} />
    </QueryClientProvider>,
  )
}

describe('SavedNumberInput', () => {
  beforeEach(() => vi.useFakeTimers())
  afterEach(() => vi.useRealTimers())

  const type = (...steps: string[]) => {
    const input = screen.getByLabelText('Menge')
    act(() => input.focus())
    for (const value of steps) fireEvent.change(input, { target: { value } })
    return input
  }
  const pause = () => act(() => vi.advanceTimersByTimeAsync(AUTOSAVE_DEBOUNCE_MS))

  it('saves the number typed, not every digit on the way to it', async () => {
    const onSave = vi.fn(async (_value: string) => undefined)
    show(onSave)
    type('1', '15', '150')
    await pause()
    expect(onSave.mock.calls).toEqual([['150.00']])
  })

  it('saves at once on leaving, showing the new number until it is stored', async () => {
    const onSave = vi.fn(() => new Promise(() => {}))
    show(onSave)
    const input = type('150')
    await act(async () => input.blur())
    expect(onSave).toHaveBeenCalledWith('150.00')
    expect(input).toHaveValue('150')
  })

  it('shows the stored number again after a refusal, or when cleared', async () => {
    const onSave = vi.fn(async () => {
      throw new ApiError(422, 'validation failed', [])
    })
    show(onSave)
    const input = type('15')
    await act(async () => input.blur())
    expect(input).toHaveValue('10')

    type('2', '')
    await act(async () => input.blur())
    await pause()
    expect(onSave).toHaveBeenCalledTimes(1)
    expect(input).toHaveValue('10')
  })
})
