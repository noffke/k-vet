import {
  createRootRoute,
  createRoute,
  createRouter,
  Outlet,
  redirect,
} from '@tanstack/react-router'
import { AppLayout } from '@/components/AppLayout'
import { AppointmentDetailPage } from '@/features/appointments/AppointmentDetailPage'
import { AppointmentsPage } from '@/features/appointments/AppointmentsPage'
import { PackingListPage } from '@/features/appointments/PackingListPage'
import { LoginPage } from '@/features/auth/LoginPage'
import { sessionQueryOptions } from '@/features/auth/session'
import { CustomerDetailPage } from '@/features/customers/CustomerDetailPage'
import { CustomersPage } from '@/features/customers/CustomersPage'
import { DashboardPage } from '@/features/dashboard/DashboardPage'
import { InvoicesPage } from '@/features/invoices/InvoicesPage'
import {
  ManufacturerDetailPage,
  SupplierDetailPage,
} from '@/features/masterdata/AddressBookDetailPage'
import { MasterDataPage } from '@/features/masterdata/MasterDataPage'
import { PatientDetailPage } from '@/features/patients/PatientDetailPage'
import { DeliveryPage } from '@/features/pharmacy/DeliveryPage'
import { DrugDetailPage } from '@/features/pharmacy/DrugDetailPage'
import { LotDetailPage } from '@/features/pharmacy/LotDetailPage'
import { PharmacyPage } from '@/features/pharmacy/PharmacyPage'
import { StockCorrectionPage } from '@/features/pharmacy/StockCorrectionPage'
import { StockIntakePage } from '@/features/pharmacy/StockIntakePage'
import { QuotePage } from '@/features/quote/QuotePage'
import { ServiceDetailPage, ServicesPage } from '@/features/services/ServicesPage'
import { SettingsPage } from '@/features/settings/SettingsPage'
import { NotFoundPage } from '@/features/shell/NotFoundPage'
import { TemplateDetailPage, TemplatesPage } from '@/features/templates/TemplatesPage'
import { TextBlockDetailPage } from '@/features/textblocks/TextBlockDetailPage'
import { TextBlocksPage } from '@/features/textblocks/TextBlocksPage'
import { InvoiceAcceptPage } from '@/features/treatments/InvoiceAcceptPage'
import { InvoiceCancellationPage } from '@/features/treatments/InvoiceCancellationPage'
import { InvoiceCreatePage } from '@/features/treatments/InvoiceCreatePage'
import { InvoiceSendPage } from '@/features/treatments/InvoiceSendPage'
import { TreatmentPage } from '@/features/treatments/TreatmentPage'
import { queryClient } from '@/lib/query'

const rootRoute = createRootRoute({
  component: () => <Outlet />,
  notFoundComponent: NotFoundPage,
})

const loginRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: '/login',
  component: LoginPage,
  // Why the vet is looking at this screen. The toast that announced it has faded by the
  // time someone comes back to the tab, so the reason has to survive in the URL.
  validateSearch: (search: Record<string, unknown>): { expired?: boolean } =>
    search.expired ? { expired: true } : {},
})

/**
 * Everything below the layout route requires a session. The guard resolves the session
 * query once and reuses the cache, so a reload does not flash the login screen.
 */
const appRoute = createRoute({
  getParentRoute: () => rootRoute,
  id: 'app',
  component: AppLayout,
  beforeLoad: async () => {
    const session = await queryClient.ensureQueryData(sessionQueryOptions())
    if (!session.authenticated) throw redirect({ to: '/login' })
  },
})

const invoicesRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/invoices',
  component: InvoicesPage,
})

const settingsRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/settings',
  component: SettingsPage,
})

const dashboardRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/',
  component: DashboardPage,
})

const appointmentsRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/appointments',
  // `when=past` is the "Vergangen" tab; absent means "Anstehend".
  validateSearch: (search: Record<string, unknown>): { when?: 'past' } =>
    search.when === 'past' ? { when: 'past' } : {},
  component: AppointmentsPage,
})

const packingListRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/packing-list',
  // The day (`yyyy-MM-dd`); absent means today.
  validateSearch: (search: Record<string, unknown>): { date?: string } =>
    typeof search.date === 'string' && /^\d{4}-\d{2}-\d{2}$/.test(search.date)
      ? { date: search.date }
      : {},
  component: PackingListPage,
})

const appointmentDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/appointments/$id',
  // `tier` is the open animal's tab (its patient_treatment id); absent means the first.
  validateSearch: (search: Record<string, unknown>): { tier?: number } => {
    const tier = Number(search.tier)
    return Number.isInteger(tier) && tier > 0 ? { tier } : {}
  },
  component: AppointmentDetailPage,
})

const customersRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/customers',
  component: CustomersPage,
})

const customerDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/customers/$id',
  component: CustomerDetailPage,
})

const patientDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/patients/$id',
  component: PatientDetailPage,
})

const pharmacyRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/pharmacy',
  component: PharmacyPage,
})

// A static segment, so it wins over `/pharmacy/$id`.
const deliveryRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/pharmacy/delivery',
  component: DeliveryPage,
})

const drugDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/pharmacy/$id',
  component: DrugDetailPage,
})

const stockIntakeRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/pharmacy/$id/intake',
  // A Wareneingang kept while it was entered (2026-12-15), resumed from the drug's page.
  validateSearch: (search: Record<string, unknown>): { draft?: number } => {
    const draft = Number(search.draft)
    return Number.isInteger(draft) && draft > 0 ? { draft } : {}
  },
  component: StockIntakePage,
})

const lotDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/lots/$id',
  component: LotDetailPage,
})

const masterDataRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/masterdata',
  component: MasterDataPage,
})

const manufacturerDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/masterdata/manufacturers/$id',
  component: ManufacturerDetailPage,
})

const supplierDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/masterdata/suppliers/$id',
  component: SupplierDetailPage,
})

const stockCorrectionRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/lots/$id/correction',
  component: StockCorrectionPage,
})

const servicesRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/services',
  component: ServicesPage,
})

const serviceDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/services/$id',
  component: ServiceDetailPage,
})

// Preisauskunft: positions priced for a caller, kept with the customer.
const quoteRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/quote',
  // The quote being worked on, by its id; without one the page starts a new one.
  validateSearch: (search: Record<string, unknown>): { id?: number } => {
    const id = Number(search.id)
    return Number.isInteger(id) && id > 0 ? { id } : {}
  },
  component: QuotePage,
})

const templatesRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/templates',
  component: TemplatesPage,
})

const templateDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/templates/$id',
  component: TemplateDetailPage,
})

const textBlocksRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/text-blocks',
  component: TextBlocksPage,
})

const textBlockDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/text-blocks/$id',
  component: TextBlockDetailPage,
})

const treatmentRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/treatments/$id',
  component: TreatmentPage,
})

const invoiceCreateRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/treatments/$id/invoice',
  component: InvoiceCreatePage,
})

const invoiceAcceptRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/treatments/$id/invoice/accept',
  component: InvoiceAcceptPage,
})

const invoiceSendRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/treatments/$id/invoice/send',
  component: InvoiceSendPage,
})

const invoiceCancellationRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/treatments/$id/invoice/cancellation',
  component: InvoiceCancellationPage,
})

const routeTree = rootRoute.addChildren([
  loginRoute,
  appRoute.addChildren([
    dashboardRoute,
    invoicesRoute,
    settingsRoute,
    appointmentsRoute,
    appointmentDetailRoute,
    packingListRoute,
    customersRoute,
    customerDetailRoute,
    patientDetailRoute,
    pharmacyRoute,
    drugDetailRoute,
    deliveryRoute,
    stockIntakeRoute,
    lotDetailRoute,
    stockCorrectionRoute,
    masterDataRoute,
    manufacturerDetailRoute,
    supplierDetailRoute,
    servicesRoute,
    serviceDetailRoute,
    quoteRoute,
    templatesRoute,
    templateDetailRoute,
    textBlocksRoute,
    textBlockDetailRoute,
    treatmentRoute,
    invoiceCreateRoute,
    invoiceAcceptRoute,
    invoiceSendRoute,
    invoiceCancellationRoute,
  ]),
])

export const router = createRouter({
  routeTree,
  defaultPreload: 'intent',
  // Another record is another page: from an appointment to its duplicate, what was typed and
  // what is still being saved belong to the first one.
  defaultRemountDeps: ({ params }) => params,
  scrollRestoration: true,
})

declare module '@tanstack/react-router' {
  interface Register {
    router: typeof router
  }
}
