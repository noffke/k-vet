import type { AutoSave, SaveState } from '@/lib/autosave'

/** One auto-save scope's state as the indicator shows it. */
export interface SaveStatus {
  state: SaveState
  error: string | null
  /** Sends what did not get through once more; absent when a field has to be corrected first. */
  onRetry?: (() => void) | undefined
}

/** What the indicator needs of an auto-save. */
export function saveStatus<T extends object>(autoSave: AutoSave<T>): SaveStatus {
  const correctable = Object.keys(autoSave.fieldErrors).length > 0
  return {
    state: autoSave.state,
    error: autoSave.error,
    onRetry: correctable ? undefined : autoSave.retry,
  }
}

const PRECEDENCE: Record<SaveState, number> = { error: 3, saving: 2, saved: 1, idle: 0 }

/**
 * One indicator for a page with several auto-save scopes — the appointment and the animal's
 * record share a page, and two "Gespeichert" side by side would crowd the phone's header and
 * say nothing the one does not.
 *
 * A failure anywhere wins, so it is never hidden behind a success elsewhere; then anything
 * still in flight; "saved" only once nothing is. "Erneut versuchen" is for every scope that
 * failed.
 */
export function combineSaveStatus(...statuses: SaveStatus[]): SaveStatus {
  const worst = statuses.reduce<SaveStatus>(
    (current, status) => (PRECEDENCE[status.state] > PRECEDENCE[current.state] ? status : current),
    { state: 'idle', error: null },
  )
  const retries = statuses.flatMap((status) =>
    status.state === 'error' && status.onRetry ? [status.onRetry] : [],
  )
  return {
    state: worst.state,
    error: worst.error,
    ...(retries.length > 0
      ? {
          onRetry: () => {
            for (const retry of retries) retry()
          },
        }
      : {}),
  }
}
