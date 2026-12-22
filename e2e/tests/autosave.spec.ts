import { login, seedCustomer, seedPatient, seedTreatment } from '../fixtures/seed'
import { expect, test } from '../fixtures/test'
import { navigate, signIn } from './helpers'

/**
 * Auto-save is the top UX requirement (Constitution III, SC-002): anything typed and
 * visible must survive navigation and reload without a save action. Quickstart #2.
 */
test.describe('auto-save', () => {
  test('a customer field survives a reload without any save action', async ({ page, request }) => {
    const { customerId } = await seedCustomer(request)
    await signIn(page, `/customers/${customerId}`)
    // No box until it is asked for (2026-12-01).
    await page.getByRole('button', { name: 'Warnhinweis hinzufügen' }).click()
    const warning = page.getByLabel('Warnhinweis', { exact: true })
    await warning.fill('Hund beißt bei der Blutabnahme')

    // Wait for the indicator rather than a fixed delay: it is the app's own promise.
    await expect(page.getByRole('status')).toHaveText('Gespeichert')

    await page.reload()
    // Kept — and read as text, a click away from typing again.
    const written = page.getByRole('button', { name: /^Warnhinweis bearbeiten/ })
    await expect(written).toContainText('Hund beißt bei der Blutabnahme')
    await written.click()
    await expect(page.getByLabel('Warnhinweis', { exact: true })).toHaveValue(
      'Hund beißt bei der Blutabnahme',
    )
  })

  test('leaving the page mid-typing keeps the last state', async ({ page, request }) => {
    const { customerId } = await seedCustomer(request)
    const patientId = await seedPatient(request, customerId)
    const { treatmentId } = await seedTreatment(request, patientId)
    await signIn(page)

    // The reason is the animal's, in its tab on the visit's page.
    const treatment = await (await request.get(`/api/treatments/${treatmentId}`)).json()
    const visit = `/appointments/${treatment.appointment_id}?tier=${treatment.patients[0].id}`
    await page.goto(visit)
    await page.getByLabel('Vorbericht und Untersuchung').fill('Impfung und Kontrolle')

    // Navigate away immediately: the pending change is flushed, not dropped.
    await navigate(page, 'Kunden')
    await expect(page).toHaveURL(/\/customers$/)
    // The flush is a request on its way; a reload this instant would abort it, which no vet's
    // next click does. Let it land, then look.
    await page.waitForLoadState('networkidle')

    await page.goto(visit)
    await expect(page.getByLabel('Vorbericht und Untersuchung')).toHaveText('Impfung und Kontrolle')
  })

  test('a save that did not get through is tried again, with what was typed since', async ({
    page,
    request,
  }) => {
    const { customerId } = await seedCustomer(request)
    await signIn(page, `/customers/${customerId}`)
    const stored = async () => await (await request.get(`/api/customers/${customerId}`)).json()

    // The practice's Wi-Fi drops out while the vet types.
    const customer = `**/api/customers/${customerId}`
    await page.route(customer, (route) =>
      route.request().method() === 'PATCH' ? route.abort() : route.continue(),
    )
    await page.getByLabel('Vorname').first().fill('Annegret')
    await page.getByLabel('Vorname').first().blur()
    await expect(page.getByText('Nicht gespeichert')).toBeVisible()
    await page.getByLabel('Ort').first().fill('Potsdam')
    expect((await stored()).first_name).not.toBe('Annegret')

    await page.unroute(customer)
    await page.getByRole('button', { name: 'Erneut versuchen' }).click()
    await expect(page.getByRole('status')).toHaveText('Gespeichert')
    expect(await stored()).toMatchObject({ first_name: 'Annegret', home_city: 'Potsdam' })
  })

  test('a date typed key by key is saved as typed, never a day in 2020', async ({
    page,
    request,
  }) => {
    const { customerId } = await seedCustomer(request)
    const patientId = await seedPatient(request, customerId)
    await signIn(page, `/patients/${patientId}`)
    const sent: unknown[] = []
    page.on('request', (sending) => {
      if (sending.method() === 'PATCH') sent.push(sending.postDataJSON())
    })
    const born = page.getByRole('textbox', { name: 'Geburtsdatum' })
    await born.fill('')
    await born.pressSequentially('04.05.2024', { delay: 40 })
    await born.blur()
    await expect(page.getByRole('status')).toHaveText('Gespeichert')
    expect(sent).toEqual([{ date_of_birth: '2024-05-04' }])
  })

  test('an invalid value is not stored and the last valid one stays', async ({ page, request }) => {
    const { customerId } = await seedCustomer(request)
    await login(request)
    await signIn(page, `/customers/${customerId}`)
    const phone = page.getByLabel('Telefon')
    await phone.fill('keine Nummer')
    await phone.blur()

    // The field itself explains the problem ...
    await expect(page.getByText('Keine gültige Telefonnummer')).toBeVisible()
    await expect(page.getByLabel('Telefon')).toHaveValue('keine Nummer')

    // ... while the stored record still has the last valid number.
    const stored = await request.get(`/api/customers/${customerId}`)
    expect((await stored.json()).phone).toBe('+493012345678')
  })
})
