import { seedCustomer, seedPatient, seedTreatment } from '../fixtures/seed'
import { expect, test } from '../fixtures/test'
import { signIn } from './helpers'

/**
 * A file attached to an animal, or to an animal on a visit, can be deleted (2026-12-20) — after
 * a question that names it, since it cannot be undone.
 */
test.describe('attached files', () => {
  test("can be deleted from the animal's page, after asking", async ({ page, request }) => {
    const { customerId } = await seedCustomer(request)
    const patientId = await seedPatient(request, customerId, `Datei-${Date.now() % 1e6}`)
    const name = `Roentgen-${Date.now()}.pdf`

    await signIn(page, `/patients/${patientId}`)
    const section = page.locator('section').filter({ hasText: 'Dateien' }).last()
    await section.locator('input[type=file]').setInputFiles({
      name,
      mimeType: 'application/pdf',
      buffer: Buffer.from('%PDF-1.7 Roentgen'),
    })
    await expect(page.getByRole('link', { name })).toBeVisible()

    // Asked first; "Abbrechen" keeps it.
    await page.getByRole('button', { name: `„${name}“ löschen` }).click()
    const dialog = page.getByRole('dialog')
    await expect(dialog).toContainText(`„${name}“ löschen? Die Datei wird endgültig entfernt.`)
    await dialog.getByRole('button', { name: 'Abbrechen' }).click()
    await expect(page.getByRole('link', { name })).toBeVisible()

    await page.getByRole('button', { name: `„${name}“ löschen` }).click()
    await page.getByRole('dialog').getByRole('button', { name: 'Löschen' }).click()
    await expect(page.getByRole('link', { name })).toHaveCount(0)
    const files = await (await request.get(`/api/patients/${patientId}/files`)).json()
    expect(files).toEqual([])
  })

  test("can be deleted from the visit's animal tab", async ({ page, request }) => {
    const { customerId } = await seedCustomer(request)
    const patientId = await seedPatient(request, customerId)
    const { treatmentId } = await seedTreatment(request, patientId)
    const name = `Laborbefund-${Date.now()}.pdf`

    await signIn(page, `/treatments/${treatmentId}`)
    await page.locator('input[type=file]').setInputFiles({
      name,
      mimeType: 'application/pdf',
      buffer: Buffer.from('%PDF-1.7 Blutbild'),
    })
    await expect(page.getByRole('link', { name })).toBeVisible()

    await page.getByRole('button', { name: `„${name}“ löschen` }).click()
    await page.getByRole('dialog').getByRole('button', { name: 'Löschen' }).click()
    await expect(page.getByRole('link', { name })).toHaveCount(0)
  })
})
