import { seedCustomer, seedPatient, seedTreatment } from '../fixtures/seed'
import { expect, test } from '../fixtures/test'
import { signIn } from './helpers'

/**
 * "Zurück" goes back to where the vet came from (issues.md): customer → animal → appointment
 * used to lead back to all appointments. It now retraces the way, naming each page — and a
 * page opened from nowhere in this tab still offers its own parent.
 */
test.describe('navigation', () => {
  test('"Zurück" retraces customer → animal → appointment', async ({ page, request }) => {
    const { customerId, lastName } = await seedCustomer(request)
    const name = `Lotta-${Date.now() % 1e6}`
    const patientId = await seedPatient(request, customerId, name)
    const { appointmentId } = await seedTreatment(request, patientId)

    await signIn(page, `/customers/${customerId}`)
    await page.getByRole('button', { name: new RegExp(`^${name}`) }).click()
    await expect(page).toHaveURL(new RegExp(`/patients/${patientId}$`))

    // The visit history opens the appointment on this animal's tab.
    await page
      .getByRole('link', { name: /\d{2}\.\d{2}\.\d{4}/ })
      .first()
      .click()
    await expect(page).toHaveURL(new RegExp(`/appointments/${appointmentId}\\?tier=`))

    await page.getByRole('link', { name: `Zurück: ${name}` }).click()
    await expect(page).toHaveURL(new RegExp(`/patients/${patientId}$`))

    await page.getByRole('link', { name: new RegExp(`^Zurück: .*${lastName}`) }).click()
    await expect(page).toHaveURL(new RegExp(`/customers/${customerId}$`))
  })

  test('an appointment leads to its customer and its animal', async ({ page, request }) => {
    const { customerId, lastName } = await seedCustomer(request)
    const name = `Pepper-${Date.now() % 1e6}`
    const patientId = await seedPatient(request, customerId, name)
    const { appointmentId } = await seedTreatment(request, patientId)

    await signIn(page, `/appointments/${appointmentId}`)
    // One customer, one block: the name leads there, the address — the drive there — under it.
    const customer = page.getByRole('link', { name: new RegExp(`${lastName}$`) })
    await expect(page.getByRole('link', { name: 'Musterweg 5, 12345 Musterstadt' })).toBeVisible()
    await customer.click()
    await expect(page).toHaveURL(new RegExp(`/customers/${customerId}$`))
    await page.getByRole('link', { name: /^Zurück: / }).click()
    await expect(page).toHaveURL(new RegExp(`/appointments/${appointmentId}`))

    // The open animal's tab is the way to its record (2026-12-14) — its name is not repeated.
    const tab = page.getByRole('tab', { name, exact: true })
    await expect(tab).toHaveAttribute('aria-selected', 'true')
    await expect(page.getByRole('tabpanel').getByText(name, { exact: true })).toHaveCount(0)
    await tab.click()
    await expect(page).toHaveURL(new RegExp(`/patients/${patientId}$`))
  })

  test('a page opened directly offers its own parent', async ({ page, request }) => {
    const { customerId } = await seedCustomer(request)
    const patientId = await seedPatient(request, customerId)
    const { appointmentId } = await seedTreatment(request, patientId)

    await signIn(page, `/appointments/${appointmentId}`)
    await page.getByRole('link', { name: 'Zurück: Termine' }).click()
    await expect(page).toHaveURL(/\/appointments$/)
  })
})
