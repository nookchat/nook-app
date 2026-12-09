/**
 * The loading screen in index.html: the ghost, the wordmark, a bar and a line of words.
 * The start moves the bar through its real steps and takes the screen away when the first
 * screen has what it needs. An update brings the same screen back before its reload, so the
 * reload goes from one loading screen to the other with no flash.
 */

const UPDATING_KEY = 'nook.updating.v1'
/** However the start goes, the screen is gone by then. */
const MOST_MS = 12_000
const FADE_MS = 280
/** The full bar shows this long before the screen goes. */
const FULL_MS = 220

const drawn = document.getElementById('boot')
/** A copy, for an update to show again once the first one has gone. */
const template = drawn?.cloneNode(true) as HTMLElement | undefined
/**
 * The page about Nook that the build drew into index.html. For somebody not signed in it shows in
 * place of this screen (public/boot-landing.js), so the screen goes now, and the app puts the live
 * page in its place. For anybody else it is not wanted, and goes.
 */
const landing = document.querySelector('.nook-prerender')
const landingFirst = !!landing && document.documentElement.classList.contains('nook-landing-first')
if (landing && !landingFirst) {
  landing.remove()
  // Its stylesheet goes too, so its rules cost the app nothing. The welcome brings it back if it is wanted.
  document.querySelector('link[rel="stylesheet"][data-nook-landing]')?.remove()
}
if (landingFirst) drawn?.remove()
const first = landingFirst ? null : drawn
let screen: HTMLElement | null = first
let reached = 0
let saying = ''
/** An update reloads from this screen: the start must not take it away first. */
let reloading = false
/** What the screen waits for before it goes, such as a look for a new version. */
let held: Promise<unknown> = Promise.resolve()

function readUpdating(): boolean {
  try {
    const at = Number(sessionStorage.getItem(UPDATING_KEY) || localStorage.getItem(UPDATING_KEY))
    return !!at && Date.now() - at < 120_000
  } catch {
    return false
  }
}

/** A reload into an update keeps saying so, whatever the steps are. */
let updating = readUpdating()

function say(words: string): void {
  const line = screen?.querySelector<HTMLElement>('.boot-say')
  if (!line || words === saying) return
  saying = words
  line.classList.add('swap')
  window.setTimeout(() => {
    line.textContent = words
    line.classList.remove('swap')
  }, 180)
}

/** The bar to `percent`, never back, and what is happening now. */
export function bootStep(percent: number, words?: string): void {
  if (!screen) return
  reached = Math.max(reached, Math.min(100, percent))
  const fill = screen.querySelector<HTMLElement>('.boot-fill')
  if (fill) {
    fill.classList.remove('creep')
    fill.style.width = `${reached}%`
  }
  if (words && !updating) say(words)
}

/** The screen stays until `until` settles, or until the start's longest wait is up. */
export function holdBoot(until: Promise<unknown>): void {
  held = Promise.all([held, until.catch(() => undefined)])
}

/** Full, then gone, once what holds it has settled. */
export function bootDone(): void {
  const waitFor = held
  void waitFor.then(() => {
    // Held again meanwhile: wait for that too.
    if (held === waitFor) takeAway()
    else bootDone()
  })
}

function takeAway(): void {
  const going = screen
  if (!going || reloading) return
  screen = null
  try {
    sessionStorage.removeItem(UPDATING_KEY)
    localStorage.removeItem(UPDATING_KEY)
  } catch {
    /* storage blocked */
  }
  const fill = going.querySelector<HTMLElement>('.boot-fill')
  if (fill) {
    fill.classList.remove('creep')
    fill.style.width = '100%'
  }
  window.setTimeout(() => {
    going.classList.add('gone')
    window.setTimeout(() => going.remove(), FADE_MS)
  }, FULL_MS)
}

/**
 * The loading screen again, for an update about to reload or restart. The bar creeps on
 * while it waits; the reload lands on the same screen in the new version.
 */
export function showBoot(words: string, restart = false): void {
  try {
    ;(restart ? localStorage : sessionStorage).setItem(UPDATING_KEY, String(Date.now()))
  } catch {
    /* storage blocked: the new version says Loading */
  }
  reloading = true
  // Still on screen from the start: it stays, and says what happens now.
  if (screen) {
    updating = true
    saying = ''
    say(words)
    return
  }
  if (!template || document.getElementById('boot')) return
  const again = template.cloneNode(true) as HTMLElement
  again.querySelector('.boot-say')!.textContent = words
  document.body.append(again)
  screen = again
  saying = words
  reached = 0
  for (const [at, percent] of [[60, 35], [700, 60], [2000, 80]]) window.setTimeout(() => bootStep(percent), at)
}

if (first) window.setTimeout(takeAway, MOST_MS)
