import { act, renderHook } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { ApiError } from '@/api/fetcher'
import { AUTOSAVE_DEBOUNCE_MS, RETRY_DELAYS_MS, useAutoSave } from '@/lib/autosave'

interface Customer {
  id?: number
  phone?: string | null
  home_city?: string | null
  email?: string | null
}

type Save = (patch: Partial<Customer>) => Promise<Customer>

const offline = () => new TypeError('Failed to fetch')
const stored: Save = async (patch) => ({ id: 1, ...patch })
const debounce = () => act(() => vi.advanceTimersByTimeAsync(AUTOSAVE_DEBOUNCE_MS))

/** A save that is answered when the test says so. */
function held() {
  let answer: () => void = () => {}
  let refuse: (error: unknown) => void = () => {}
  const save = vi.fn<Save>(
    (patch) =>
      new Promise((resolve, reject) => {
        answer = () => resolve({ id: 1, ...patch })
        refuse = reject
      }),
  )
  return { save, answer: () => answer(), refuse: (error: unknown) => refuse(error) }
}

describe('useAutoSave when a save fails', () => {
  beforeEach(() => {
    vi.useFakeTimers()
  })
  afterEach(() => {
    vi.useRealTimers()
  })

  it('sends what did not get through again with the next change', async () => {
    const save = vi.fn(stored).mockRejectedValueOnce(offline())
    const { result } = renderHook(() => useAutoSave<Customer>({ save }))
    act(() => result.current.set({ phone: '030 1' }))
    await debounce()
    expect(result.current.state).toBe('error')

    act(() => result.current.set({ home_city: 'Berlin' }))
    await debounce()
    expect(save).toHaveBeenLastCalledWith({ phone: '030 1', home_city: 'Berlin' })
    expect(result.current.state).toBe('saved')
  })

  it('keeps the newer value when the older one failed', async () => {
    const { save, refuse } = held()
    const { result } = renderHook(() => useAutoSave<Customer>({ save }))
    act(() => result.current.set({ phone: 'old' }))
    await debounce()
    act(() => result.current.set({ phone: 'new' }))
    await act(async () => refuse(offline()))
    act(() => void result.current.flush())
    expect(save).toHaveBeenLastCalledWith({ phone: 'new' })
  })

  it('tries again by itself, and at once when asked or back online', async () => {
    const save = vi.fn(stored).mockRejectedValueOnce(new ApiError(503, 'down', []))
    const { result } = renderHook(() => useAutoSave<Customer>({ save }))
    act(() => result.current.set({ phone: '1' }))
    await debounce()
    await act(() => vi.advanceTimersByTimeAsync(RETRY_DELAYS_MS[0] ?? 0))
    expect(save).toHaveBeenCalledTimes(2)
    expect(result.current.state).toBe('saved')

    save.mockRejectedValueOnce(offline())
    act(() => result.current.set({ phone: '2' }))
    await debounce()
    await act(async () => window.dispatchEvent(new Event('online')))
    expect(save).toHaveBeenLastCalledWith({ phone: '2' })
    expect(result.current.state).toBe('saved')

    save.mockRejectedValueOnce(offline())
    act(() => result.current.set({ phone: '3' }))
    await debounce()
    await act(async () => result.current.retry())
    expect(save).toHaveBeenLastCalledWith({ phone: '3' })
    expect(result.current.state).toBe('saved')
  })

  it('stores the other fields when one is refused, and keeps saying so', async () => {
    const save = vi.fn<Save>(async (patch) => {
      if (patch.phone === 'x') {
        throw new ApiError(422, 'validation failed', [{ field: 'phone', message: 'phone.invalid' }])
      }
      return { id: 1, ...patch }
    })
    const { result } = renderHook(() => useAutoSave<Customer>({ save }))
    act(() => result.current.set({ phone: 'x', home_city: 'Berlin' }))
    await debounce()
    expect(save).toHaveBeenLastCalledWith({ home_city: 'Berlin' })
    expect(result.current.fieldErrors).toEqual({ phone: 'phone.invalid' })
    expect(result.current.state).toBe('error')

    // A later save of something else does not make the refused number look stored.
    act(() => result.current.set({ email: 'a@b.de' }))
    await debounce()
    expect(save).toHaveBeenLastCalledWith({ email: 'a@b.de' })
    expect(result.current.fieldErrors).toEqual({ phone: 'phone.invalid' })
    expect(result.current.state).toBe('error')

    act(() => result.current.set({ phone: '030 1' }))
    await debounce()
    expect(result.current.fieldErrors).toEqual({})
    expect(result.current.state).toBe('saved')
  })

  it('does not let a refused change stop the ones after it', async () => {
    const save = vi.fn(stored).mockRejectedValueOnce(new ApiError(409, 'released', []))
    const { result } = renderHook(() => useAutoSave<Customer>({ save }))
    act(() => result.current.set({ phone: '1' }))
    await debounce()
    act(() => result.current.set({ home_city: 'Berlin' }))
    await debounce()
    expect(save).toHaveBeenLastCalledWith({ home_city: 'Berlin' })
    expect(result.current.state).toBe('error')
  })

  it('sends one save at a time', async () => {
    const { save, answer } = held()
    const { result } = renderHook(() => useAutoSave<Customer>({ save }))
    act(() => result.current.set({ phone: '1' }))
    await debounce()
    act(() => result.current.set({ phone: '12' }))
    await debounce()
    expect(save).toHaveBeenCalledTimes(1)
    await act(async () => answer())
    expect(save).toHaveBeenCalledTimes(2)
    expect(save).toHaveBeenLastCalledWith({ phone: '12' })
  })

  it('flush waits for the save under way and says whether all of it is stored', async () => {
    const { save, answer, refuse } = held()
    const { result } = renderHook(() => useAutoSave<Customer>({ save }))
    act(() => result.current.set({ phone: '1' }))
    await debounce()
    const done = vi.fn()
    act(() => void result.current.flush().then(done))
    await act(async () => {})
    expect(done).not.toHaveBeenCalled()
    await act(async () => answer())
    expect(done).toHaveBeenCalledWith(true)

    act(() => result.current.set({ phone: '2' }))
    const failed = vi.fn()
    act(() => void result.current.flush().then(failed))
    await act(async () => refuse(offline()))
    expect(failed).toHaveBeenCalledWith(false)
  })

  it('goes on trying after the page was left', async () => {
    const save = vi.fn(stored).mockRejectedValueOnce(offline())
    const { result, unmount } = renderHook(() => useAutoSave<Customer>({ save }))
    act(() => result.current.set({ phone: '1' }))
    unmount()
    await vi.advanceTimersByTimeAsync(RETRY_DELAYS_MS[0] ?? 0)
    expect(save).toHaveBeenCalledTimes(2)
  })

  it('sends everything unsaved when the page goes away, a save under way included', async () => {
    const { save } = held()
    const { result } = renderHook(() => useAutoSave<Customer>({ save }))
    act(() => result.current.set({ phone: '1' }))
    await debounce()
    act(() => result.current.set({ home_city: 'Berlin' }))
    act(() => void window.dispatchEvent(new Event('pagehide')))
    expect(save).toHaveBeenLastCalledWith({ phone: '1', home_city: 'Berlin' })
  })

  it('forgets what is unsaved when told to', async () => {
    const save = vi.fn(stored)
    const { result } = renderHook(() => useAutoSave<Customer>({ save }))
    act(() => result.current.set({ phone: '1' }))
    act(() => result.current.reset())
    await debounce()
    expect(save).not.toHaveBeenCalled()
    expect(await result.current.flush()).toBe(true)
  })
})
