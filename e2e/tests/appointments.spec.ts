import { practiceMidday } from '../fixtures/clock'
import {
  seedAcceptedInvoice,
  seedCustomer,
  seedPatient,
  seedService,
  seedTreatment,
} from '../fixtures/seed'
import { type APIRequestContext, expect, test } from '../fixtures/test'
import { expectNoSidewaysScroll, navigate, signIn } from './helpers'

/**
 * Entering a Termin (issues.md): the date is offered, typed short, and — the part that used
 * to be lost — kept while the appointment is still waiting for its time.
 */
test.describe('appointments', () => {
  // The note is rarely written (2026-12-01): no box until it is asked for, then text.
  test('a note is a button until written, then text a click away from editing', async ({
    page,
    request,
  }) => {
    const { customerId } = await seedCustomer(request)
    const { appointmentId } = await seedTreatment(request, await seedPatient(request, customerId))
    await signIn(page, `/appointments/${appointmentId}`)

    const note = page.getByLabel('Notiz', { exact: true })
    await expect(note).toHaveCount(0)
    await page.getByRole('button', { name: 'Notiz hinzufügen' }).click()
    await expect(note).toBeFocused()
    await note.fill('Klingel defekt — bitte anrufen')
    await page.getByLabel('Uhrzeit').click()
    await expect(page.getByRole('status')).toHaveText('Gespeichert')
    await expect(note).toHaveCount(0)

    await page.reload()
    const written = page.getByRole('button', { name: /^Notiz bearbeiten/ })
    await expect(written).toContainText('Klingel defekt — bitte anrufen')
    await written.click()
    await expect(note).toHaveValue('Klingel defekt — bitte anrufen')
  })

  test('the customer is chosen first, and then only its animals are offered', async ({
    page,
    request,
  }) => {
    const mine = await seedCustomer(request)
    const theirs = await seedCustomer(request)
    const myAnimal = `Meins-${Date.now() % 1e6}`
    const theirAnimal = `Fremd-${Date.now() % 1e6}`
    // Two animals, so there is something to choose — with one, it is attached by itself.
    await seedPatient(request, mine.customerId, myAnimal)
    await seedPatient(request, mine.customerId, `Auch-${Date.now() % 1e6}`)
    await seedPatient(request, theirs.customerId, theirAnimal)

    await signIn(page)
    await navigate(page, 'Termine')
    await page.getByRole('button', { name: 'Neuer Termin' }).click()
    await expect(page).toHaveURL(/\/appointments\/\d+$/)

    // A time first, or the appointment is still an incomplete draft and the button below is
    // disabled for that reason rather than the one under test.
    await page.getByLabel('Uhrzeit').fill('09:30')
    await page.getByLabel('Uhrzeit').blur()
    await expect(page.getByRole('status')).toHaveText('Gespeichert')

    // Nothing goes onto a visit that does not say whose it is (issues.md 7): the treatment,
    // which is part of this page, waits for the customer.
    const picker = page.getByPlaceholder('Patienten')
    await expect(page.getByText('Bitte zuerst den Kunden des Termins wählen.')).toBeVisible()
    await expect(picker).toHaveCount(0)

    await page.getByPlaceholder('Kunde suchen …').fill(mine.lastName)
    await page
      .getByRole('option', { name: new RegExp(mine.lastName) })
      .first()
      .click()

    // Same page — the treatment is the appointment's other half. The picker is filtered from
    // the first animal on, not from the second — which is what it used to be, leaving the
    // whole practice on offer until one had been attached.
    await expect(page).toHaveURL(/\/appointments\/\d+$/)
    await picker.fill('')
    await expect(page.getByRole('option', { name: new RegExp(myAnimal) })).toBeVisible()
    await expect(page.getByRole('option', { name: new RegExp(theirAnimal) })).toHaveCount(0)
  })

  test("a customer's only animal is attached by itself and cannot be removed", async ({
    page,
    request,
  }) => {
    const { customerId, lastName } = await seedCustomer(request)
    const animal = `Einzig-${Date.now() % 1e6}`
    await seedPatient(request, customerId, animal)

    await signIn(page)
    await navigate(page, 'Termine')
    await page.getByRole('button', { name: 'Neuer Termin' }).click()
    await page.getByLabel('Uhrzeit').fill('10:15')
    await page.getByLabel('Uhrzeit').blur()
    await expect(page.getByRole('status')).toHaveText('Gespeichert')
    await page.getByPlaceholder('Kunde suchen …').fill(lastName)
    await page
      .getByRole('option', { name: new RegExp(lastName) })
      .first()
      .click()

    // Nothing to choose: the animal is there as the one tab, with no way to take it off.
    await expect(page.getByRole('tab', { name: new RegExp(animal) })).toBeVisible()
    await expect(page.getByRole('tab')).toHaveCount(1)
    await expect(page.getByPlaceholder('Patienten')).toHaveCount(0)
    await expect(page.getByRole('tabpanel').getByRole('button', { name: 'Entfernen' })).toHaveCount(
      0,
    )
    // "+ Tier" is only for one the practice has not seen yet: no known animal is offered.
    await page.getByRole('button', { name: 'Tier', exact: true }).click()
    await expect(page.getByRole('option', { name: 'Neues Tier …' })).toBeVisible()
    await expect(page.getByRole('option', { name: new RegExp(animal) })).toHaveCount(0)
  })

  test('the list goes on past its first page with "Mehr laden"', async ({ page, request }) => {
    // It used to stop at the server's default of 100 without a word, which looked complete.
    const { customerId, lastName } = await seedCustomer(request)
    for (let day = 0; day < 55; day += 1) {
      await request.post('/api/appointments', {
        data: {
          starts_at: new Date(Date.UTC(2025, 0, 1 + day, 10)).toISOString(),
          customer_id: customerId,
        },
      })
    }

    await signIn(page)
    await navigate(page, 'Termine')
    // January 2025 is history: the "Vergangen" tab.
    await page.getByRole('tab', { name: 'Vergangen' }).click()
    await page.getByPlaceholder('Suchen …').fill(lastName)
    const rows = page.getByText(lastName).filter({ visible: true })
    await expect(rows).toHaveCount(50)

    const loadMore = page.getByRole('button', { name: 'Mehr laden' })
    await loadMore.click()
    await expect(rows).toHaveCount(55)
    await expect(loadMore).toHaveCount(0)
  })

  test('what is coming and what was are two tabs, the coming days under headings', async ({
    page,
    request,
  }) => {
    const { customerId, lastName } = await seedCustomer(request)
    for (const offset of [-1, 0, 1, 3]) {
      await request.post('/api/appointments', {
        data: { starts_at: practiceMidday(offset), customer_id: customerId },
      })
    }

    await signIn(page)
    await navigate(page, 'Termine')
    await expect(page.getByRole('tab', { name: 'Anstehend' })).toHaveAttribute(
      'aria-selected',
      'true',
    )
    await page.getByPlaceholder('Suchen …').fill(lastName)
    const rows = page.getByText(lastName).filter({ visible: true })
    await expect(rows).toHaveCount(3)
    // Each coming day under its heading, today and tomorrow by name.
    await expect(page.getByText(/^Heute · /).filter({ visible: true })).toHaveCount(1)
    await expect(page.getByText(/^Morgen · /).filter({ visible: true })).toHaveCount(1)

    // Yesterday is history, and the tab is part of the address.
    await page.getByRole('tab', { name: 'Vergangen' }).click()
    await expect(page).toHaveURL(/when=past/)
    await expect(rows).toHaveCount(1)
    await expect(page.getByText(/^Heute · /)).toHaveCount(0)
  })

  test("a customer's page lists their appointments and opens one", async ({ page, request }) => {
    const { customerId } = await seedCustomer(request)
    const name = `Fiete-${Date.now() % 1e6}`
    const patientId = await seedPatient(request, customerId, name)
    const { appointmentId } = await seedTreatment(request, patientId)

    await signIn(page, `/customers/${customerId}`)
    await expect(page.getByRole('heading', { name: 'Termine' })).toBeVisible()
    await page.getByRole('link', { name: new RegExp(name) }).click()
    await expect(page).toHaveURL(new RegExp(`/appointments/${appointmentId}$`))
  })

  test('a new Termin starts from the customer, from an animal in their list, or from the animal', async ({
    page,
    request,
  }) => {
    const { customerId, lastName } = await seedCustomer(request)
    const first = `Fiffi-${Date.now() % 1e6}`
    const second = `Wuffi-${Date.now() % 1e6}`
    const firstId = await seedPatient(request, customerId, first)
    await seedPatient(request, customerId, second)
    // The visit's animals show once it has its time.
    const timed = async () => {
      await expect(page).toHaveURL(/\/appointments\/\d+$/)
      await page.getByLabel('Uhrzeit').fill('10:15')
      await page.getByLabel('Uhrzeit').blur()
      await expect(page.getByRole('status')).toHaveText('Gespeichert')
    }

    await signIn(page)
    // The customer's own visit: two animals, so none is chosen for the vet.
    await page.goto(`/customers/${customerId}`)
    await page.getByRole('button', { name: 'Neuer Termin', exact: true }).click()
    await timed()
    await expect(page.getByText(new RegExp(lastName)).first()).toBeVisible()
    await expect(page.getByRole('tab')).toHaveCount(0)

    // From the animal's row on the customer's page: that animal alone.
    await page.goto(`/customers/${customerId}`)
    await page.getByRole('button', { name: `Neuer Termin für ${second}` }).click()
    await timed()
    await expect(page.getByRole('tab')).toHaveCount(1)
    await expect(page.getByRole('tab', { name: new RegExp(second) })).toBeVisible()

    // From the animal's own page: that animal alone too.
    await page.goto(`/patients/${firstId}`)
    await page.getByRole('button', { name: 'Neuer Termin', exact: true }).click()
    await timed()
    await expect(page.getByRole('tab')).toHaveCount(1)
    await expect(page.getByRole('tab', { name: new RegExp(first) })).toBeVisible()
  })

  test('a second animal is a second tab, and "+ Tier" stays for a new one once all are there', async ({
    page,
    request,
  }) => {
    const { customerId } = await seedCustomer(request)
    const first = `Erst-${Date.now() % 1e6}`
    const second = `Zweit-${Date.now() % 1e6}`
    await seedPatient(request, customerId, first)
    await seedPatient(request, customerId, second)
    const { appointmentId } = await seedVisitWithoutAnimals(request, customerId)
    const visitService = await seedService(request, { perVisit: true })
    const animalService = await seedService(request)

    await signIn(page, `/appointments/${appointmentId}`)
    const picker = page.getByPlaceholder('Patienten')
    const addAnimal = page.getByRole('button', { name: 'Tier', exact: true })

    // Before any animal, only the visit's own positions can be written down.
    const visitPicker = page.getByPlaceholder('Leistung pro Termin suchen …')
    await visitPicker.fill(animalService.serviceName)
    await expect(
      page.getByRole('option', { name: new RegExp(animalService.serviceName) }),
    ).toHaveCount(0)
    await visitPicker.fill(visitService.serviceName)
    await expect(
      page.getByRole('option', { name: new RegExp(visitService.serviceName) }),
    ).toHaveCount(1)
    await visitPicker.fill('')

    // No animal yet: the search is offered straight away, and the first pick becomes a tab.
    await picker.fill(first)
    await page
      .getByRole('option', { name: new RegExp(first) })
      .first()
      .click()
    await expect(page.getByRole('tab', { name: new RegExp(first) })).toBeVisible()

    // The second comes through "+ Tier", and its tab opens.
    await addAnimal.click()
    await picker.fill(second)
    await page
      .getByRole('option', { name: new RegExp(second) })
      .first()
      .click()
    await expect(page.getByRole('tab', { name: new RegExp(second) })).toHaveAttribute(
      'aria-selected',
      'true',
    )
    // Both are tabs: no known animal is left to add, only a new one.
    await addAnimal.click()
    await picker.fill('')
    await expect(
      page.getByRole('option', { name: new RegExp(`^(${first}|${second})`) }),
    ).toHaveCount(0)
    await expect(page.getByRole('option', { name: 'Neues Tier …' })).toBeVisible()
    await addAnimal.click()

    // Taking one off offers it again.
    await page.getByRole('tabpanel').getByRole('button', { name: 'Entfernen' }).click()
    await page.getByRole('dialog').getByRole('button', { name: 'Entfernen' }).click()
    await expect(page.getByRole('tab')).toHaveCount(1)
    await addAnimal.click()
    await expect(page.getByRole('option', { name: new RegExp(`^${second}`) })).toBeVisible()
  })

  test('a Termin is only deleted once, and never after it has been billed', async ({
    page,
    request,
  }) => {
    await signIn(page)
    await navigate(page, 'Termine')
    await page.getByRole('button', { name: 'Neuer Termin' }).click()
    // "Neuer Termin" creates the record and routes to it; read the URL once that has happened,
    // not before, or this captures the list it is still leaving.
    await expect(page).toHaveURL(/\/appointments\/\d+$/)
    const url = page.url()

    // Asked first (issues.md 2): a dismissed dialog leaves the appointment alone.
    await page.getByRole('button', { name: 'Termin löschen' }).click()
    await page.getByRole('dialog').getByRole('button', { name: 'Abbrechen' }).click()
    await expect(page).toHaveURL(url)

    await page.getByRole('button', { name: 'Termin löschen' }).click()
    await page.getByRole('dialog').getByRole('button', { name: 'Löschen' }).click()
    await expect(page).toHaveURL(/\/appointments$/)

    // Billed, then cancelled. The number is burned either way, so the Termin stays — and the
    // screen has to say so rather than leaving a dead button (issues.md 1).
    const invoice = await seedAcceptedInvoice(request)
    const cancel = await request.post(`/api/invoices/${invoice.invoiceId}/cancel`)
    expect(cancel.ok()).toBeTruthy()

    const appointment = await request.get(`/api/treatments/${invoice.treatmentId}`)
    const appointmentId = ((await appointment.json()) as { appointment_id: number }).appointment_id
    await page.goto(`/appointments/${appointmentId}`)

    await page.getByRole('button', { name: 'Termin löschen' }).click()
    await page.getByRole('dialog').getByRole('button', { name: 'Löschen' }).click()
    await expect(page).toHaveURL(new RegExp(`/appointments/${appointmentId}$`))
    await expect(page.getByText(/bereits eine Rechnung geschrieben/)).toBeVisible()
  })

  test('a locked customer is not offered for removal before the treatment arrives', async ({
    page,
    request,
  }) => {
    await signIn(page)

    // A Termin whose treatment carries an animal: its customer is locked, because moving it
    // would strand the animal. Whether it is locked is only known once the treatment is in,
    // and "no animals" is what the page would assume until then — so the picker offered to
    // take the customer off. Long enough to be clicked, and long enough to put a second button
    // on the page beside the one that deletes the Termin.
    const invoice = await seedAcceptedInvoice(request)
    const treatment = await request.get(`/api/treatments/${invoice.treatmentId}`)
    const { appointment_id: appointmentId } = (await treatment.json()) as {
      appointment_id: number
    }
    const appointment = await request.get(`/api/appointments/${appointmentId}`)
    const { customer_name: customerName } = (await appointment.json()) as {
      customer_name: string
    }

    let arrive = () => {}
    const held = new Promise<void>((resolve) => {
      arrive = resolve
    })
    await page.route(`**/api/treatments/${invoice.treatmentId}`, async (route) => {
      await held
      await route.continue()
    })

    await page.goto(`/appointments/${appointmentId}`)
    // The customer is on screen, so the picker has rendered the branch that holds the button —
    // the assertion below is about its absence, not about a page that has not arrived yet.
    await expect(page.getByText(customerName, { exact: true })).toBeVisible()
    await expect(page.getByRole('button', { name: 'Entfernen' })).toHaveCount(0)

    arrive()
    await expect(page.getByText(invoice.invoiceNumber)).toBeVisible()
    await expect(page.getByRole('button', { name: 'Entfernen' })).toHaveCount(0)
  })

  test('the list names whose visit it is and which animals came', async ({ page, request }) => {
    const { customerId, lastName } = await seedCustomer(request)
    const animal = `Liste-${Date.now() % 1e6}`
    await seedTreatment(request, await seedPatient(request, customerId, animal))

    await signIn(page)
    await navigate(page, 'Termine')
    // Found by the animal's name, now that the list is about customer and animals, not notes.
    await page.getByPlaceholder('Suchen …').fill(animal)
    await expect(page.getByText(animal, { exact: true }).filter({ visible: true })).toBeVisible()
    await expect(
      page.getByText(new RegExp(lastName)).filter({ visible: true }).first(),
    ).toBeVisible()

    // Where it goes, and the drive there: the address under the visit, the route in Google Maps.
    await expect(
      page.getByText('Musterweg 5, 12345 Musterstadt', { exact: true }).filter({ visible: true }),
    ).toBeVisible()
    const route = page.getByRole('link', { name: 'Route', exact: true }).filter({ visible: true })
    await expect(route).toHaveAttribute(
      'href',
      /^https:\/\/www\.google\.com\/maps\/dir\/\?api=1&destination=Musterweg%205%2C%2012345%20Musterstadt/,
    )
    await expectNoSidewaysScroll(page)
  })

  test('a date typed before the time survives and is expanded', async ({ page }) => {
    await signIn(page)
    await navigate(page, 'Termine')
    await page.getByRole('button', { name: 'Neuer Termin' }).click()

    // Short input, no padding and no century — expanded on blur.
    const date = page.getByLabel('Datum')
    await date.fill('5.8.26')
    await date.blur()
    await expect(date).toHaveValue('05.08.2026')

    // Icon-only on a phone, but still named.
    await expect(page.getByRole('button', { name: 'Duplizieren', exact: true })).toBeVisible()
    await expect(page.getByRole('button', { name: 'Termin löschen', exact: true })).toBeVisible()

    // Still incomplete: a Termin needs a time, and none was invented for it.
    await expect(page.getByText('Unvollständig', { exact: true })).toBeVisible()

    // The time arrives second, and the date typed first is the one that is stored.
    // Typed as digits only: the field is ours now, not the browser's 12-hour control.
    const time = page.getByLabel('Uhrzeit')
    await time.fill('1500')
    await time.blur()
    await expect(time).toHaveValue('15:00')
    await expect(page.getByRole('status')).toHaveText('Gespeichert')
    await expect(page.getByText('Unvollständig', { exact: true })).toHaveCount(0)

    await page.reload()
    await expect(page.getByLabel('Datum')).toHaveValue('05.08.2026')
    await expect(page.getByLabel('Uhrzeit')).toHaveValue('15:00')
    await expect(page.getByRole('heading', { name: '05.08.2026' })).toBeVisible()
  })
})

