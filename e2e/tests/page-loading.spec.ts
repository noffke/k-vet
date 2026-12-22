import { expect, test } from '../fixtures/test'
import { signIn } from './helpers'

// Pages are loaded when they are first opened, so one can be missing: no network on a house call,
// or a new release that has replaced its script.
test('a page that cannot be loaded says so and offers a reload', async ({ page }) => {
  await signIn(page)
  await expect(page.getByRole('heading', { level: 1 })).toBeVisible()
  await page.route(/\/assets\/.*\.js/, (route) => route.abort())
  await page.evaluate(() => {
    window.history.pushState({}, '', '/services')
    window.dispatchEvent(new PopStateEvent('popstate'))
  })
  await expect(page.getByText('Diese Seite konnte nicht geladen werden.')).toBeVisible()
  await page.unroute(/\/assets\/.*\.js/)
  await page.getByRole('button', { name: 'Neu laden' }).click()
  await expect(page.getByRole('heading', { name: 'Leistungen', level: 1 })).toBeVisible()
})

test('a script of another release is not answered with a page', async ({ request }) => {
  expect((await request.get('/assets/index-gone.js')).status()).toBe(404)
  expect((await request.get('/customers/1')).status()).toBe(200)
})
