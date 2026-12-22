import { useQueryClient } from '@tanstack/react-query'
import { useCallback, useEffect, useRef, useState } from 'react'
import {
  createQuote,
  deleteQuote,
  getGetQuoteQueryKey,
  getListOpenQuotesQueryKey,
  patchQuote,
  useGetQuote,
} from '@/api/generated/endpoints'
import type { PatchQuote } from '@/api/generated/model'
import { useAutoSave } from '@/lib/autosave'
import { EMPTY_DRAFT, fromQuote, hasContent, type QuoteDraft, toLineInputs } from './quoteState'

/** Saved a little sooner than a text: the prices on the page come back with the save. */
const SAVE_DEBOUNCE_MS = 400

/** Which part of the draft has changes to store; what they are is read when they are sent. */
interface Changes {
  fields: true
  lines: true
}

/** What the server is sent of a draft. */
function patchOf(draft: QuoteDraft, withLines: boolean): PatchQuote {
  return {
    ...(draft.customerId !== null
      ? { customer_id: draft.customerId }
      : {
          address_street: draft.address.street.trim() || null,
          address_zip: draft.address.zip.trim() || null,
          address_city: draft.address.city.trim() || null,
        }),
    name: draft.name.trim() || null,
    note: draft.note.trim() || null,
    // Lines only when they changed: saving them prices them at today's catalogue, and a quote
    // reopened just to fix its note keeps what it was quoted at.
    ...(withLines ? { lines: toLineInputs(draft.lines) } : {}),
  }
}

/**
 * The Preisauskunft being put together: the page's working copy, and its auto-save. The first
 * save creates the record. One hook is one quote — the page starts afresh for another.
 */
export function useQuoteDraft(id: number | undefined, onCreated: (id: number) => void) {
  const client = useQueryClient()
  const quote = useGetQuote(id ?? 0, { query: { enabled: id !== undefined } })
  const [draft, setDraft] = useState<QuoteDraft>(EMPTY_DRAFT)
  const draftRef = useRef(draft)
  draftRef.current = draft
  const quoteId = useRef(id)
  /** Taken from the stored quote once: a save's answer never overwrites what is typed. */
  const [loaded, setLoaded] = useState(id === undefined)
  const onCreatedRef = useRef(onCreated)
  onCreatedRef.current = onCreated

  useEffect(() => {
    if (loaded || quote.data?.id !== id || !quote.data) return
    setDraft(fromQuote(quote.data))
    setLoaded(true)
  }, [id, loaded, quote.data])

  const autoSave = useAutoSave<Changes>({
    debounceMs: SAVE_DEBOUNCE_MS,
    save: async (changes) => {
      const current = draftRef.current
      const data = patchOf(current, changes.lines === true)
      if (quoteId.current === undefined) {
        if (!hasContent(current)) return { fields: true, lines: true }
        const created = await createQuote({ customer_id: null })
        quoteId.current = created.id
        onCreatedRef.current(created.id)
      }
      const target = quoteId.current
      try {
        client.setQueryData(getGetQuoteQueryKey(target), await patchQuote(target, data))
      } finally {
        void client.invalidateQueries({ queryKey: getListOpenQuotesQueryKey() })
      }
      return { fields: true, lines: true }
    },
  })

  const edit = useCallback(
    (change: (current: QuoteDraft) => QuoteDraft, what: keyof Changes) => {
      setDraft(change)
      autoSave.set({ [what]: true })
    },
    [autoSave.set],
  )

  /** Stores the draft as given, now; whether it is stored. */
  const store = useCallback(
    (next: QuoteDraft): Promise<boolean> => {
      draftRef.current = next
      setDraft(next)
      autoSave.set({ fields: true })
      return autoSave.flush()
    },
    [autoSave.set, autoSave.flush],
  )

  /** Drops the quote: nothing more is stored of it, and what is, is deleted. */
  const discard = useCallback(async () => {
    autoSave.reset()
    // A save under way may be the one creating the record.
    await autoSave.flush()
    autoSave.reset()
    if (quoteId.current === undefined) return
    await deleteQuote(quoteId.current)
    void client.invalidateQueries({ queryKey: getListOpenQuotesQueryKey() })
  }, [autoSave.flush, autoSave.reset, client])

  return {
    draft,
    draftRef,
    /** The record's id, once there is one — before the address carries it. */
    quoteId,
    /** What the server answered last: its prices, for the draft as it was then. */
    answer: id !== undefined && quote.data?.id === id ? quote.data : undefined,
    /** Whether the draft is the stored quote's: not to be edited before. */
    loaded,
    loadFailed: !loaded && quote.isError,
    loadError: quote.error,
    reload: () => void quote.refetch(),
    /** A change that is only the page's, not the record's. */
    setDraft,
    edit,
    store,
    discard,
    autoSave,
  }
}
