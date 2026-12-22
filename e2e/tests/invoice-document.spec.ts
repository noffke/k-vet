import {
  doc,
  seedCustomer,
  seedDrug,
  seedPatient,
  seedService,
  seedTreatment,
} from '../fixtures/seed'
import { expect, test } from '../fixtures/test'
import { pdfText, position, positions, signIn } from './helpers'

/**
 * What the rendered invoice says and in which order (issues.md 12, 16, 17).
 *
 * These are claims about the PDF the customer receives, so they are checked against the real
 * document rather than against the data that went into it.
 */
/** Distinctive enough that finding it in the PDF could only mean the note was printed. */
const INTERNAL_NOTE = 'Interner Vermerk: Halterin telefonisch erinnern'

test.describe('the invoice document', () => {
  test("an animal's chip number is on the invoice, after its date of birth", async ({
    page,
    request,
  }) => {
    const chip = `2760981${Date.now().toString().slice(-8)}`
    const { customerId } = await seedCustomer(request)
    const patientId = await seedPatient(request, customerId, `Chip-${Date.now() % 1e6}`)
    // The chip lives on the animal's master data; the invoice only reads it (issues.md 5).
    const stored = await request.patch(`/api/patients/${patientId}`, {
      data: { chip_number: chip, race: 'Havaneser', date_of_birth: '2021-01-01' },
    })
    expect(stored.status()).toBe(200)

    const { treatmentId } = await seedTreatment(request, patientId)
    const { serviceName } = await seedService(request)

    await signIn(page, `/treatments/${treatmentId}`)
    const picker = page.getByPlaceholder('Medikament, Leistung oder Gruppe suchen …')
    await picker.fill(serviceName)
    await page
      .getByRole('option', { name: new RegExp(serviceName) })
      .first()
      .click()
    // The pick landed as a position of its own; text on the page alone matched the passing toast.
    await expect(position(page, serviceName)).toHaveCount(1)

    await page.getByRole('button', { name: 'Rechnung erstellen' }).last().click()
    await page.getByRole('button', { name: 'Rechnung erstellen', exact: true }).last().click()
    // Back on the appointment, which the treatment is part of.
    await expect(page).toHaveURL(/\/appointments\/\d+$/)

    const pdfUrl = await page.getByRole('link', { name: 'PDF' }).first().getAttribute('href')
    expect(pdfUrl).toBeTruthy()
    const text = await pdfText(Buffer.from(await (await request.get(pdfUrl as string)).body()))

    expect(text).toContain(`Chipnummer: ${chip}`)
    // After the date of birth, which is what keeps it out of the Behandlungsbericht heading.
    expect(text.indexOf('Geburtsdatum')).toBeLessThan(text.indexOf('Chipnummer'))
  })

  // A unit agrees with its number on the invoice too (2026-12-16). As free text it could not:
  // the line read "1 Tabletten" or "3 Tablette", whichever the vet had typed.
  test('says one tablet and many tablets', async ({ request }) => {
    const { customerId } = await seedCustomer(request)
    const patientId = await seedPatient(request, customerId, `Tab-${Date.now() % 1e6}`)
    const { treatmentId } = await seedTreatment(request, patientId)
    const drug = await seedDrug(request, { unit: 'tablet' })
    // A Teilmenge of a single tablet, so that the rest can be one.
    const subset = await request.patch(`/api/packagings/${drug.subsetPackagingId}`, {
      data: { quantity: '1' },
    })
    expect(subset.ok(), await subset.text()).toBe(true)
    const line = await request.post(`/api/treatments/${treatmentId}/items`, {
      data: { kind: 'drug_packaging', drug_packaging_id: drug.packagingId, quantity: '201' },
    })
    expect(line.ok(), await line.text()).toBe(true)
    const invoice = (await (
      await request.post(`/api/treatments/${treatmentId}/invoice`, { data: {} })
    ).json()) as { id: number }

    const pdf = await request.get(`/api/invoices/${invoice.id}/pdf`)
    const text = (await pdfText(Buffer.from(await pdf.body()))).replace(/\s+/g, ' ')
    expect(text).toContain('2 Originalpackungen à 100 Tabletten')
    expect(text).toContain('Teilmenge 1 Tablette,')
  })

  test('prices the unit with the factor, and closes with the payment details', async ({
    page,
    request,
  }) => {
    const { customerId } = await seedCustomer(request)

    // The GiroCode block only renders when the practice has bank details, and this spec asserts
    // where that block sits — so it puts them there itself rather than relying on whichever
    // other spec ran first (a worker's specs share one database). `seedCustomer` has logged in by now.
    const settings = await request.patch('/api/settings', {
      data: { iban: `DE${Date.now().toString().slice(-18)}`, bic: 'BYLADEM1001' },
    })
    expect(settings.status()).toBe(200)

    const patientId = await seedPatient(request, customerId, `Bello-${Date.now() % 1e6}`)
    const { treatmentId } = await seedTreatment(request, patientId)
    // 23.62 net at the 1.5-fold rate: 35.43 net → 42.16 gross per unit at 19 %.
    const { serviceName } = await seedService(request)

    await signIn(page, `/treatments/${treatmentId}`)

    const picker = page.getByPlaceholder('Medikament, Leistung oder Gruppe suchen …')
    await picker.fill(serviceName)
    await page
      .getByRole('option', { name: new RegExp(serviceName) })
      .first()
      .click()

    // The pick has to have landed first, or the id read back here is `undefined`.
    await expect(positions(page)).toHaveCount(1)
    const items = await (await request.get(`/api/treatments/${treatmentId}/items`)).json()
    await request.patch(`/api/treatment-items/${items[0].id}`, { data: { factor: '150.000' } })

    // Record something under both headings, so the report block is printed. `patients[].id` is
    // the Patientenbehandlung, which is what carries the two texts.
    const treatment = await (await request.get(`/api/treatments/${treatmentId}`)).json()
    const recorded = await request.patch(`/api/patient-treatments/${treatment.patients[0].id}`, {
      data: {
        treatment_reason: doc('Routinekontrolle'),
        finding: doc('Kontrolle in vier Wochen'),
      },
    })
    expect(recorded.status()).toBe(200)

    await page.reload()
    await page.getByRole('button', { name: 'Rechnung erstellen' }).click()
    await expect(page).toHaveURL(/\/treatments\/\d+\/invoice$/)
    await expect(page.getByLabel('Therapie und weiteres Vorgehen aufführen')).toBeChecked()
    // Written for the practice, not the customer — it must not reach the document.
    await page.getByRole('button', { name: 'Interne Notiz hinzufügen' }).click()
    await page.getByLabel('Notiz (intern)').fill(INTERNAL_NOTE)
    const openedTab = page.context().waitForEvent('page')
    await page.getByRole('button', { name: 'Rechnung erstellen' }).click()
    await (await openedTab).close()
    await expect(page).toHaveURL(/\/appointments\/\d+$/)

    const created = await (await request.get(`/api/treatments/${treatmentId}`)).json()
    const pdf = await page.request.get(`/api/invoices/${created.invoice.id}/pdf`)
    expect(pdf.status()).toBe(200)
    const text = await pdfText(Buffer.from(await pdf.body()))

    // issues.md 16: the Einzelpreis carries the Steigerungssatz, so it multiplies out to the
    // line total instead of reading 28,11 € against a 42,16 € line.
    expect(text).not.toContain('28,11 €')
    expect(text).toContain('42,16 €')
    // The factor itself is not printed (2026-12-01): § 7 GOT does not ask for it, and the
    // Einzelpreis already carries it.
    expect(text).not.toContain('Faktor')
    expect(text).not.toContain('150 %')

    // The internal note stays internal.
    expect(text).not.toContain(INTERNAL_NOTE)

    // issues.md 12: the two report headings are the vet's words, not the old ones.
    expect(text).toContain('Vorbericht und Untersuchung:')
    expect(text).toContain('Therapie und weiteres Vorgehen:')
    expect(text).not.toContain('Behandlungsgrund:')
    expect(text).not.toContain('Befund:')

    // issues.md 17: the payment details come last — after the report the customer reads first.
    expect(text.indexOf('GiroCode')).toBeGreaterThan(text.indexOf('Vorbericht und Untersuchung:'))
    expect(text).not.toContain('bereits beglichen')
  })

  test('an invoice paid on the spot asks for nothing and says it was settled', async ({
    page,
    request,
  }) => {
    const { customerId } = await seedCustomer(request)
    // Bank details, so that their absence from the body means something.
    const iban = `DE${Date.now().toString().slice(-18)}`
    const settings = await request.patch('/api/settings', { data: { iban, bic: 'BYLADEM1001' } })
    expect(settings.status()).toBe(200)
    const patientId = await seedPatient(request, customerId, `Bar-${Date.now() % 1e6}`)
    const { treatmentId } = await seedTreatment(request, patientId)
    const { serviceId } = await seedService(request)
    const line = await request.post(`/api/treatments/${treatmentId}/items`, {
      data: { kind: 'service', service_id: serviceId, quantity: '1' },
    })
    expect(line.ok(), await line.text()).toBe(true)

    await signIn(page, `/treatments/${treatmentId}/invoice`)
    const paid = page.getByLabel('Bereits bezahlt')
    await expect(paid).not.toBeChecked()
    await paid.check()
    const openedTab = page.context().waitForEvent('page')
    await page.getByRole('button', { name: 'Rechnung erstellen' }).click()
    await (await openedTab).close()
    await expect(page).toHaveURL(/\/appointments\/\d+$/)
    await expect(page.getByText(/· bezahlt/).filter({ visible: true })).toBeVisible()

    const created = await (await request.get(`/api/treatments/${treatmentId}`)).json()
    const pdf = await page.request.get(`/api/invoices/${created.invoice.id}/pdf`)
    const text = (await pdfText(Buffer.from(await pdf.body()))).replace(/\s+/g, ' ')
    expect(text).toContain('Diese Rechnung wurde bereits beglichen.')
    expect(text).not.toContain('Bitte überweisen')
    expect(text).not.toContain('Fälligkeitsdatum')
    expect(text).not.toContain('Bankverbindung')
    expect(text).not.toContain('GiroCode')
    // The footer keeps the bank details, as on every invoice.
    expect(text).toContain('IBAN: DE')
  })

  test('an invoice changed since its PDF is updated before it can be released', async ({
    page,
    request,
  }) => {
    const { customerId } = await seedCustomer(request)
    const patientId = await seedPatient(request, customerId)
    const { treatmentId } = await seedTreatment(request, patientId)
    const { serviceId } = await seedService(request)
    const addLine = () =>
      request.post(`/api/treatments/${treatmentId}/items`, {
        data: { kind: 'service', service_id: serviceId, quantity: '1' },
      })
    await addLine()
    await request.post(`/api/treatments/${treatmentId}/invoice`, { data: {} })
    await addLine()

    await signIn(page, `/treatments/${treatmentId}/invoice/accept`)
    await expect(page.getByText('Bitte zuerst die Rechnung aktualisieren')).toBeVisible()
    await expect(page.getByRole('button', { name: 'Rechnung freigeben' }).last()).toBeDisabled()

    await page.getByRole('button', { name: 'Rechnung aktualisieren' }).click()
    await expect(page).toHaveURL(new RegExp(`/treatments/${treatmentId}/invoice$`))
    await page.getByRole('button', { name: 'Rechnung aktualisieren' }).last().click()
    await expect(page).not.toHaveURL(/invoice$/)

    await page.goto(`/treatments/${treatmentId}/invoice/accept`)
    await expect(page.getByRole('button', { name: 'Rechnung freigeben' }).last()).toBeEnabled()
  })
})
