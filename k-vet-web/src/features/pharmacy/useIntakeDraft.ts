import { useQueryClient } from '@tanstack/react-query'
import { useCallback, useRef } from 'react'
import { ApiError } from '@/api/fetcher'
import {
  bookIntakeDraft,
  createIntakeDraft,
  deleteIntakeDraft,
  getListIntakeDraftsQueryKey,
  patchIntakeDraft,
} from '@/api/generated/endpoints'
import type { Lot, PatchStockIntakeDraft, StockIntakeDraft } from '@/api/generated/model'
import { useAutoSave } from '@/lib/autosave'
import { draftFields, type IntakeDraft } from './intake'

interface Options {
  /** A draft already kept — resumed from the drug's page, or the delivery's pack after a reload. */
  initialId?: number | null
  /** The first save made the draft: for the URL, or the delivery's session storage. */
  onCreated?: (record: StockIntakeDraft) => void
  /**
   * The kept intake is no longer there — booked or deleted from the drug's page or another tab
   * meanwhile. The page drops it rather than booking it a second time.
   */
  onGone?: () => void
}

/** The draft was booked or deleted elsewhere. */
const isGone = (caught: unknown) => caught instanceof ApiError && caught.status === 404

/**
 * Keeps a Wareneingang on the server while it is entered (2026-12-15): nothing the vet types is
 * lost to a forgotten "Preis korrekt – hinzufügen". There is no record until the first real input
 * — a field typed, a pack scanned — so a page opened and left leaves nothing behind; then one
 * `POST` makes the draft and `useAutoSave` patches it (debounced, flushed on leaving).
 *
 * `book` and `discard` flush first, so they act on what the page shows. Both leave the hook
 * ready for the next intake — the delivery page books pack after pack through one hook.
 */
export function useIntakeDraft(
  drugId: number | undefined,
  { initialId = null, onCreated, onGone }: Options,
) {
  const client = useQueryClient()
  const id = useRef<number | null>(initialId)
  const creating = useRef<Promise<StockIntakeDraft> | null>(null)
  // The packaging the next draft is made for: the delivery's pack in hand changes it.
  const packagingId = useRef<number | undefined>(undefined)
  const onCreatedRef = useRef(onCreated)
  onCreatedRef.current = onCreated
  const onGoneRef = useRef(onGone)
  onGoneRef.current = onGone

  const autosave = useAutoSave<PatchStockIntakeDraft>({
    save: async (patch) => {
      if (id.current !== null) {
        try {
          return await patchIntakeDraft(id.current, patch)
        } catch (caught) {
          if (isGone(caught)) {
            id.current = null
            onGoneRef.current?.()
          }
          throw caught
        }
      }
      if (creating.current) return patchIntakeDraft((await creating.current).id, patch)
      const target = packagingId.current
      if (target === undefined) throw new Error('no packaging to keep the intake for')
      const created = createIntakeDraft(target, patch)
      creating.current = created
      try {
        const record = await created
        id.current = record.id
        onCreatedRef.current?.(record)
        return record
      } finally {
        // A failed creation is tried again by the next save, not awaited forever.
        creating.current = null
      }
    },
    onSaved: () => {
      if (drugId !== undefined) {
        void client.invalidateQueries({ queryKey: getListIntakeDraftsQueryKey(drugId) })
      }
    },
  })

  /** Keeps the intake as the page shows it — every field, the first save included. */
  const save = useCallback(
    (forPackaging: number, intake: IntakeDraft) => {
      packagingId.current = forPackaging
      autosave.set(draftFields(intake))
    },
    [autosave.set],
  )

  const done = useCallback(async () => {
    id.current = null
    creating.current = null
    if (drugId !== undefined) {
      await client.invalidateQueries({ queryKey: getListIntakeDraftsQueryKey(drugId) })
    }
  }, [client, drugId])

  /** Books the kept intake; `null` when nothing was ever kept — the caller books directly. */
  const book = useCallback(async (): Promise<Lot | null> => {
    await autosave.flush()
    if (id.current === null) return null
    try {
      const lot = await bookIntakeDraft(id.current)
      await done()
      return lot
    } catch (caught) {
      if (isGone(caught)) {
        await done()
        onGoneRef.current?.()
      }
      throw caught
    }
  }, [autosave.flush, done])

  /** Deletes the kept intake, if there is one. */
  const discard = useCallback(async () => {
    await autosave.flush()
    if (id.current !== null) {
      try {
        await deleteIntakeDraft(id.current)
      } catch (caught) {
        // Gone already is what was asked for.
        if (!isGone(caught)) throw caught
      }
    }
    await done()
  }, [autosave.flush, done])

  /** Lets go of the kept intake without deleting it: it waits on its drug's page. */
  const release = useCallback(async () => {
    await autosave.flush()
    await done()
  }, [autosave.flush, done])

  return {
    save,
    book,
    discard,
    release,
    state: autosave.state,
    fieldErrors: autosave.fieldErrors,
    error: autosave.error,
  }
}
