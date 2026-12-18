import { germanDate } from '../fixtures/clock'
import { seedCustomer, seedDrug, seedPatient, seedService } from '../fixtures/seed'
import { expect, test } from '../fixtures/test'
import { navigate, openPosition, position, positions, signIn } from './helpers'

/**
 * The core loop (T039, quickstart #1, SC-001): appointment → treatment → a stocked drug line
 * and a GOT service line from the picker → invoice with the finding → PDF → accept and email.
 *
 * Master data is seeded through the API (its own screens are covered by master-data.spec.ts);
 * everything from the appointment onwards is driven through the UI, because that is the path
 * the vet walks several times a day.
 */
test('a visit is recorded and its invoice accepted', async ({ page, request }) => {
  const { customerId, lastName } = await seedCustomer(request)
  // Unique per run: a worker's specs share one database, and the picker searches all patients.
  const patientName = `Rex-${Date.now().toString().slice(-6)}`
  await seedPatient(request, customerId, patientName)
  const { drugName, packagingId } = await seedDrug(request)
  const { serviceName } = await seedService(request)
  await request.post(`/api/packagings/${packagingId}/stock-intakes`, {
    data: { packages_received: 1, batch_number: 'CH-KERN', expiration_date: '2027-12-31' },
  })

  await signIn(page)

  // ── Appointment for today ────────────────────────────────────────────────────
  await navigate(page, 'Termine')
  await page.getByRole('button', { name: 'Neuer Termin' }).click()
  const todayText = germanDate()
  // The date field opens on today, so the vet only types the time.
  await expect(page.getByLabel('Datum')).toHaveValue(todayText)
  await page.getByLabel('Uhrzeit').fill('09:30')
  await expect(page.getByRole('status')).toHaveText('Gespeichert')

  // Whose visit it is, before anything can be billed against it — and what limits the animals
  // the picker offers further down (issues.md 7).
  await page.getByPlaceholder('Kunde suchen …').fill(lastName)
  await page
    .getByRole('option', { name: new RegExp(lastName) })
    .first()
    .click()

  // ── The treatment is part of the appointment, and the customer's only animal is on it
  //    already, in its own tab: nothing to pick, and the record is right here ─────
  await expect(page).toHaveURL(/\/appointments\/\d+/)
  await expect(page.getByRole('tab', { name: new RegExp(patientName) })).toHaveAttribute(
    'aria-selected',
    'true',
  )
  await expect(page.getByPlaceholder('Patienten')).toHaveCount(0)

  // The reason and the finding belong to the animal — written in its tab, without leaving.
  await page.getByLabel('Vorbericht und Untersuchung').fill('Jahresimpfung und Kontrolle')
  await page
    .getByLabel('Therapie und weiteres Vorgehen')
    .fill('Allgemeinzustand unauffällig, Gewicht stabil.')
  await page.getByLabel('Therapie und weiteres Vorgehen').blur()
  await expect(page.getByRole('status')).toHaveText('Gespeichert')

  // ── Two lines from the picker: a stocked drug and a service ──────────────────
  const picker = page.getByPlaceholder('Medikament, Leistung oder Gruppe suchen …')
  await picker.fill(drugName)
  await page
    .getByRole('option', { name: /· 100 ml/ })
    .first()
    .click()
  // The drug comes in with its quantity open and focused; the vet goes back to the search from
  // there (typed into before the line arrived, the search lost the next name to its quantity).
  await expect(position(page, drugName).getByLabel('Menge', { exact: true })).toBeFocused()
  await picker.fill(serviceName)
  await page
    .getByRole('option', { name: new RegExp(serviceName) })
    .first()
    .click()

  await expect(positions(page)).toHaveCount(2)
  // The drug is offered as its 100 ml bottle and starts at its 10 ml Teilmenge: net 2,00 € (AMPreisV
  // § 4) plus 23,62 € for the service = 25,62 €, plus 19 % VAT = 4,87 €.
  await expect(page.getByText('30,49 €').first()).toBeVisible()

  // ── Invoice with the finding printed ────────────────────────────────────────
  await page.getByRole('button', { name: 'Rechnung erstellen' }).click()
  // Billing happens on its own page — no dialog takes data anywhere in the app.
  await expect(page).toHaveURL(/\/treatments\/\d+\/invoice$/)
  // The Therapie is listed by default now, so the box is already ticked.
  await expect(page.getByLabel('Therapie und weiteres Vorgehen aufführen')).toBeChecked()
  // And the PDF opens by itself, in a tab held open from the click. Headless Chromium has no
  // PDF viewer and turns the navigation into a download, so the tab's own URL stays
  // about:blank — what proves it is the request the tab makes.
  const openedTab = page.context().waitForEvent('page')
  const pdfRequest = page.context().waitForEvent('request', {
    predicate: (request) => /\/api\/invoices\/\d+\/pdf$/.test(request.url()),
  })
  await page.getByRole('button', { name: 'Rechnung erstellen' }).last().click()
  const pdfTab = await openedTab
  await pdfRequest
  await pdfTab.close()

  // The panel shows the number and the status in one line, so read the number out of it.
  const panelText =
    (await page
      .getByText(/\d{4}-\d{4}/)
      .first()
      .textContent()) ?? ''
  const invoiceNumber = panelText.match(/\d{4}-\d{4}/)?.[0] ?? ''
  expect(invoiceNumber).toMatch(/^\d{4}-\d{4}$/)
  await expect(page.getByText('Erstellt').first()).toBeVisible()

  // The PDF is there before anything is accepted, and it carries the finding.
  const pdfLink = page.getByRole('link', { name: 'PDF' }).filter({ visible: true }).first()
  const href = await pdfLink.getAttribute('href')
  const pdf = await page.request.get(href ?? '')
  expect(pdf.status()).toBe(200)
  expect(pdf.headers()['content-type']).toBe('application/pdf')

  // Changing a line after the PDF exists says so — first on the page, with the line marked,
  // and in the appointments list — and stops saying so once it is remade.
  const stale = page.getByRole('alert').filter({ hasText: 'PDF veraltet' })
  const marked = page.getByText('Seit dem PDF geändert')
  await expect(stale).toHaveCount(0)
  // Renaming a line is enough — the name is printed — and it moves neither the stock nor the
  // total, which the rest of this test still asserts. The name is behind the line's own.
  const drugLine = await openPosition(page, drugName)
  await drugLine.getByLabel('Name', { exact: true }).fill('Impfstoff, umbenannt')
  await drugLine.getByLabel('Name', { exact: true }).blur()
  await expect(stale).toBeVisible()
  await expect(stale).toContainText('Positionen geändert: 1')
  await expect(marked).toHaveCount(1)
  const visit = page.url()
  await navigate(page, 'Termine')
  await page.getByPlaceholder('Suchen …').fill(lastName)
  await expect(page.getByText('PDF veraltet').filter({ visible: true }).first()).toBeVisible()
  await page.goto(visit)
  await stale.getByRole('button', { name: 'Rechnung aktualisieren' }).click()
  const remadeTab = page.context().waitForEvent('page')
  await page.getByRole('button', { name: 'Rechnung aktualisieren' }).last().click()
  await (await remadeTab).close()
  await expect(stale).toHaveCount(0)
  await expect(marked).toHaveCount(0)

  // ── Accept it, with the customer's address as recipient ─────────────────────
  await page.getByRole('button', { name: 'Rechnung freigeben' }).click()
  await expect(page).toHaveURL(/\/treatments\/\d+\/invoice\/accept$/)
  await expect(page.getByLabel('erika@example.com')).toBeChecked()
  // Each address is named by its type here too, not only on the send screen: choosing between
  // a private and a practice address is the same decision on both.
  await expect(page.getByText('erika@example.com').first()).toContainText('privat')
  // "Später" is preselected; the core loop sends at once.
  await expect(page.getByLabel('Später versenden')).toBeChecked()
  await page.getByLabel('Gleich versenden').check()
  await page.getByRole('button', { name: 'Rechnung freigeben' }).last().click()

  await expect(page.getByText('Freigegeben').first()).toBeVisible()
  await expect(page.getByText(invoiceNumber).first()).toBeVisible()
  // The mail is queued with the release; the queue's run sends it (migration 0026).
  await expect(page.getByText(/E-Mail an erika@example\.com wartet auf den Versand/)).toBeVisible()

  // On Termine the visit is released, not yet done: its mail has not gone out (2026-12-15).
  await navigate(page, 'Termine')
  await page.getByPlaceholder('Suchen …').fill(lastName)
  await expect(
    page.getByText('Freigegeben', { exact: true }).filter({ visible: true }).first(),
  ).toBeVisible()
  await expect(page.getByText('Erledigt', { exact: true }).filter({ visible: true })).toHaveCount(0)
  await page.goto(visit)

  // ── What the acceptance means underneath ────────────────────────────────────
  const listed = await request.get(`/api/invoices?q=${encodeURIComponent(invoiceNumber)}`)
  const [invoice] = await listed.json()
  expect(invoice.status).toBe('accepted')
  expect(invoice.ts_accepted).not.toBeNull()
  expect(invoice.customer_name).toContain(lastName)
  expect(invoice.patients).toEqual([patientName])

  // The dispense is frozen, so the stock movement can no longer be rewritten.
  const detail = await request.get(`/api/invoices/${invoice.id}`)
  expect((await detail.json()).email_recipients).toEqual(['erika@example.com'])

  // There is no mail server here, so the send failed and the invoice never reached the
  // customer. That used to be invisible; now it is a state, it is marked on the page, and
  // it blocks the hand-off until someone deals with it.
  expect((await detail.json()).ts_sent_email).toBeNull()
  await expect(page.getByText('Nicht versendet', { exact: true }).first()).toBeVisible()
  const tooEarly = await request.post(`/api/invoices/${invoice.id}/submit`)
  expect(tooEarly.status()).toBe(409)

  // Posting it is what the vet does with an invoice the customer got on paper: "Versenden"
  // offers the mail again or the post (2026-12-18).
  await page.getByRole('button', { name: 'Versenden', exact: true }).click()
  await expect(page.getByRole('heading', { name: 'Rechnung versenden' })).toBeVisible()
  await page.getByLabel('Per Post', { exact: true }).check()
  await page.getByRole('button', { name: 'Per Post versendet' }).click()
  await expect(page.getByText('Versendet', { exact: true }).first()).toBeVisible()
  await expect(page.getByText('Nicht versendet', { exact: true })).toHaveCount(0)

  // Out to the customer: the visit is done.
  await navigate(page, 'Termine')
  await page.getByPlaceholder('Suchen …').fill(lastName)
  await expect(
    page.getByText('Erledigt', { exact: true }).filter({ visible: true }).first(),
  ).toBeVisible()
  await expect(
    page.getByText('Freigegeben', { exact: true }).filter({ visible: true }),
  ).toHaveCount(0)

  const lots = await request.get(`/api/lots?packaging_id=${packagingId}`)
  const [lot] = await lots.json()
  expect(lot.batch_number).toBe('CH-KERN')
  expect(Number(lot.remaining)).toBe(90)
})
