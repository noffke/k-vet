import type { APIRequestContext } from '@playwright/test'
import { Client } from 'pg'
import { E2E_PASSWORD, E2E_USERNAME } from './credentials'

/**
 * API-driven seeding (T023): each spec asks for the master data it needs instead of
 * driving another story's UI, so the story specs stay independently runnable.
 */

/**
 * A formatted text as the editor writes it, one plain paragraph per line — what the API takes
 * for a reason, a finding or a text block (migration `0030`).
 */
export function doc(text: string) {
  return {
    type: 'doc',
    content: text
      .split('\n')
      .map((line) =>
        line === ''
          ? { type: 'paragraph' }
          : { type: 'paragraph', content: [{ type: 'text', text: line }] },
      ),
  }
}

/** Logs the request context in; every later call reuses the session cookie. */
export async function login(request: APIRequestContext): Promise<void> {
  const response = await request.post('/api/auth/login', {
    data: { username: E2E_USERNAME, password: E2E_PASSWORD },
  })
  if (!response.ok()) throw new Error(`login failed: ${response.status()}`)
}

async function post<T>(request: APIRequestContext, url: string, data?: unknown): Promise<T> {
  const response = await request.post(url, data === undefined ? {} : { data })
  if (!response.ok()) {
    throw new Error(`POST ${url} failed: ${response.status()} ${await response.text()}`)
  }
  return (await response.json()) as T
}

async function patch<T>(request: APIRequestContext, url: string, data: unknown): Promise<T> {
  const response = await request.patch(url, { data })
  if (!response.ok()) {
    throw new Error(`PATCH ${url} failed: ${response.status()} ${await response.text()}`)
  }
  return (await response.json()) as T
}

export interface SeededCustomer {
  customerId: number
  lastName: string
}

/**
 * A complete customer with one email address, at home on Musterweg 5 unless `street` says
 * otherwise (the fake Google routes only to `ROUTED_STREET`).
 */
export async function seedCustomer(
  request: APIRequestContext,
  options: { street?: string } = {},
): Promise<SeededCustomer> {
  await login(request)
  const customer = await post<{ id: number }>(request, '/api/customers')
  // Unique per run: a worker's specs share one database.
  const lastName = `Mustermann-${Date.now().toString().slice(-6)}`
  await patch(request, `/api/customers/${customer.id}`, {
    salutation: 'frau',
    first_name: 'Erika',
    last_name: lastName,
    home_street: options.street ?? 'Musterweg 5',
    home_zip: '12345',
    home_city: 'Musterstadt',
    phone: '030 12345678',
  })
  await post(request, `/api/customers/${customer.id}/emails`, {
    email: 'erika@example.com',
    email_type: 'private',
  })
  return { customerId: customer.id, lastName }
}

/** A complete patient belonging to `customerId`. */
export async function seedPatient(
  request: APIRequestContext,
  customerId: number,
  name = 'Bello',
): Promise<number> {
  const patient = await post<{ id: number }>(request, '/api/patients', {
    customer_id: customerId,
  })
  await patch(request, `/api/patients/${patient.id}`, {
    name,
    sex: 'male',
    species: 'Hund',
  })
  return patient.id
}

/** An appointment with the animal on its treatment, ready for billing lines. */
export async function seedTreatment(
  request: APIRequestContext,
  patientId: number,
): Promise<{ appointmentId: number; treatmentId: number }> {
  // The appointment says whose visit it is, and its treatment — made with it — inherits that
  // (issues.md 7), so the seed names the owner rather than letting the first animal imply it.
  const patient = await (await request.get(`/api/patients/${patientId}`)).json()
  const appointment = await post<{ id: number; treatment_id: number }>(
    request,
    '/api/appointments',
    {
      starts_at: new Date().toISOString(),
      customer_id: (patient as { customer_id: number }).customer_id,
    },
  )
  await post(request, `/api/treatments/${appointment.treatment_id}/patients`, {
    patient_id: patientId,
  })
  return { appointmentId: appointment.id, treatmentId: appointment.treatment_id }
}

export interface SeededDrug {
  drugId: number
  /** Unique per run, so a picker search cannot hit another spec's drug. */
  drugName: string
  /** Original packaging: a 100 ml bottle bought for 10.00 EUR net. */
  packagingId: number
  /** Subset packaging: 10 ml dispensed from the bottle. */
  subsetPackagingId: number
}

