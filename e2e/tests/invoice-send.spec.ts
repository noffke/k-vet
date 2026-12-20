import {
  clearPendingInvoices,
  markEmailed,
  seedAcceptedInvoice,
  seedCustomer,
  seedFailedMail,
  seedPatient,
  seedService,
  seedTreatment,
} from '../fixtures/seed'
import { expect, test } from '../fixtures/test'
import { signIn } from './helpers'

/**
 * Getting a released invoice to the customer by e-mail. No request talks to the mail server
 * (migration 0026): sending queues the mail, the queue's run delivers it every five minutes, and
 * what failed waits on the dashboard to be retried or removed.
 */
test.describe('sending an invoice', () => {
  test('names each address by type and queues the mail', async ({ page, request }) => {
    const invoice = await seedAcceptedInvoice(request)
    await signIn(page, `/treatments/${invoice.treatmentId}/invoice/send`)
    await expect(page.getByText('erika@example.com').first()).toContainText('privat')

    // Sending again opens on "Später" like releasing does; this one is meant to go now.
    await expect(page.getByLabel('Später versenden')).toBeChecked()
    await page.getByLabel('Gleich versenden').check()
    await page.getByRole('button', { name: 'E-Mail senden', exact: true }).click()
    await expect(page.getByText('Die E-Mail wird in den nächsten Minuten versendet.')).toBeVisible()
    // Back on the appointment, which says where the mail is.
    await expect(page).toHaveURL(/\/appointments\/\d+/)
    await expect(
      page.getByText(/E-Mail an erika@example\.com wartet auf den Versand/),
    ).toBeVisible()
    await expect(page.getByText('Nicht versendet', { exact: true })).toBeVisible()
  })

  test('a new address typed when sending again is offered to the customer', async ({
    page,
    request,
  }) => {
    const invoice = await seedAcceptedInvoice(request)
    const address = `neu-${invoice.invoiceId}@example.com`
    await signIn(page, `/treatments/${invoice.treatmentId}/invoice/send`)

    // The same page as releasing: one more address, and the question whether to keep it.
    await page.getByLabel('Gleich versenden').check()
    await page.getByLabel('Weitere E-Mail-Adresse').fill(address)
    await page.getByRole('button', { name: 'E-Mail senden', exact: true }).click()
    const dialog = page.getByRole('dialog')
    await expect(dialog).toContainText(address)
    await dialog.getByRole('button', { name: 'Nur diesmal verwenden' }).click()

    await expect(page.getByText(`E-Mail an erika@example.com, ${address} wartet`)).toBeVisible()
  })

  // The mail bounced; the vet asks for the right address, corrects it on the customer's record
  // and sends again — to the corrected one, not to where it bounced from (2026-12-18).
  test('sending again ticks the corrected address, not the one it went to', async ({
    page,
    request,
  }) => {
    const invoice = await seedAcceptedInvoice(request)
    const sent = await request.post(`/api/invoices/${invoice.invoiceId}/send`, {
      data: {
        recipient_emails: ['erika@example.com'],
        send_at: new Date().toISOString(),
        template: 'Standard',
      },
    })
    expect(sent.ok()).toBe(true)
    await markEmailed(invoice.invoiceId, 'erika@example.com', 'Standard')

    // The appointment is open, with its copy of the customer's addresses, while the address is
    // corrected on the customer's record.
    await signIn(page, `/treatments/${invoice.treatmentId}`)
    const again = page.getByRole('button', { name: 'E-Mail senden', exact: true })
    await expect(again).toBeVisible()
    const treatment = await (await request.get(`/api/treatments/${invoice.treatmentId}`)).json()
    const customer = await (await request.get(`/api/customers/${treatment.customer_id}`)).json()
    const corrected = `korrigiert-${invoice.invoiceId}@example.com`
    const patched = await request.patch(`/api/customer-emails/${customer.emails[0].id}`, {
      data: { email: corrected },
    })
    expect(patched.ok()).toBe(true)

    await again.click()
    await expect(page.getByLabel(corrected)).toBeChecked()
    await expect(page.getByLabel('erika@example.com')).not.toBeChecked()
  })

  // Every release says how the invoice goes out (2026-12-18). "Per Post" releases it and puts
  // it with the customer in one step: no mail, nothing left to mark.
  test('releasing "Per Post" puts the invoice with the customer at once', async ({
    page,
    request,
  }) => {
    const { customerId } = await seedCustomer(request)
    const patientId = await seedPatient(request, customerId)
    const { treatmentId } = await seedTreatment(request, patientId)
    const { serviceId } = await seedService(request)
    await request.post(`/api/treatments/${treatmentId}/items`, {
      data: { kind: 'service', service_id: serviceId, quantity: '1' },
    })
    const invoice = (await (
      await request.post(`/api/treatments/${treatmentId}/invoice`, { data: {} })
    ).json()) as { id: number }

    await signIn(page, `/treatments/${treatmentId}/invoice/accept`)
    // The customer has an address, so the page opens on the mail.
    await expect(page.getByLabel('Per E-Mail', { exact: true })).toBeChecked()
    await expect(page.getByText('erika@example.com').first()).toBeVisible()
    await page.getByLabel('Per Post', { exact: true }).check()
    // On paper: no addresses, no time to send.
    await expect(page.getByText('erika@example.com')).toHaveCount(0)
    await expect(page.getByLabel('Gleich versenden')).toHaveCount(0)
    await page.getByRole('button', { name: 'Rechnung freigeben' }).last().click()

    // Back on the appointment: out to the customer, nothing waiting, nothing to post.
    await expect(page).toHaveURL(/\/appointments\/\d+/)
    await expect(page.getByText('Versendet', { exact: true }).first()).toBeVisible()
    await expect(page.getByText('Nicht versendet', { exact: true })).toHaveCount(0)
    await expect(page.getByRole('button', { name: 'Versenden', exact: true })).toHaveCount(0)
    const released = await (await request.get(`/api/invoices/${invoice.id}`)).json()
    expect(released.status).toBe('sent')
    expect(released.ts_sent_post).not.toBeNull()
    expect(released.email_queue).toBeNull()
  })

  test("the appointment's documents can go with the invoice", async ({ page, request }) => {
    const { customerId } = await seedCustomer(request)
    const patientId = await seedPatient(request, customerId)
    const { treatmentId } = await seedTreatment(request, patientId)
    const { serviceId } = await seedService(request)
    await request.post(`/api/treatments/${treatmentId}/items`, {
      data: { kind: 'service', service_id: serviceId, quantity: '1' },
    })
    const invoice = (await (
      await request.post(`/api/treatments/${treatmentId}/invoice`, { data: {} })
    ).json()) as { id: number }

    // A lab result, uploaded on the animal's tab of the visit.
    const name = `Laborbefund-${Date.now()}.pdf`
    await signIn(page, `/treatments/${treatmentId}`)
    await page.locator('input[type=file]').setInputFiles({
      name,
      mimeType: 'application/pdf',
      buffer: Buffer.from('%PDF-1.7 Blutbild'),
    })
    await expect(page.getByRole('link', { name })).toBeVisible()

    await page.goto(`/treatments/${treatmentId}/invoice/accept`)
    // Offered, not chosen: what goes with the invoice is the vet's call.
    const document = page.getByRole('checkbox', { name })
    await expect(document).not.toBeChecked()
    await document.check()
    await page.getByLabel('Gleich versenden').check()
    await page.getByRole('button', { name: 'Rechnung freigeben' }).last().click()
    await expect(page).toHaveURL(/\/appointments\/\d+/)

    const released = await (await request.get(`/api/invoices/${invoice.id}`)).json()
    expect(released.email_queue.attachment_ids).toHaveLength(1)
  })

  test('a failed mail waits on the dashboard to be retried or removed', async ({
    page,
    request,
  }) => {
    // A known slate, so both are among the few "Nicht versendet" lists.
    await clearPendingInvoices(request)
    const retried = await seedAcceptedInvoice(request)
    const removed = await seedAcceptedInvoice(request)
    await seedFailedMail(retried.invoiceId, `alt-${retried.invoiceId}@example.com`)
    await seedFailedMail(removed.invoiceId, `weg-${removed.invoiceId}@example.com`)

    await signIn(page, '/')
    // "Nicht versendet" sets a failed mail apart, with the reason — and no longer claims of
    // every released invoice that it never reached the customer.
    const unsent = page
      .locator('section')
      .filter({ has: page.getByRole('heading', { name: /Nicht versendet/ }) })
    await expect(unsent.locator(`a[href="/treatments/${retried.treatmentId}"]`)).toContainText(
      'E-Mail-Versand abgebrochen: permanent error (550)',
    )
    await expect(unsent).not.toContainText('nie beim Kunden angekommen')

    const card = page.locator('section').filter({ hasText: 'E-Mail-Versand fehlgeschlagen' })
    const row = (invoiceNumber: string) =>
      card.getByRole('listitem').filter({ hasText: invoiceNumber })

    // What the mail server said, and that it will not be asked again by itself.
    await expect(row(retried.invoiceNumber)).toContainText('Abgelehnt — kein weiterer Versuch')
    await expect(row(retried.invoiceNumber)).toContainText('550')

    // The appointment says so too, and leads here.
    await row(retried.invoiceNumber).getByRole('link').click()
    await expect(
      page.getByText(/E-Mail-Versand abgebrochen: permanent error \(550\)/),
    ).toBeVisible()
    await page.goto('/')

    await row(retried.invoiceNumber).getByRole('button', { name: 'Erneut versuchen' }).click()
    await expect(page.getByText(/mit dem nächsten Durchlauf erneut versendet/)).toBeVisible()
    await expect(row(retried.invoiceNumber)).toHaveCount(0)

    await row(removed.invoiceNumber)
      .getByRole('button', { name: 'Aus der Warteschlange entfernen' })
      .click()
    await expect(row(removed.invoiceNumber)).toHaveCount(0)

    // Retried, the mail waits for the next run; removed, the invoice is simply not sent.
    await page.goto(`/treatments/${retried.treatmentId}`)
    await expect(page.getByText(/wartet auf den Versand/)).toBeVisible()
    await page.goto(`/treatments/${removed.treatmentId}`)
    await expect(page.getByText('Nicht versendet', { exact: true })).toBeVisible()
    await expect(page.getByText(/wartet auf den Versand|E-Mail-Versand abgebrochen/)).toHaveCount(0)
  })
})
