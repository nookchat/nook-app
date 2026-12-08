import { APP_URL, check, finish, HOME, launch, makeSpace, stoppedEarly } from './harness.mjs'

// A space link opened in a browser on a computer offers the desktop app first. Continue in the
// browser opens the space here. Remember my choice keeps either answer for the next link.
const browser = await launch({ askToOpen: true })
const TITLE = '.welcome-title'
const until = (page, fn, arg, ms = 15_000) => page.waitForFunction(fn, arg, { timeout: ms }).then(() => true, () => false)
const titled = (page, text) => until(page, (t) => document.querySelector('.welcome-title')?.textContent === t, text)

try {
  const alice = await browser.newPage()
  await alice.goto(APP_URL)
  await alice.waitForSelector(HOME)
  check('Nook opened with no link asks nothing', !(await alice.locator('.open-in-app').count()))
  await makeSpace(alice, 'app links')
  await alice.waitForSelector('.space-name')
  const link = alice.url()
  const tail = new URL(link).hash

  const bob = await browser.newPage()
  await bob.goto(link)
  check('a space link offers the app first', await titled(bob, 'Open this space in the app?'))
  const href = await bob.locator('button:has-text("Open in the Nook app")').getAttribute('data-href')
  check('the app gets the same space, as a nook:// link', href === `nook://open/${tail}`, href)
  await bob.click('button:has-text("Continue in the browser")')
  check('Continue in the browser opens the space here', await bob.waitForSelector('.space-name', { timeout: 15_000 }).then(() => true, () => false))
  await bob.goto('about:blank')
  await bob.goto(link)
  check('without Remember, the next link asks again', await titled(bob, 'Open this space in the app?'))

  const carol = await browser.newPage()
  await carol.goto(link)
  await titled(carol, 'Open this space in the app?')
  await carol.check('.open-in-remember input')
  await carol.click('button:has-text("Continue in the browser")')
  await carol.waitForSelector('.space-name', { timeout: 15_000 })
  await carol.goto('about:blank')
  await carol.goto(link)
  await carol.waitForSelector('.space-name', { timeout: 15_000 })
  check('Remember with the browser: the next link opens here, with no question', !(await carol.locator('.open-in-app').count()))

  const dave = await browser.newPage()
  await dave.goto(link)
  await titled(dave, 'Open this space in the app?')
  await dave.check('.open-in-remember input')
  await dave.click('button:has-text("Open in the Nook app")')
  check('Open in the app says it is opening, and keeps a way back', await titled(dave, 'Opening the Nook app'))
  await dave.goto('about:blank')
  await dave.goto(link)
  check('Remember with the app: the next link goes straight to the app', await titled(dave, 'Opening the Nook app'))
  check('with a way to be asked again', (await dave.locator('button:has-text("Ask me each time")').count()) === 1)
  await dave.click('button:has-text("Continue in the browser")')
  check('and the browser is still a click away', await dave.waitForSelector('.space-name', { timeout: 15_000 }).then(() => true, () => false))
} catch (err) {
  stoppedEarly(err)
} finally {
  await browser.close()
}

finish()
