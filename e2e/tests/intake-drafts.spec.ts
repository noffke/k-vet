import { login, seedDrug } from '../fixtures/seed'
import { type APIRequestContext, expect, test } from '../fixtures/test'
import { signIn } from './helpers'

/**
 * Nothing entered is lost (2026-12-15): a Wareneingang is kept from the first field typed, the
 * drug's page lists it as unbooked until it is booked or deleted, and "Fortsetzen" opens it
 * again as it was left.
 */

async function keptIntakes(request: APIRequestContext, drugId: number) {
  await login(request)
  return (await (await request.get(`/api/drugs/${drugId}/intake-drafts`)).json()) as {
    id: number
    batch_number: string | null
  }[]
}

test.describe('unbooked stock intakes', () => {
  test('an intake left unbooked waits on the drug’s page and is booked from there', async ({
    page,
    request,
  }) => {
    const { drugId } = await seedDrug(request, { packages: 0 })
    await signIn(page, `/pharmacy/${drugId}`)

    await page.getByRole('button', { name: 'Wareneingang' }).click()
    await page.getByLabel('Chargennummer').fill('CH-VERGESSEN')
    await page.getByLabel('Anzahl Packungen').fill('')
    // Kept: the address names it, and the page says it is not booked yet.
    await expect(page).toHaveURL(/\/intake\?draft=\d+$/)
    await expect(page.getByText('Gespeichert, noch nicht gebucht')).toBeVisible()

    // Left without booking — the price confirmed in the vet's head, "hinzufügen" forgotten.
    await page.goBack()
    await expect(page).toHaveURL(new RegExp(`/pharmacy/${drugId}$`))
    const unbooked = page.getByRole('listitem').filter({ hasText: 'Wareneingang unvollständig' })
    await expect(unbooked).toContainText('CH-VERGESSEN')
    await expect(unbooked).toContainText('Zum Einbuchen fehlt noch: Anzahl Packungen')
    // Not stock yet.
    await expect(page.getByRole('heading', { name: /Bestand/ })).toHaveText(/Bestand\s*0\s*ml/)

    await unbooked.getByRole('button', { name: 'Fortsetzen' }).click()
    await expect(page.getByLabel('Chargennummer')).toHaveValue('CH-VERGESSEN')
    await page.getByLabel('Anzahl Packungen').fill('2')
    await page.getByRole('button', { name: 'Preis korrekt – hinzufügen' }).click()

    await expect(page).toHaveURL(new RegExp(`/pharmacy/${drugId}$`))
    await expect(page.getByText('CH-VERGESSEN').filter({ visible: true }).first()).toBeVisible()
    await expect(page.getByText('Wareneingang unvollständig')).toHaveCount(0)
    await expect(page.getByRole('heading', { name: /Bestand/ })).toContainText('200')
    expect(await keptIntakes(request, drugId)).toEqual([])
  })

  test('an unbooked intake is deleted from the drug’s page, after asking', async ({
    page,
    request,
  }) => {
    const { drugId, packagingId } = await seedDrug(request, { packages: 0 })
    await login(request)
    const kept = await request.post(`/api/packagings/${packagingId}/intake-drafts`, {
      data: { batch_number: 'CH-WEG', packages_received: 1 },
    })
    expect(kept.ok()).toBe(true)
    await signIn(page, `/pharmacy/${drugId}`)

    // Nothing missing, only not booked.
    const unbooked = page.getByRole('listitem').filter({ hasText: 'Wareneingang nicht gebucht' })
    await expect(unbooked).toContainText('CH-WEG')
    await unbooked.getByRole('button', { name: 'Löschen' }).click()
    await page.getByRole('dialog').getByRole('button', { name: 'Löschen' }).click()

    await expect(unbooked).toHaveCount(0)
    expect(await keptIntakes(request, drugId)).toEqual([])
  })

  test('"Verwerfen" deletes what was kept, and a page left untouched keeps nothing', async ({
    page,
    request,
  }) => {
    const { drugId } = await seedDrug(request, { packages: 0 })

    // Opened and left without typing: nothing to ask, nothing kept.
    await signIn(page, `/pharmacy/${drugId}/intake`)
    await page.getByRole('button', { name: 'Verwerfen' }).click()
    await expect(page).toHaveURL(new RegExp(`/pharmacy/${drugId}$`))
    expect(await keptIntakes(request, drugId)).toEqual([])

    await page.getByRole('button', { name: 'Wareneingang' }).click()
    await page.getByLabel('Chargennummer').fill('CH-VERWORFEN')
    await expect(page).toHaveURL(/\/intake\?draft=\d+$/)
    await page.getByRole('button', { name: 'Verwerfen' }).click()
    const dialog = page.getByRole('dialog')
    await expect(dialog).toContainText('Wareneingang verwerfen?')
    await dialog.getByRole('button', { name: 'Verwerfen' }).click()

    await expect(page).toHaveURL(new RegExp(`/pharmacy/${drugId}$`))
    await expect(page.getByText('CH-VERWORFEN')).toHaveCount(0)
    expect(await keptIntakes(request, drugId)).toEqual([])
  })
})