/** What a drug is counted in: the fixed list of migration 0051, as the API spells it. */
type DrugUnit =
  | 'ml'
  | 'gram'
  | 'tablet'
  | 'capsule'
  | 'dose'
  | 'ampoule'
  | 'applicator'
  | 'bottle'
  | 'piece'
  | 'original_pack'

/** A complete drug with an original and a subset packaging, priced per AMPreisV. */
export async function seedDrug(
  request: APIRequestContext,
  options: { packages?: number; unit?: DrugUnit } = {},
): Promise<SeededDrug> {
  const unit = options.unit ?? 'ml'
  await login(request)

  const supplier = await post<{ id: number }>(request, '/api/suppliers')
  await patch(request, `/api/suppliers/${supplier.id}`, { name: 'Großhandel GmbH' })
  const manufacturer = await post<{ id: number }>(request, '/api/manufacturers')
  await patch(request, `/api/manufacturers/${manufacturer.id}`, { name: 'Pharma AG' })

  const drug = await post<{ id: number }>(request, '/api/drugs')
  const drugName = `Amoxicillin-${Date.now().toString().slice(-6)}`
  await patch(request, `/api/drugs/${drug.id}`, {
    name: drugName,
    manufacturer_id: manufacturer.id,
    vat_percent: '19.000',
  })

  const original = await post<{ id: number }>(request, `/api/drugs/${drug.id}/packagings`, {
    kind: 'original',
  })
  await patch(request, `/api/packagings/${original.id}`, {
    unit,
    quantity: '100',
    list_price_net: '10.00',
    supplier_id: supplier.id,
  })

  const subset = await post<{ id: number }>(request, `/api/drugs/${drug.id}/packagings`, {
    kind: 'subset',
  })
  await patch(request, `/api/packagings/${subset.id}`, { unit, quantity: '10' })

  // Stock to dispense from. A dispense the lots cannot cover is refused now (FR-018,
  // issues.md 8) rather than booked against a lot that has nothing, so a drug the specs
  // dispense has to have arrived first — which is what happens in the practice too. Ten
  // bottles is well clear of the largest line any spec writes (a template's five); a spec
  // about the shortfall itself asks for fewer, or none.
  const packages = options.packages ?? 10
  if (packages > 0) {
    await post(request, `/api/packagings/${original.id}/stock-intakes`, {
      packages_received: packages,
      batch_number: `CH-SEED-${Date.now().toString().slice(-8)}`,
    })
  }

  return { drugId: drug.id, drugName, packagingId: original.id, subsetPackagingId: subset.id }
}

export interface SeededService {
  serviceId: number
  /** Unique per run, so a picker search cannot hit another spec's service. */
  serviceName: string
}

/**
 * A complete self-defined service, priced gross. `perVisit` marks it "pro Termin": its lines
 * belong to the visit, not to an animal (house call); left out, the server decides — which is
 * "pro Termin" for a travel-expense service and not otherwise.
 */
export async function seedService(
  request: APIRequestContext,
  options: { netPrice?: string; travelExpenses?: boolean; perVisit?: boolean; name?: string } = {},
): Promise<SeededService> {
  await login(request)
  const service = await post<{ id: number }>(request, '/api/services', { type: 'self_defined' })
  const serviceName = `${options.name ?? 'Untersuchung'}-${Date.now().toString().slice(-6)}`
  await patch(request, `/api/services/${service.id}`, {
    name: serviceName,
    vat_percent: '19.000',
    net_price: options.netPrice ?? '23.62',
    travel_expenses: options.travelExpenses ?? false,
    ...(options.perVisit === undefined ? {} : { per_visit: options.perVisit }),
  })
  return { serviceId: service.id, serviceName }
}

/**
 * The practice's address, to drive from. Setting it to what it already is changes nothing;
 * moving it would mark every customer's kilometres as outdated (migration 0031).
 */
export async function seedPracticeAddress(request: APIRequestContext): Promise<void> {
  await login(request)
  await patch(request, '/api/settings', {
    practice_street: 'Praxisweg 1',
    practice_zip: '12345',
    practice_city: 'Praxisstadt',
  })
}

