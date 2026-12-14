import { APP_URL, check, finish, launch, makeSpace, poll, stoppedEarly, wait } from './harness.mjs'

// What you wrote is never lost from your own device: not once somebody wrote after it, and not when
// the app closes before it went out.
const browser = await launch()
const BOX = '[aria-label="Write a message"]'
const texts = (page) => page.$$eval('.chat-line .chat-text', (els) => els.map((e) => e.textContent ?? ''))
const shows = (page, words, ms = 15_000) => poll(async () => (await texts(page)).includes(words), ms)
const synced = (page) => poll(() => page.evaluate(() => !!document.querySelector('.chat-line') && !document.querySelector('.space-grid.syncing')), 15_000)
// The copy is written a moment after the lines come.
const COPY_MS = 2500

async function person(name) {
  const page = await (await browser.newContext()).newPage()
  await page.goto(APP_URL)
  await page.evaluate((n) => localStorage.setItem('nook.name.v1', n), name)
  await page.reload()
  return page
}
async function say(page, words) {
  await page.click(BOX)
  await page.keyboard.type(words)
  await page.keyboard.press('Enter')
}

try {
  const alice = await person('Alice')
  await makeSpace(alice, 'Own lines')
  await alice.waitForSelector(BOX)
  const bob = await person('Bob')
  await bob.goto(alice.url())
  await bob.waitForSelector(BOX)

  await say(alice, 'mine first')
  await shows(bob, 'mine first')
  await say(bob, 'his after')
  await shows(alice, 'his after')
  await wait(COPY_MS)
  for (const time of ['first', 'second', 'third']) {
    await alice.reload()
    await alice.waitForSelector(BOX)
    await shows(alice, 'his after')
    await synced(alice)
    await wait(COPY_MS)
    check(`after the ${time} start again, what I wrote before somebody else is there`, (await texts(alice)).filter((t) => t === 'mine first').length === 1, JSON.stringify(await texts(alice)))
  }

  // The network goes, something is written, and the app closes before it is back.
  let cut = false
  await alice.routeWebSocket(/.*/, (ws) => {
    const server = ws.connectToServer()
    ws.onMessage((m) => cut || server.send(m))
    server.onMessage((m) => cut || ws.send(m))
  })
  await alice.reload()
  await alice.waitForSelector(BOX)
  await shows(alice, 'his after')
  await synced(alice)
  cut = true
  await say(alice, 'said in a tunnel')
  await shows(alice, 'said in a tunnel')
  await wait(1000)
  check('it did not reach anybody yet', !(await texts(bob)).includes('said in a tunnel'))
  cut = false
  await alice.reload()
  check('after a start with the network back, it goes out', await shows(bob, 'said in a tunnel'))
  await alice.waitForSelector(BOX)
  await synced(alice)
  await wait(COPY_MS)
  check('once', (await texts(bob)).filter((t) => t === 'said in a tunnel').length === 1 && (await texts(alice)).filter((t) => t === 'said in a tunnel').length === 1)
} catch (err) {
  stoppedEarly(err)
} finally {
  await browser.close()
  finish()
}
