import {
  createRootRoute,
  createRoute,
  createRouter,
  lazyRouteComponent,
  Outlet,
  redirect,
} from '@tanstack/react-router'
import { AppLayout } from '@/components/AppLayout'
import { PageError } from '@/components/PageError'
import { LoginPage } from '@/features/auth/LoginPage'
import { sessionQueryOptions } from '@/features/auth/session'
import { DashboardPage } from '@/features/dashboard/DashboardPage'
import { NotFoundPage } from '@/features/shell/NotFoundPage'
import { queryClient } from '@/lib/query'

/**
 * A page whose script is loaded when it is first gone to — or pointed at (`defaultPreload`). The
 * Übersicht and the login come with the app, being what it opens on.
 *
 * The router would reload the browser by itself when a script is missing, and cut off what the
 * page just left is still saving; it recognises that by the browser's message, so the error is
 * passed on as another one, and `PageError` offers the reload.
 */
const page: typeof lazyRouteComponent = (load, name) =>
  lazyRouteComponent(
    () =>
      load().catch((cause: unknown) => {
        throw new Error('a page could not be loaded', { cause })
      }),
    name,
  )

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
  component: page(() => import('@/features/invoices/InvoicesPage'), 'InvoicesPage'),
})

const settingsRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/settings',
  component: page(() => import('@/features/settings/SettingsPage'), 'SettingsPage'),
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
  component: page(() => import('@/features/appointments/AppointmentsPage'), 'AppointmentsPage'),
})

const packingListRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/packing-list',
  // The day (`yyyy-MM-dd`); absent means today.
  validateSearch: (search: Record<string, unknown>): { date?: string } =>
    typeof search.date === 'string' && /^\d{4}-\d{2}-\d{2}$/.test(search.date)
      ? { date: search.date }
      : {},
  component: page(() => import('@/features/appointments/PackingListPage'), 'PackingListPage'),
})

const appointmentDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/appointments/$id',
  // `tier` is the open animal's tab (its patient_treatment id); absent means the first.
  validateSearch: (search: Record<string, unknown>): { tier?: number } => {
    const tier = Number(search.tier)
    return Number.isInteger(tier) && tier > 0 ? { tier } : {}
  },
  component: page(
    () => import('@/features/appointments/AppointmentDetailPage'),
    'AppointmentDetailPage',
  ),
})

const customersRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/customers',
  component: page(() => import('@/features/customers/CustomersPage'), 'CustomersPage'),
})

const customerDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/customers/$id',
  component: page(() => import('@/features/customers/CustomerDetailPage'), 'CustomerDetailPage'),
})

const patientDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/patients/$id',
  component: page(() => import('@/features/patients/PatientDetailPage'), 'PatientDetailPage'),
})

const pharmacyRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/pharmacy',
  component: page(() => import('@/features/pharmacy/PharmacyPage'), 'PharmacyPage'),
})

// A static segment, so it wins over `/pharmacy/$id`.
const deliveryRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/pharmacy/delivery',
  component: page(() => import('@/features/pharmacy/DeliveryPage'), 'DeliveryPage'),
})

const drugDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/pharmacy/$id',
  component: page(() => import('@/features/pharmacy/DrugDetailPage'), 'DrugDetailPage'),
})

const stockIntakeRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/pharmacy/$id/intake',
  // A Wareneingang kept while it was entered (2026-12-15), resumed from the drug's page.
  validateSearch: (search: Record<string, unknown>): { draft?: number } => {
    const draft = Number(search.draft)
    return Number.isInteger(draft) && draft > 0 ? { draft } : {}
  },
  component: page(() => import('@/features/pharmacy/StockIntakePage'), 'StockIntakePage'),
})

const lotDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/lots/$id',
  component: page(() => import('@/features/pharmacy/LotDetailPage'), 'LotDetailPage'),
})

const masterDataRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/masterdata',
  component: page(() => import('@/features/masterdata/MasterDataPage'), 'MasterDataPage'),
})

const manufacturerDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/masterdata/manufacturers/$id',
  component: page(
    () => import('@/features/masterdata/AddressBookDetailPage'),
    'ManufacturerDetailPage',
  ),
})

const supplierDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/masterdata/suppliers/$id',
  component: page(
    () => import('@/features/masterdata/AddressBookDetailPage'),
    'SupplierDetailPage',
  ),
})

const stockCorrectionRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/lots/$id/correction',
  component: page(() => import('@/features/pharmacy/StockCorrectionPage'), 'StockCorrectionPage'),
})

const servicesRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/services',
  component: page(() => import('@/features/services/ServicesPage'), 'ServicesPage'),
})

const serviceDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/services/$id',
  component: page(() => import('@/features/services/ServicesPage'), 'ServiceDetailPage'),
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
  component: page(() => import('@/features/quote/QuotePage'), 'QuotePage'),
})

const templatesRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/templates',
  component: page(() => import('@/features/templates/TemplatesPage'), 'TemplatesPage'),
})

const templateDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/templates/$id',
  component: page(() => import('@/features/templates/TemplatesPage'), 'TemplateDetailPage'),
})

const textBlocksRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/text-blocks',
  component: page(() => import('@/features/textblocks/TextBlocksPage'), 'TextBlocksPage'),
})

const textBlockDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/text-blocks/$id',
  component: page(() => import('@/features/textblocks/TextBlockDetailPage'), 'TextBlockDetailPage'),
})

const treatmentRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/treatments/$id',
  component: page(() => import('@/features/treatments/TreatmentPage'), 'TreatmentPage'),
})

const invoiceCreateRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/treatments/$id/invoice',
  component: page(() => import('@/features/treatments/InvoiceCreatePage'), 'InvoiceCreatePage'),
})

const invoiceAcceptRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/treatments/$id/invoice/accept',
  component: page(() => import('@/features/treatments/InvoiceAcceptPage'), 'InvoiceAcceptPage'),
})

const invoiceSendRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/treatments/$id/invoice/send',
  component: page(() => import('@/features/treatments/InvoiceSendPage'), 'InvoiceSendPage'),
})

const invoiceCancellationRoute = createRoute({
  getParentRoute: () => appRoute,
  path: '/treatments/$id/invoice/cancellation',
  component: page(
    () => import('@/features/treatments/InvoiceCancellationPage'),
    'InvoiceCancellationPage',
  ),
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
  defaultErrorComponent: PageError,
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
