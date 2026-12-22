import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { ApiError, onSignedIn } from '@/api/fetcher'

/**
 * Auto-save (research R4, Constitution III — the top UX requirement).
 *
 * Every screen creates its record first and then PATCHes changed fields:
 *   - changes are merged into one pending patch and sent 600 ms after the last keystroke
 *   - `flush()` sends immediately (field blur, navigation, tab hidden)
 *   - the hook is field-level, so two fields edited in one burst travel in one request
 *   - one request at a time: what is typed meanwhile goes with the next one, so an older value
 *     never arrives after a newer one
 *   - a save that did not get through (no network, the server restarting, the session over)
 *     stays pending and is tried again: after a while, back online, signed in again, or with the
 *     next change — also after its page was left
 *   - 422 responses are surfaced per field; the stored record keeps its last valid value, and
 *     the other fields of the same patch are stored without the refused ones
 *
 * There is no save button anywhere in the application.
 */

export type SaveState = 'idle' | 'saving' | 'saved' | 'error'

export const AUTOSAVE_DEBOUNCE_MS = 600

/** Waits before trying again; the last one repeats while the page is open. */
export const RETRY_DELAYS_MS = [2_000, 5_000, 15_000, 30_000, 60_000]

export interface AutoSaveOptions<T extends object> {
  /** Sends the patch to the server and resolves with the updated record. */
  save: (patch: Partial<T>) => Promise<T>
  /** Called after a successful save — the place to update the query cache. */
  onSaved?: (record: T) => void
  debounceMs?: number
}

export interface AutoSave<T extends object> {
  /** Queues a field change. */
  set: (patch: Partial<T>) => void
  /**
   * Sends queued changes right away, after a save already under way. Resolves to whether
   * everything entered is stored now.
   */
  flush: () => Promise<boolean>
  /** Sends what failed or was refused once more. */
  retry: () => void
  /** Forgets everything unsaved — the record was deleted or is finished with. */
  reset: () => void
  state: SaveState
  /** Field-level errors of values the server refused and that were not changed since. */
  fieldErrors: Record<string, string>
  /** Message of the last failed save, if it was not a field-level problem. */
  error: string | null
}

/** Whether the same patch may get through later: nothing was said about its content. */
export function isTemporary(error: unknown): boolean {
  if (!(error instanceof ApiError)) return true
  return error.status >= 500 || [401, 408, 429].includes(error.status)
}

/** The patch's field an error is about: `lines.3.quantity` is about `lines`. */
const rootOf = (field: string): string => field.split('.')[0] ?? field

const isEmpty = (value: object): boolean => Object.keys(value).length === 0

function without<V extends object>(value: V, keys: string[]): V {
  return Object.fromEntries(Object.entries(value).filter(([key]) => !keys.includes(key))) as V
}

/** What the page shows about saving. */
interface Status {
  state: SaveState
  fieldErrors: Record<string, string>
  error: string | null
}

const INITIAL: Status = { state: 'idle', fieldErrors: {}, error: null }

/** The queue behind one `useAutoSave`. Lives on after its page while something is unsent. */
class SaveQueue<T extends object> {
  save: (patch: Partial<T>) => Promise<T> = () => Promise.reject(new Error('not mounted'))
  onSaved: ((record: T) => void) | undefined
  debounceMs = AUTOSAVE_DEBOUNCE_MS
  mounted = false

  private status = INITIAL
  private pending: Partial<T> = {}
  /** Refused by the server for what they are: sent again only when changed or asked for. */
  private refused: Partial<T> = {}
  private sending: Partial<T> = {}
  private running: Promise<void> | null = null
  /** Whether the pending patch is to go out now, rather than after the typing pause. */
  private due = false
  private attempts = 0
  private signedOut = false
  private debounce: ReturnType<typeof setTimeout> | undefined
  private again: ReturnType<typeof setTimeout> | undefined
  private stopListening: (() => void) | undefined

  private readonly show: (status: Status) => void

  constructor(show: (status: Status) => void) {
    this.show = show
  }

  set(patch: Partial<T>): void {
    this.pending = { ...this.pending, ...patch }
    this.refused = without(this.refused, Object.keys(patch))
    clearTimeout(this.debounce)
    this.debounce = setTimeout(() => void this.sendNow(), this.debounceMs)
  }

  async flush(): Promise<boolean> {
    await this.sendNow()
    return isEmpty(this.pending) && isEmpty(this.refused)
  }

  retry(): void {
    this.pending = { ...this.refused, ...this.pending }
    this.refused = {}
    void this.sendNow()
  }

  reset(): void {
    this.pending = {}
    this.refused = {}
    this.settle()
    this.update(INITIAL)
  }

  /**
   * The page is going away and takes a request under way with it: everything not known to be
   * stored goes out once more, now (`apiFetch` keeps such a request alive).
   */
  leave(): void {
    const patch = { ...this.sending, ...this.pending }
    if (isEmpty(patch) || this.signedOut) return
    clearTimeout(this.debounce)
    this.pending = {}
    this.save(patch).catch((error: unknown) => {
      // Still here after all (the page came back from the browser's cache).
      if (isTemporary(error)) this.keep(patch, error)
    })
  }

  private sendNow(): Promise<void> {
    clearTimeout(this.debounce)
    if (this.signedOut) return Promise.resolve()
    this.due = true
    this.running ??= this.work().finally(() => {
      this.running = null
    })
    return this.running
  }

