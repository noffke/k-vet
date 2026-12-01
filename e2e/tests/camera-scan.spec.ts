import { writeFile } from 'node:fs/promises'
import { invertedMatrixSvg } from '../fixtures/codeImage'
import { ifaMatrix, uniquePzn } from '../fixtures/codes'
import { seedDrug } from '../fixtures/seed'
import { expect, test } from '../fixtures/test'
import { signIn } from './helpers'

/**
 * Codes the scanner cannot read — printed white on black — are read with the camera
 * (2026-12-01). The sandbox has no camera, so the live picture is refused here and the photo
 * route takes over; both hand the code to the same decoder, in the browser, and on to the scan
 * field as if the scanner had typed it.
 */
test.describe('reading a code with the camera', () => {
  test.beforeEach(async ({ page }) => {
    // No camera: what a laptop without one, or a refused permission, looks like.
    await page.addInitScript(() => {
      Object.defineProperty(navigator, 'mediaDevices', {
        value: {
          getUserMedia: () => Promise.reject(new DOMException('no camera', 'NotFoundError')),
        },
      })
    })
  })

  test('an inverted Data Matrix photographed fills batch and expiry like a scan', async ({
    page,
    request,
  }, testInfo) => {
    const { drugId } = await seedDrug(request, { packages: 0 })
    const pzn = uniquePzn()
    const picture = testInfo.outputPath('inverted-matrix.svg')
    await writeFile(picture, await invertedMatrixSvg(ifaMatrix(pzn, 'CH-CAM-1', '290800')))

    await signIn(page, `/pharmacy/${drugId}/intake`)
    await page.getByRole('button', { name: 'Mit der Kamera lesen' }).click()
    const dialog = page.getByRole('dialog', { name: 'Code mit der Kamera lesen' })
    await expect(dialog.getByText('Die Kamera lässt sich nicht öffnen.')).toBeVisible()

    await dialog.getByLabel('Foto aufnehmen').setInputFiles(picture)
    await expect(dialog).toHaveCount(0)
    await expect(page.getByLabel('Chargennummer')).toHaveValue('CH-CAM-1')
    await expect(page.getByLabel('Verfallsdatum')).toHaveValue('31.08.2029')
    // As a scanner's: what arrived is shown, and the field is ready for the next pack.
    await expect(page.getByText(/Zuletzt gelesen: \[\)>/)).toBeVisible()
    await expect(page.getByLabel('Packung scannen')).toBeFocused()
  })

  test('a photo without a code says so', async ({ page, request }, testInfo) => {
    const { drugId } = await seedDrug(request, { packages: 0 })
    const picture = testInfo.outputPath('no-code.svg')
    await writeFile(
      picture,
      '<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200"><rect width="200" height="200" fill="#000"/></svg>',
    )

    await signIn(page, `/pharmacy/${drugId}/intake`)
    await page.getByRole('button', { name: 'Mit der Kamera lesen' }).click()
    const dialog = page.getByRole('dialog', { name: 'Code mit der Kamera lesen' })
    await dialog.getByLabel('Foto aufnehmen').setInputFiles(picture)
    await expect(dialog.getByText('Im Foto wurde kein Code gefunden')).toBeVisible()
  })
})
