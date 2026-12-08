import { mkdirSync } from 'node:fs'
import { setTimeout as wait } from 'node:timers/promises'
import { chromium } from 'playwright-core'

// Screenshots go here. It is not in git, so a fresh checkout has to make it.
mkdirSync(new URL('../test-output/', import.meta.url), { recursive: true })

export const APP_URL = process.env.APP_URL ?? 'http://localhost:5173/'
export const CHROME = process.env.CHROME_PATH ?? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'
export const HEADLESS = process.env.HEADED !== '1'

export const FAKE_MEDIA = ['--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream']
// A fake speaker for every check: a real one that is busy or gone, or none at all on a CI
// machine, stops every AudioContext and every video with sound.
const FAKE_SPEAKER = '--disable-audio-output'
export const AUTOPLAY = '--autoplay-policy=no-user-gesture-required'

export { wait }

export async function poll(work, ms, every = 250) {
  const end = Date.now() + ms
  let last = null
  while (Date.now() < end) {
    last = await work()
    if (last) return last
    await wait(every)
  }
  return last
}

const results = []

export function check(name, ok, detail = '') {
  results.push({ name, ok: Boolean(ok) })
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? `  (${detail})` : ''}`)
}

export function stoppedEarly(err) {
  console.error('\nThe run stopped early:', err?.stack ?? err)
  process.exitCode = 1
}

export function finish() {
  const failed = results.filter((r) => !r.ok).length
  console.log(`\n${results.length - failed}/${results.length} passed`)
  process.exit(failed || process.exitCode ? 1 : 0)
}

/** Types an answer into Nook's own question box, which stands in for window.prompt. */
export async function answer(page, text) {
  const box = page.locator('.ask-modal .ask-input')
  await box.waitFor({ timeout: 10_000 })
  await box.fill(text)
  await box.press('Enter')
}

export async function launch({ args = [], named = true, askToOpen = false, ...options } = {}) {
  const browser = await chromium.launch({ executablePath: CHROME, headless: HEADLESS, args: [...args, FAKE_SPEAKER], ...options })
  silenceEveryone(browser)
  if (!askToOpen) openLinksHere(browser)
  return named ? nameEveryone(browser) : browser
}

/**
 * No check ever speaks. Text to speech goes through the computer's own voice, not the browser's
 * sound, so the fake speaker does not stop it: every page gets a speechSynthesis that says nothing.
 */
export function silenceEveryone(browser) {
  const newContext = browser.newContext.bind(browser)
  browser.newContext = async (...args) => {
    const context = await newContext(...args)
    await context.addInitScript(() => {
      const quiet = { speak: () => undefined, cancel: () => undefined, pause: () => undefined, resume: () => undefined, getVoices: () => [] }
      try {
        Object.defineProperty(window, 'speechSynthesis', { value: quiet, configurable: false })
      } catch {
        /* already quiet */
      }
    })
    return context
  }
  browser.newPage = async (...args) => (await browser.newContext(...args)).newPage()
  return browser
}

/**
 * A space link opened in a browser on a computer first offers the desktop app. Every check opens
 * links in the browser, as if it had chosen that and asked to keep the choice.
 */
export function openLinksHere(browser) {
  const newContext = browser.newContext.bind(browser)
  browser.newContext = async (...args) => {
    const context = await newContext(...args)
    await context.addInitScript(() => {
      if (!localStorage.getItem('nook.open-in.v1')) localStorage.setItem('nook.open-in.v1', 'browser')
    })
    return context
  }
  browser.newPage = async (...args) => (await browser.newContext(...args)).newPage()
  return browser
}

export function nameEveryone(browser) {
  const newContext = browser.newContext.bind(browser)
  browser.newContext = async (...args) => {
    const context = await newContext(...args)
    await context.addInitScript((name) => {
      if (!localStorage.getItem('nook.name.v1')) localStorage.setItem('nook.name.v1', name)
      // What's new would stand over every check: a named browser has seen it all.
      if (!localStorage.getItem('nook.changelog-seen.v1')) localStorage.setItem('nook.changelog-seen.v1', '9999-12-31')
    }, `Tester ${Math.random().toString(36).slice(2, 6)}`)
    return context
  }
  browser.newPage = async (...args) => (await browser.newContext(...args)).newPage()
  return browser
}

/** Home is up, with a server to make a space on. */
export const HOME = 'button.new-space'

/** Makes a space with the steps New space opens: a starting point, then its name and password. */
export async function makeSpace(page, name, { password = '', template = 'Start from scratch' } = {}) {
  await page.click(HOME)
  await page.click(`.space-flow .welcome-option:has-text("${template}")`)
  await page.fill('.space-flow input[aria-label="Space name"]', name)
  if (password) {
    await page.click('.space-flow button:has-text("Add a password")')
    await page.fill('.space-flow input[aria-label="Space password"]', password)
  }
  await page.click('.space-flow button:has-text("Make the space")')
}

/** Opens Edit channel from a channel's menu, on the tab `tab` (overview, access or delete). */
export async function editChannel(page, row, tab = 'overview') {
  await page.click(row, { button: 'right' })
  await page.click('.menu-item:has-text("Edit channel")')
  await page.click(`.settings-tab[data-tab="${tab}"]`)
}

/** Closes a settings page. */
export async function closeSettings(page) {
  await page.click('button[aria-label="Close settings"]:visible')
}

export async function hostAndShare(host) {
  await makeSpace(host, 'shared')
  await host.click('.voice-channel .rail-item:has-text("lounge")', { timeout: 15_000 })
  await host.waitForSelector('.voice-bar:not(.hidden)', { timeout: 15_000 })
  await host.click('button[aria-label="Share screen"]')
  await host.click('.space-title-button')
  await host.click('.menu-item:has-text("Invite")')
  const box = host.locator('.share-code')
  await box.waitFor({ timeout: 15_000 })
  const link = await box.getAttribute('data-link')
  await host.keyboard.press('Escape')
  return link
}

export async function joinAndWatch(viewer, link, timeoutMs = 30_000) {
  await viewer.goto(link, { waitUntil: 'domcontentloaded' })
  await viewer.waitForSelector('.stream-tab[data-watch="peer"]', { timeout: timeoutMs })
  await viewer.click('.stream-tab[data-watch="peer"]')
}

/** Opens your own settings on one tab: profile, voice, notifications, reactions, devices or servers. */
export async function openSettingsTab(page, tab) {
  await page.evaluate(() => document.querySelector('button[aria-label="Settings"]').click())
  await page.click(`.settings-tab[data-tab="${tab}"]`)
}

/** Opens the space settings from the space menu, on one tab if one is named. */
export async function openSpaceSettings(page, tab = '') {
  await page.click('.space-title-button')
  await page.click('.menu-item:has-text("Space settings")')
  if (tab) await page.click(`.settings-tab[data-tab="${tab}"]`)
}
