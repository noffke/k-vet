import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { act, renderHook, waitFor } from '@testing-library/react'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { ApiError } from '@/api/fetcher'
import { useQuoteDraft } from '@/features/quote/useQuoteDraft'

const api = vi.hoisted(() => ({
  createQuote: vi.fn(),
  patchQuote: vi.fn(),
  deleteQuote: vi.fn(),
  getQuote: vi.fn(),
}))
vi.mock('@/api/generated/endpoints', async () => {
  const { useQuery } = await import('@tanstack/react-query')
  return {
    ...api,
    getGetQuoteQueryKey: (id: number) => ['quote', id],
    getListOpenQuotesQueryKey: () => ['open-quotes'],
    useGetQuote: (id: number, options: { query: { enabled: boolean } }) =>
      useQuery({ queryKey: ['quote', id], queryFn: () => api.getQuote(id), ...options.query }),
  }
})

const stored = { id: 5, customer_id: 3, name: 'Müller', note: null, lines: [], draft: false }

function setup(id: number | undefined) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return renderHook(() => useQuoteDraft(id, () => {}), {
    wrapper: ({ children }) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    ),
  })
}

describe('useQuoteDraft', () => {
  beforeEach(() => {
    vi.resetAllMocks()
    api.getQuote.mockResolvedValue(stored)
    api.patchQuote.mockResolvedValue(stored)
  })

  it('stores the last change when the page is left right after it', async () => {
    const { result, unmount } = setup(5)
    await waitFor(() => expect(result.current.loaded).toBe(true))
    act(() => result.current.edit((draft) => ({ ...draft, note: 'eilt' }), 'fields'))
    unmount()
    expect(api.patchQuote).toHaveBeenCalledWith(5, expect.objectContaining({ note: 'eilt' }))
  })

  it('says when a quote to be kept was not stored', async () => {
    const { result } = setup(5)
    await waitFor(() => expect(result.current.loaded).toBe(true))
    api.patchQuote.mockRejectedValueOnce(new TypeError('Failed to fetch'))
    const next = { ...result.current.draft, customerId: 7 }
    await act(async () => expect(await result.current.store(next)).toBe(false))
    await act(async () => expect(await result.current.store(next)).toBe(true))
  })

  it('is not to be edited before the stored quote is there, nor when it did not load', async () => {
    api.getQuote.mockRejectedValue(new ApiError(500, 'down', []))
    const { result } = setup(5)
    expect(result.current.loaded).toBe(false)
    await waitFor(() => expect(result.current.loadFailed).toBe(true))
    expect(result.current.loaded).toBe(false)
  })

  it('stores the note although a position is refused, and still names the position', async () => {
    const { result } = setup(5)
    await waitFor(() => expect(result.current.loaded).toBe(true))
    api.patchQuote.mockImplementation(async (_id: number, data: { lines?: unknown }) => {
      if (data.lines) {
        throw new ApiError(422, 'validation failed', [
          { field: 'lines.0.quantity', message: 'item.subsetStep' },
        ])
      }
      return stored
    })
    act(() => {
      result.current.edit((draft) => draft, 'lines')
      result.current.edit((draft) => ({ ...draft, note: 'eilt' }), 'fields')
    })
    await act(async () => void (await result.current.autoSave.flush()))
    expect(api.patchQuote.mock.lastCall?.[1]).toMatchObject({ note: 'eilt' })
    expect(api.patchQuote.mock.lastCall?.[1]).not.toHaveProperty('lines')
    expect(result.current.autoSave.fieldErrors).toEqual({ 'lines.0.quantity': 'item.subsetStep' })
  })

  it('creates nothing any more once discarded', async () => {
    const { result, unmount } = setup(undefined)
    act(() => result.current.edit((draft) => ({ ...draft, name: 'Anruf' }), 'fields'))
    await act(() => result.current.discard())
    unmount()
    expect(api.createQuote).not.toHaveBeenCalled()
    expect(api.deleteQuote).not.toHaveBeenCalled()
  })
})
