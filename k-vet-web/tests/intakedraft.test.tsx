import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { act, renderHook } from '@testing-library/react'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { StockIntakeDraft } from '@/api/generated/model'
import type { IntakeDraft } from '@/features/pharmacy/intake'
import { useIntakeDraft } from '@/features/pharmacy/useIntakeDraft'

const api = vi.hoisted(() => ({
  createIntakeDraft: vi.fn(),
  patchIntakeDraft: vi.fn(),
  bookIntakeDraft: vi.fn(),
  deleteIntakeDraft: vi.fn(),
}))
vi.mock('@/api/generated/endpoints', () => ({
  ...api,
  getListIntakeDraftsQueryKey: (id: number) => ['drafts', id],
}))

const intake = (packages: string): IntakeDraft => ({
  packages,
  batch: 'CH-1',
  expiry: '2027-01-31',
  listPrice: '10.00',
  arrivalDate: '2026-12-22',
})
const draft = { id: 5 } as StockIntakeDraft

function setup(initialId: number | null) {
  return renderHook(() => useIntakeDraft(1, { initialId }), {
    wrapper: ({ children }) => (
      <QueryClientProvider client={new QueryClient()}>{children}</QueryClientProvider>
    ),
  })
}

describe('booking a kept Wareneingang', () => {
  beforeEach(() => {
    vi.resetAllMocks()
    api.bookIntakeDraft.mockResolvedValue({ id: 9 })
    api.patchIntakeDraft.mockResolvedValue(draft)
  })

  it('is refused while the amount shown is not stored', async () => {
    api.patchIntakeDraft.mockRejectedValue(new TypeError('Failed to fetch'))
    const { result } = setup(5)
    act(() => result.current.save(2, intake('10')))
    await act(() => expect(result.current.book()).rejects.toThrow())
    expect(api.bookIntakeDraft).not.toHaveBeenCalled()

    api.patchIntakeDraft.mockResolvedValue(draft)
    await act(() => expect(result.current.book()).resolves.toEqual({ id: 9 }))
    expect(api.bookIntakeDraft).toHaveBeenCalledWith(5)
  })

  it('waits for the draft still being made, instead of booking beside it', async () => {
    let made: (record: StockIntakeDraft) => void = () => {}
    api.createIntakeDraft.mockReturnValue(
      new Promise<StockIntakeDraft>((resolve) => {
        made = resolve
      }),
    )
    const { result } = setup(null)
    act(() => result.current.save(2, intake('1')))
    act(() => window.dispatchEvent(new Event('visibilitychange')))
    let booked: Promise<unknown> = Promise.resolve()
    act(() => {
      booked = result.current.book()
    })
    await act(async () => made(draft))
    await act(async () => void (await booked))
    expect(await booked).toEqual({ id: 9 })
    expect(api.bookIntakeDraft).toHaveBeenCalledWith(5)
  })

  it('makes no new draft after one was discarded offline', async () => {
    vi.useFakeTimers()
    api.createIntakeDraft.mockRejectedValue(new TypeError('Failed to fetch'))
    const { result } = setup(null)
    act(() => result.current.save(2, intake('1')))
    await act(() => vi.advanceTimersByTimeAsync(600))
    await act(() => result.current.discard())
    await act(() => vi.advanceTimersByTimeAsync(120_000))
    expect(api.createIntakeDraft).toHaveBeenCalledTimes(1)
    vi.useRealTimers()
  })
})
