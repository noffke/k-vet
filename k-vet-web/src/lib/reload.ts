import { writesSettled } from '@/api/fetcher'

/**
 * Reloads the page, once what was typed is stored: the field the vet is in is left, which saves
 * it, and every write has come back.
 */
export async function reloadSaved(): Promise<void> {
  // Safari does not move the focus to a clicked button.
  if (document.activeElement instanceof HTMLElement) document.activeElement.blur()
  await writesSettled()
  window.location.reload()
}
