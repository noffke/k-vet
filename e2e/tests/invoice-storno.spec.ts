import { markEmailed, seedAcceptedInvoice } from '../fixtures/seed'
import { expect, test } from '../fixtures/test'
import { pdfText, signIn } from './helpers'

/**
 * A cancelled invoice the customer got by e-mail reaches them once more, stamped "Storniert"
 * (2026-12-20): with the correction, which names it, or in a Storno mail of its own when nothing
 * replaces it. Checked against the real PDFs.
 */
test.describe('a cancelled invoice that went out by e-mail', () => {
  test('goes with its correction, stamped, and the correction names it', async ({
    page,
    request,
  }) => {
    const old = await seedAcceptedInvoice(request)
    await markEmailed(old.invoiceId, 'erika@example.com', 'Standard')

    // Correcting it — "Rechnung aktualisieren" on a sent invoice warns that it is cancelled.
    await signIn(page, `/treatments/${old.treatmentId}/invoice`)
    await expect(
      page.getByText('Beim Aktualisieren wird sie storniert', { exact: false }).first(),
    ).toBeVisible()
    const corrected = await request.post(`/api/treatments/${old.treatmentId}/invoice`, {
      data: {},
    })
    expect(corrected.ok(), await corrected.text()).toBe(true)
    const correction = (await corrected.json()) as { id: number; invoice_number: string }

    // The cancelled one, stamped; the correction, naming it.
    const stamped = await page.request.get(`/api/invoices/${old.invoiceId}/pdf`)
    expect(stamped.headers()['content-disposition']).toContain(
      `Rechnung-${old.invoiceNumber}-storniert.pdf`,
    )
    expect(await pdfText(Buffer.from(await stamped.body()), { raw: true })).toContain('STORNIERT')
    const original = await page.request.get(`/api/invoices/${old.invoiceId}/pdf?original=true`)
    expect(await pdfText(Buffer.from(await original.body()), { raw: true })).not.toContain(
      'STORNIERT',
    )
    const newPdf = await page.request.get(`/api/invoices/${correction.id}/pdf`)
    expect((await pdfText(Buffer.from(await newPdf.body()))).replace(/\s+/g, ' ')).toContain(
      `Diese Rechnung ersetzt die Rechnung Nr. ${old.invoiceNumber} vom`,
    )

    // Releasing the correction offers the stamped copy, ticked: the customer has the old one.
    await page.goto(`/treatments/${old.treatmentId}/invoice/accept`)
    const replaced = page.getByLabel(`Stornierte Rechnung ${old.invoiceNumber}`)
    await expect(replaced).toBeChecked()
    await page.getByLabel('Gleich versenden').check()
    await page.getByRole('button', { name: 'Rechnung freigeben' }).last().click()
    await expect(page).toHaveURL(/\/appointments\/\d+/)
    await expect(
      page.getByText(`Ersetzt die Rechnung ${old.invoiceNumber}`).filter({ visible: true }),
    ).toBeVisible()
    const released = await (await request.get(`/api/invoices/${correction.id}`)).json()
    expect(released.email_queue.kind).toBe('invoice')
    expect(released.email_queue.with_replaced).toBe(true)
  })

  test('with nothing after it, its Storno is mailed on its own', async ({ page, request }) => {
    const old = await seedAcceptedInvoice(request)
    await markEmailed(old.invoiceId, 'erika@example.com', 'Standard')
    expect((await request.post(`/api/invoices/${old.invoiceId}/cancel`)).ok()).toBe(true)

    await signIn(page, `/treatments/${old.treatmentId}`)
    await expect(
      page.getByRole('link', { name: 'PDF (storniert)' }).filter({ visible: true }),
    ).toBeVisible()
    await expect(
      page.getByRole('link', { name: 'Original-PDF' }).filter({ visible: true }),
    ).toBeVisible()
    await page.getByRole('button', { name: 'Stornierung per E-Mail senden' }).click()

    // Where the invoice went, ticked; no choice of text, no documents.
    await expect(page.getByLabel('erika@example.com')).toBeChecked()
    await expect(page.getByText('Dokumente anhängen')).toHaveCount(0)
    await expect(
      page.getByText(`Im Anhang geht die Rechnung ${old.invoiceNumber} noch einmal mit`),
    ).toBeVisible()
    await page.getByLabel('Gleich versenden').check()
    await page.getByRole('button', { name: 'Stornierung senden' }).click()
    await expect(page.getByText('Die E-Mail wird in den nächsten Minuten versendet.')).toBeVisible()
    await expect(page).toHaveURL(/\/appointments\/\d+/)
    // Queued: the button gives way to the note of the waiting mail.
    await expect(page.getByRole('button', { name: 'Stornierung per E-Mail senden' })).toHaveCount(0)

    const withdrawn = await (await request.get(`/api/invoices/${old.invoiceId}`)).json()
    expect(withdrawn.status).toBe('cancelled')
    expect(withdrawn.email_queue.kind).toBe('cancellation')
    expect(withdrawn.email_queue.recipients).toEqual(['erika@example.com'])
  })
})
