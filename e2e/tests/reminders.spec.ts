import { germanDate } from '../fixtures/clock'
import { seedCustomer, seedDrug, seedPatient, seedTreatment } from '../fixtures/seed'
import { expect, test } from '../fixtures/test'
import { allPositions, expectInside, navigate, signIn } from './helpers'

/**
 * "Mitbringen" (migration 0035): a customer phones for more of a regular medication; it goes on
 * the appointment instead of a slip of paper, shows on the day's Packliste, is ticked off while
 * packing, and becomes a position at the visit.
 */
test.describe('Mitbringen', () => {
  test('a drug to bring is on the Packliste, packed, and taken into a position', async ({
    page,
    request,
  }) => {
    const { customerId, lastName } = await seedCustomer(request)
    const animal = `Rex-${Date.now() % 1e6}`
    const patientId = await seedPatient(request, customerId, animal)
    const { appointmentId } = await seedTreatment(request, patientId)
    const { drugName } = await seedDrug(request)

    await signIn(page, `/appointments/${appointmentId}`)
    // The search is folded away until it is asked for.
    await expect(page.getByPlaceholder('Medikament suchen …')).toHaveCount(0)
    await page.getByRole('button', { name: 'Medikament hinzufügen' }).click()
    await expect(page.getByPlaceholder('Medikament suchen …')).toBeFocused()
    await page.getByPlaceholder('Medikament suchen …').fill(drugName)
    await page
      .getByRole('option', { name: /· 100 ml/ })
      .first()
      .click()
    const card = page.locator('section').filter({ hasText: 'Mitbringen' }).first()
    const row = card.getByRole('listitem').filter({ has: page.getByLabel('Notiz') })
    await expect(row).toContainText(`${drugName} · 100 ml`)
    // In ml, starting at the drug's 10 ml Teilmenge.
    await expect(row.getByLabel('Menge')).toHaveValue('10')
    await row.getByLabel('Notiz').fill('für den Rücken')
    await row.getByLabel('Notiz').blur()
    // Written down, not dispensed: no position yet.
    await expect(allPositions(page.getByRole('tabpanel'))).toHaveCount(0)

    // The day's Packliste has it, added up and visit by visit; a tick survives a reload.
    await card.getByRole('link', { name: 'Packliste' }).click()
    await expect(page.getByText(`Was für ${germanDate()} mitzunehmen ist`)).toBeVisible()
    await expect(page.getByText(new RegExp(`10 ml ${drugName}`)).first()).toBeVisible()
    await expect(page.getByText(lastName).filter({ visible: true }).first()).toBeVisible()
    const packed = page.getByRole('checkbox', { name: new RegExp(drugName) })
    await packed.check()
    await expect(packed).toBeChecked()
    await page.reload()
    await expect(packed).toBeChecked()
    await expect(page.getByText('für den Rücken').first()).toBeVisible()

    // The overview's own entry leads there too.
    await navigate(page, 'Packliste')
    await expect(page.getByRole('heading', { name: 'Packliste' })).toBeVisible()

    // At the visit: one click, and it is the animal's position, dispensed like a picked drug.
    await page.goto(`/appointments/${appointmentId}`)
    await row.getByRole('button', { name: 'Als Position übernehmen' }).click()
    await expect(page.getByText(`„${drugName}“ als Position übernommen`)).toBeVisible()
    await expect(card.getByText('Übernommen', { exact: true })).toBeVisible()
    await expect(allPositions(page.getByRole('tabpanel'))).toContainText([new RegExp(drugName)])
  })

  // The Mitbringen row once gave its quantity a narrow column: the −/+ buttons it had then took
  // the room, the value vanished and a long unit ran out of the field (the vet's screenshot).
  test('the quantity shows its value with the unit inside the field, however long the unit', async ({
    page,
    request,
  }) => {
    const { customerId } = await seedCustomer(request)
    const patientId = await seedPatient(request, customerId, `Tab-${Date.now() % 1e6}`)
    const { appointmentId } = await seedTreatment(request, patientId)
    const { drugName } = await seedDrug(request, { unit: 'tablet' })

    await signIn(page, `/appointments/${appointmentId}`)
    await page.getByRole('button', { name: 'Medikament hinzufügen' }).click()
    await page.getByPlaceholder('Medikament suchen …').fill(drugName)
    await page
      .getByRole('option', { name: new RegExp(drugName) })
      .first()
      .click()
    const card = page.locator('section').filter({ hasText: 'Mitbringen' }).first()
    const row = card.getByRole('listitem').filter({ has: page.getByLabel('Notiz') })
    const quantity = row.getByLabel('Menge')
    await expect(quantity).toHaveValue('10')
    // Ten of them: the plural, which is the longer word.
    await expectInside(row.getByText('Tabletten', { exact: true }), quantity)
  })

  // Only where it can still matter (2026-11-30): ahead or undated, or already holding something.
  test('shows on an appointment still ahead, not on one that is over with nothing to bring', async ({
    page,
    request,
  }) => {
    const { customerId } = await seedCustomer(request)
    const { packagingId } = await seedDrug(request)
    const appointment = async (startsAt: string | null) =>
      (
        await (
          await request.post('/api/appointments', {
            data: { starts_at: startsAt, customer_id: customerId },
          })
        ).json()
      ).id as number
    const lastWeek = new Date(Date.now() - 7 * 24 * 3600 * 1000).toISOString()
    const card = page.getByRole('heading', { name: 'Mitbringen' })

    // Over, and nothing was asked for: no card.
    const past = await appointment(lastWeek)
    await signIn(page, `/appointments/${past}`)
    await expect(page.getByLabel('Uhrzeit')).toBeVisible()
    await expect(page.getByRole('link', { name: /^Zurück: / })).toBeVisible()
    await expect(card).toHaveCount(0)

    // Over, but something was put on it: it stays, to be taken into a position.
    const asked = await request.post(`/api/appointments/${past}/reminders`, {
      data: { drug_packaging_id: packagingId },
    })
    expect(asked.ok()).toBe(true)
    await page.reload()
    await expect(card).toBeVisible()

    // A stub without a date is still ahead: the card, its search folded away.
    await page.goto(`/appointments/${await appointment(null)}`)
    await expect(card).toBeVisible()
    await expect(page.getByPlaceholder('Medikament suchen …')).toHaveCount(0)
    await expect(page.getByRole('button', { name: 'Medikament hinzufügen' })).toBeVisible()
  })

  // Counted across the coming visits (2026-12-14): the earlier one is served first.
  test('two coming visits wanting the stock between them: the later one is short', async ({
    page,
    request,
  }) => {
    const { customerId } = await seedCustomer(request)
    const { packagingId } = await seedDrug(request, { packages: 1 })
    const visitIn = async (days: number) =>
      (
        await (
          await request.post('/api/appointments', {
            data: {
              starts_at: new Date(Date.now() + days * 24 * 3600 * 1000).toISOString(),
              customer_id: customerId,
            },
          })
        ).json()
      ).id as number
    const first = await visitIn(1)
    const second = await visitIn(2)
    for (const appointment of [first, second]) {
      const asked = await request.post(`/api/appointments/${appointment}/reminders`, {
        data: { drug_packaging_id: packagingId, quantity: '60' },
      })
      expect(asked.ok()).toBe(true)
    }

    await signIn(page, `/appointments/${first}`)
    await expect(page.getByRole('heading', { name: 'Mitbringen' })).toBeVisible()
    await expect(page.getByText(/Bestand reicht nicht/)).toHaveCount(0)

    await page.goto(`/appointments/${second}`)
    await expect(
      page.getByText(
        'Bestand reicht nicht: 100 ml auf Lager, bis zu diesem Termin 120 ml gebraucht',
      ),
    ).toBeVisible()
  })

  // The Termine list's chip says what is not in stock yet (2026-12-14) — fine to plan, to be
  // ordered — and names it in its tooltip.
  test('a coming visit with a drug not in stock is marked in the Termine list', async ({
    page,
    request,
  }) => {
    const { customerId, lastName } = await seedCustomer(request)
    const { packagingId, drugName } = await seedDrug(request, { packages: 0 })
    const visit = (
      await (
        await request.post('/api/appointments', {
          data: {
            starts_at: new Date(Date.now() + 24 * 3600 * 1000).toISOString(),
            customer_id: customerId,
          },
        })
      ).json()
    ).id as number
    const asked = await request.post(`/api/appointments/${visit}/reminders`, {
      data: { drug_packaging_id: packagingId, quantity: '10' },
    })
    expect(asked.ok()).toBe(true)

    await signIn(page, '/appointments')
    await page.getByPlaceholder('Suchen …').fill(lastName)
    const chip = page
      .getByRole('img', { name: new RegExp(`Nicht vorrätig: ${drugName} 10 ml`) })
      .filter({ visible: true })
    await expect(chip).toBeVisible()
    await expect(chip).toHaveAttribute('title', `Nicht vorrätig: ${drugName} 10 ml`)
  })

  // "Für Mitbringen bestellen" on the Übersicht (2026-12-14): what a coming visit wants that is
  // not on the shelf — until a Wareneingang covers it, which takes the chip's warning along.
  test('what to order for Mitbringen is on the dashboard until a Wareneingang covers it', async ({
    page,
    request,
  }) => {
    const { customerId, lastName } = await seedCustomer(request)
    const { packagingId, drugName } = await seedDrug(request, { packages: 0 })
    const visit = (
      await (
        await request.post('/api/appointments', {
          data: {
            starts_at: new Date(Date.now() + 24 * 3600 * 1000).toISOString(),
            customer_id: customerId,
          },
        })
      ).json()
    ).id as number
    const asked = await request.post(`/api/appointments/${visit}/reminders`, {
      data: { drug_packaging_id: packagingId, quantity: '10' },
    })
    expect(asked.ok()).toBe(true)

    await signIn(page)
    // The tile, not the rest of the page: the lot booked below shows among the expiring lots.
    const tile = page
      .getByRole('heading', { name: /Für Mitbringen bestellen/ })
      .locator('xpath=ancestor::section[1]')
    const row = tile.getByRole('link', { name: new RegExp(drugName) })
    await expect(row).toBeVisible()
    // What to order and by when first; then the stock, and whom it is for (2026-12-15).
    await expect(row).toContainText('10 ml fehlen')
    await expect(row).toContainText(/zum \d{2}\.\d{2}\.\d{4}/)
    await expect(row).toContainText('0 ml auf Lager, 10 ml gebraucht')
    const forVisit = tile.getByRole('link', { name: new RegExp(lastName) })
    await expect(forVisit).toContainText('10 ml')
    await expect(forVisit).toHaveAttribute('href', `/appointments/${visit}`)

    // Ordered and delivered: booked in from the drug's page, reached from the tile.
    await row.click()
    await page.getByRole('button', { name: 'Wareneingang' }).click()
    await page.getByLabel('Anzahl Packungen').fill('1')
    await page.getByLabel('Chargennummer').fill('CH-NACHSCHUB')
    await page.getByLabel('Verfallsdatum').fill('31.12.2030')
    await page.getByRole('button', { name: 'Preis korrekt – hinzufügen' }).click()
    await expect(page.getByText('CH-NACHSCHUB').filter({ visible: true }).first()).toBeVisible()

    // Without a reload: the dashboard no longer lists it, the chip no longer warns.
    await navigate(page, 'Übersicht')
    await expect(page.getByRole('heading', { name: 'Übersicht' })).toBeVisible()
    await expect(row).toHaveCount(0)
    await navigate(page, 'Termine')
    await page.getByPlaceholder('Suchen …').fill(lastName)
    await expect(page.getByText('1 Mitbr.').filter({ visible: true }).first()).toBeVisible()
    await expect(
      page.getByRole('img', { name: /Nicht vorrätig/ }).filter({ visible: true }),
    ).toHaveCount(0)
  })
})