/**
 * The browser's locale, not the app's. `<input type="time">` rendered in this one — an
 * en-US browser turned the German screen's Uhrzeit into a 12-hour AM/PM control that would
 * not take 15:00 — which is why the field is no longer native.
 */
test.describe('appointments on an en-US browser', () => {
  test.use({ locale: 'en-US' })

  test('the time is still German', async ({ page }) => {
    await signIn(page)
    await navigate(page, 'Termine')
    await page.getByRole('button', { name: 'Neuer Termin' }).click()

    const time = page.getByLabel('Uhrzeit')
    // A native time control's DOM value is `HH:mm` whatever it displays, so that alone
    // proves nothing. These two do: it is not the native control, and it takes an input
    // the native control rejects outright.
    await expect(time).toHaveAttribute('type', 'text')
    await time.fill('1500')
    await time.blur()
    await expect(time).toHaveValue('15:00')
    await expect(page.getByRole('status')).toHaveText('Gespeichert')
  })
})

/** A complete appointment for `customerId` with no animal on its treatment yet. */
async function seedVisitWithoutAnimals(
  request: APIRequestContext,
  customerId: number,
): Promise<{ appointmentId: number }> {
  const response = await request.post('/api/appointments', {
    data: { starts_at: new Date().toISOString(), customer_id: customerId },
  })
  const appointment = (await response.json()) as { id: number }
  return { appointmentId: appointment.id }
}
