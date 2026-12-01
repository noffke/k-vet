import { DOUBTFUL_ZIP, MISSPELLED_STREET, UNKNOWN_HOUSE, WRONG_ZIP } from '../fixtures/fakeGoogle'
import { seedCustomer, seedPatient, seedTreatment } from '../fixtures/seed'
import { expect, test } from '../fixtures/test'
import { signIn } from './helpers'

/**
 * A customer's address: checked against Google once typed — a hint, never a block — and a
 * link that opens the drive there in Google Maps, from the customer and from the appointment.
 */
test.describe('customer addresses', () => {
  const drive = 'destination=Musterweg%205%2C%2012345%20Musterstadt'

  test('are checked once typed, and a correction can be taken over', async ({ page, request }) => {
    const { customerId } = await seedCustomer(request)
    await signIn(page, `/customers/${customerId}`)
    const street = page.getByLabel('Straße und Hausnummer')

    // Opening a customer asks nothing.
    await expect(page.getByText('Adresse gefunden')).toHaveCount(0)

    await street.fill(`${MISSPELLED_STREET} 5`)
    // Still typing in the address: not yet.
    await page.getByLabel('PLZ').click()
    await expect(page.getByText(/Meinten Sie/)).toHaveCount(0)
    await page.getByLabel('Telefon').click()
    await expect(page.getByText('Meinten Sie: Musterweg 5, 12345 Musterstadt?')).toBeVisible()
    // What Google writes otherwise is in bold.
    await expect(page.locator('strong').filter({ hasText: 'Musterweg 5' })).toBeVisible()
    await page.getByRole('button', { name: 'Übernehmen' }).click()
    await expect(street).toHaveValue('Musterweg 5')
    await expect(page.getByText('Adresse gefunden')).toBeVisible()

    // A wrong postcode is not passed: Google's is offered.
    const zip = page.getByLabel('PLZ')
    await zip.fill(WRONG_ZIP)
    await page.getByLabel('Telefon').click()
    await expect(page.getByText('Meinten Sie: Musterweg 5, 12345 Musterstadt?')).toBeVisible()
    await expect(page.locator('strong').filter({ hasText: '12345' })).toBeVisible()
    await page.getByRole('button', { name: 'Übernehmen' }).click()
    await expect(zip).toHaveValue('12345')
    await expect(page.getByText('Adresse gefunden')).toBeVisible()

    // One Google finds only plausible is named.
    await zip.fill(DOUBTFUL_ZIP)
    await page.getByLabel('Telefon').click()
    await expect(page.getByText('Nicht sicher bestätigt: PLZ — bitte prüfen.')).toBeVisible()
    await expect(page.getByText('Adresse gefunden')).toHaveCount(0)

    // A house Google does not know is said, and saved all the same.
    await street.fill(`Musterweg ${UNKNOWN_HOUSE}`)
    await page.getByLabel('Telefon').click()
    await expect(page.getByText('Adresse nicht gefunden — bitte prüfen.')).toBeVisible()
    await expect(page.getByRole('status')).toHaveText('Gespeichert')
    await page.reload()
    await expect(street).toHaveValue(`Musterweg ${UNKNOWN_HOUSE}`)
  })

  test('open the drive there in Google Maps', async ({ page, request }) => {
    const { customerId } = await seedCustomer(request)
    const { treatmentId } = await seedTreatment(request, await seedPatient(request, customerId))
    await signIn(page, `/customers/${customerId}`)
    const fromCustomer = page.getByRole('link', { name: 'In Google Maps öffnen' })
    await expect(fromCustomer).toHaveAttribute('href', new RegExp(drive))
    await expect(fromCustomer).toHaveAttribute('target', '_blank')

    // The appointment shows where the house call goes.
    await page.goto(`/treatments/${treatmentId}`)
    const fromVisit = page.getByRole('link', { name: 'Musterweg 5, 12345 Musterstadt' })
    await expect(fromVisit).toHaveAttribute('href', new RegExp(drive))
    await expect(fromVisit).toHaveAttribute('target', '_blank')
  })

  // "Anmerkung Adresse" (2026-12-01): how to get there, written on the customer, shown where the
  // vet drives from.
  test('an address note goes with the address to the appointment and the Termine list', async ({
    page,
    request,
  }) => {
    const { customerId, lastName } = await seedCustomer(request)
    const { appointmentId } = await seedTreatment(request, await seedPatient(request, customerId))
    const way = 'Hofeinfahrt links, Wohnung hinten im Hof'

    await signIn(page, `/customers/${customerId}`)
    await page.getByRole('button', { name: 'Anmerkung Adresse hinzufügen' }).click()
    await page.getByLabel('Anmerkung Adresse', { exact: true }).fill(way)
    await page.getByLabel('Telefon').click()
    await expect(page.getByRole('status')).toHaveText('Gespeichert')
    await expect(page.getByRole('button', { name: /^Anmerkung Adresse bearbeiten/ })).toContainText(
      way,
    )

    // On the appointment: a signpost beside the address, the note its tooltip — and on a tap,
    // for the phone that has no hover, the note itself.
    await page.goto(`/appointments/${appointmentId}`)
    const signpost = page.getByRole('button', { name: 'Anmerkung Adresse', exact: true })
    await expect(signpost).toHaveAttribute('title', way)
    await expect(page.getByText(way)).toHaveCount(0)
    await signpost.click()
    await expect(page.getByText(way)).toBeVisible()

    // In the Termine list, the mark beside the address.
    await page.goto('/appointments')
    await page.getByPlaceholder('Suchen …').fill(lastName)
    await expect(
      page.getByLabel(`Anmerkung Adresse: ${way}`).filter({ visible: true }).first(),
    ).toBeVisible()
  })
})