  private async work(): Promise<void> {
    while (this.due && !isEmpty(this.pending)) {
      this.due = false
      const patch = this.pending
      this.pending = {}
      this.sending = patch
      this.update({ state: 'saving' })
      try {
        const record = await this.save(patch)
        this.sending = {}
        this.stored(patch)
        this.onSaved?.(record)
      } catch (error) {
        this.sending = {}
        if (isTemporary(error)) {
          this.keep(patch, error)
          return
        }
        this.refuse(patch, error)
      }
    }
  }

  private stored(patch: Partial<T>): void {
    this.settle()
    // Errors go with the values they are about; one on a field this record's page does not
    // send itself is answered by any save that goes through.
    const kept = Object.keys(this.refused)
    const fieldErrors = Object.fromEntries(
      Object.entries(this.status.fieldErrors).filter(
        ([field]) => kept.includes(rootOf(field)) && !(rootOf(field) in patch),
      ),
    )
    const clean = isEmpty(this.refused)
    this.update({
      state: clean ? 'saved' : 'error',
      fieldErrors,
      error: clean ? null : this.status.error,
    })
  }

  /** Did not get through: pending again, under whatever was typed meanwhile. */
  private keep(patch: Partial<T>, error: unknown): void {
    this.pending = { ...patch, ...this.pending }
    // A failed connection has no words of ours; the indicator's own say it.
    this.update({ state: 'error', error: error instanceof ApiError ? error.message : null })
    clearTimeout(this.again)
    this.listen()
    if (error instanceof ApiError && error.status === 401) {
      // The sign-in screen follows. Asking again before then only repeats the refusal.
      this.signedOut = true
      return
    }
    const last = RETRY_DELAYS_MS.length - 1
    if (!this.mounted && this.attempts > last) return
    const delay = RETRY_DELAYS_MS[Math.min(this.attempts, last)]
    this.attempts += 1
    this.again = setTimeout(() => void this.sendNow(), delay)
  }

  /** Refused for its content: the fields named stay with the page, the rest is sent alone. */
  private refuse(patch: Partial<T>, error: unknown): void {
    const named = error instanceof ApiError ? error.fieldErrors : []
    const fields = named.map((entry) => rootOf(entry.field)).filter((field) => field in patch)
    const rest = without(patch, fields)
    const separable = fields.length > 0
    const refused = separable ? without(patch, Object.keys(rest)) : patch
    // A value typed meanwhile replaces the refused one.
    this.refused = without({ ...this.refused, ...refused }, Object.keys(this.pending))
    if (separable && !isEmpty(rest)) {
      this.pending = { ...rest, ...this.pending }
      this.due = true
    }
    this.update({
      state: 'error',
      fieldErrors: {
        ...Object.fromEntries(
          Object.entries(this.status.fieldErrors).filter(([field]) => !(rootOf(field) in patch)),
        ),
        ...Object.fromEntries(named.map((entry) => [entry.field, entry.message])),
      },
      error: named.length > 0 ? null : error instanceof Error ? error.message : String(error),
    })
  }

  /** Nothing is waiting for a better moment any more. */
  private settle(): void {
    if (isEmpty(this.pending)) clearTimeout(this.debounce)
    clearTimeout(this.again)
    this.attempts = 0
    this.signedOut = false
    this.stopListening?.()
    this.stopListening = undefined
  }

  private listen(): void {
    if (this.stopListening) return
    const now = () => {
      this.signedOut = false
      void this.sendNow()
    }
    window.addEventListener('online', now)
    const stop = onSignedIn(now)
    this.stopListening = () => {
      window.removeEventListener('online', now)
      stop()
    }
  }

  private update(change: Partial<Status>): void {
    this.status = { ...this.status, ...change }
    this.show(this.status)
  }
}

export function useAutoSave<T extends object>({
  save,
  onSaved,
  debounceMs = AUTOSAVE_DEBOUNCE_MS,
}: AutoSaveOptions<T>): AutoSave<T> {
  const [status, setStatus] = useState<Status>(INITIAL)
  const queueRef = useRef<SaveQueue<T> | null>(null)
  queueRef.current ??= new SaveQueue<T>(setStatus)
  const queue = queueRef.current
  // Assigned on every render, so callers can pass inline closures without restarting anything.
  queue.save = save
  queue.onSaved = onSaved
  queue.debounceMs = debounceMs

  const set = useCallback((patch: Partial<T>) => queue.set(patch), [queue])
  const flush = useCallback(() => queue.flush(), [queue])
  const retry = useCallback(() => queue.retry(), [queue])
  const reset = useCallback(() => queue.reset(), [queue])

  // Leaving the page must not drop the last keystrokes.
  useEffect(() => {
    queue.mounted = true
    const onHide = () => {
      if (document.visibilityState === 'hidden') void queue.flush()
    }
    const onPageHide = () => queue.leave()
    document.addEventListener('visibilitychange', onHide)
    window.addEventListener('pagehide', onPageHide)
    return () => {
      document.removeEventListener('visibilitychange', onHide)
      window.removeEventListener('pagehide', onPageHide)
      queue.mounted = false
      // Unmount (e.g. route change) flushes as well.
      void queue.flush()
    }
  }, [queue])

  return useMemo(
    () => ({ set, flush, retry, reset, ...status }),
    [set, flush, retry, reset, status],
  )
}