/** A Preisauskunft kept with `customerId`, its positions priced as of now. */
export async function seedQuote(
  request: APIRequestContext,
  customerId: number,
  name: string,
  lines: { kind: 'service' | 'drug_packaging'; id: number; quantity: string }[],
): Promise<{ quoteId: number }> {
  await login(request)
  const quote = await post<{ id: number }>(request, '/api/quotes', { customer_id: customerId })
  await patch(request, `/api/quotes/${quote.id}`, { name, lines })
  return { quoteId: quote.id }
}

export interface SeededInvoice {
  invoiceId: number
  invoiceNumber: string
  treatmentId: number
}

/**
 * A treatment with one billed service line whose invoice is accepted — the state the
 * bookkeeping hand-off starts from. No recipients, so nothing is emailed.
 */
export async function seedAcceptedInvoice(request: APIRequestContext): Promise<SeededInvoice> {
  const { customerId } = await seedCustomer(request)
  const patientId = await seedPatient(request, customerId)
  const { treatmentId } = await seedTreatment(request, patientId)
  const { serviceId } = await seedService(request)

  await post(request, `/api/treatments/${treatmentId}/items`, {
    kind: 'service',
    service_id: serviceId,
    quantity: '1',
  })
  const invoice = await post<{ id: number; invoice_number: string }>(
    request,
    `/api/treatments/${treatmentId}/invoice`,
    {},
  )
  await post(request, `/api/invoices/${invoice.id}/accept`, {
    recipient_emails: [],
    send_at: new Date().toISOString(),
    template: 'Standard',
  })

  return { invoiceId: invoice.id, invoiceNumber: invoice.invoice_number, treatmentId }
}

/**
 * The same treatment, with the invoice already at the customer — where the bookkeeping
 * hand-off starts from. Marked as posted, because the E2E environment has no mail server.
 */
export async function seedSentInvoice(request: APIRequestContext): Promise<SeededInvoice> {
  const seeded = await seedAcceptedInvoice(request)
  await post(request, `/api/invoices/${seeded.invoiceId}/mark-posted`)
  return seeded
}

/**
 * Empties both waiting piles, so a spec can count from a known slate: everything released is
 * marked as sent, and everything sent is handed over.
 */
export async function clearPendingInvoices(request: APIRequestContext): Promise<void> {
  await login(request)
  const response = await request.get('/api/invoices?limit=500')
  const invoices = (await response.json()) as { id: number; status: string }[]
  for (const invoice of invoices.filter((entry) => entry.status === 'accepted')) {
    await post(request, `/api/invoices/${invoice.id}/mark-posted`)
  }
  const sent: { id: number }[] = await (await request.get('/api/invoices?pending=true')).json()
  await post(request, '/api/invoices/bulk-submit', { invoice_ids: sent.map(({ id }) => id) })
}

/**
 * A mail the queue gave up on — the mail server refused the address — for `invoiceId`. Written
 * straight into the database: the suite has no mail server, and the queue runs only every five
 * minutes, so a real failure would not arrive within a test.
 */
export async function seedFailedMail(invoiceId: number, address: string): Promise<void> {
  const client = new Client({
    connectionString: process.env.DATABASE_URL ?? 'postgres://kvet:kvet@localhost:5432/kvet_e2e',
  })
  await client.connect()
  try {
    await client.query(
      `INSERT INTO mail_queue
           (invoice_id, recipients, attempts, last_attempt_at, first_failure_at, last_error,
            refused, gave_up_at)
       VALUES ($1, ARRAY[$2], 1, now(), now(), 'permanent error (550): no such user here',
               true, now())`,
      [invoiceId, address],
    )
  } finally {
    await client.end()
  }
}

/**
 * Records `invoiceId` as emailed with `template`, as a delivery would — written straight into
 * the database, since the suite has no mail server for the queue to deliver to.
 */
export async function markEmailed(invoiceId: number, address: string, template: string) {
  const client = new Client({
    connectionString: process.env.DATABASE_URL ?? 'postgres://kvet:kvet@localhost:5432/kvet_e2e',
  })
  await client.connect()
  try {
    await client.query(
      `UPDATE invoice
          SET status = 'sent', ts_sent_email = now(), sent_email_to = ARRAY[$2],
              sent_email_template = $3
        WHERE id = $1`,
      [invoiceId, address, template],
    )
  } finally {
    await client.end()
  }
}
