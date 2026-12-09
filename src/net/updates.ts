import { holdBoot, showBoot } from '../ui/boot'
import { h } from '../ui/dom'
import { ghost } from '../ui/ghost'

/** How often an open tab asks whether there is a new version. */
const CHECK_MS = 10 * 60 * 1000

/** How long Update now asks the server whether there is something newer still. */
const ASK_NEWER_MS = 1500
/** How long Update now waits for that newer one to download, before it takes the one that is in. */
const NEWER_FETCH_MS = 4000
/** How long a swap may take before the page reloads by itself. */
const SWAP_WAIT_MS = 8000
/** How long the desktop app may take to restart into its update before the page gives up on it. */
const RESTART_WAIT_MS = 20_000

export interface UpdateHooks {
  /** Nothing a reload would lose: no call, no share, nothing half written. */
  idle: () => boolean
  /** Nobody signed in here yet: an update goes in with no offer, as the page is newest by itself. */
  signedOut: () => boolean
  /** Just before the reload: leaves every call, since a reload is a leave. */
  beforeReload: () => Promise<void>
}

let hooks: UpdateHooks = { idle: () => false, signedOut: () => false, beforeReload: async () => undefined }
/** Offers a worker that has its files. Set once the service worker is ready. `asked` is a check from About. */
let offerWorker: ((worker: ServiceWorker, asked?: boolean) => void) | null = null
/**
 * I’ll do it later puts an update away until the next start, which takes it in anyway: the web one when
 * the last window goes, the desktop one on quit. Nothing asks again in between.
 */
let snoozed = false
/** How long a web update waits for a desktop one that is downloading, to go in one restart. */
const DESKTOP_WAIT_MS = 15 * 60 * 1000
/**
 * In the desktop app, a newer desktop app goes first: its offer stands in for the web
 * one, and taking it takes the new web version too, so there is one restart, not two.
 */
let desktopFirst: (() => void) | null = null
/** A new web version that has all its files, and the Update that reloads into it. */
let webWaiting: { worker: ServiceWorker; update: () => Promise<void> } | null = null
/** How long a quiet swap waits for the new worker to take charge, before the restart. */
const QUIET_SWAP_MS = 3000
/**
 * Just after the page opens, a new version goes in by itself: the start looks for one, and
 * one that comes this soon loads with no question, if nothing would be lost.
 */
const START_MS = 30_000
/** How long the loading screen waits to hear whether there is a new version. */
const START_LOOK_MS = 3000
/** How long the loading screen waits for a new version to download, before the old one shows. */
const START_FETCH_MS = 8000

/** Still the start, when a new version goes in by itself. The time since the page began to load. */
function starting(): boolean {
  return performance.now() < START_MS
}

/** The new version the start found. It loads by itself whenever its download ends. */
let foundAtStart: ServiceWorker | null = null

const wait = (ms: number): Promise<void> => new Promise((done) => window.setTimeout(done, ms))

/**
 * A new version downloads in the background, as a new service worker. When it
 * has all of its files, this offers it; Update swaps to it and reloads.
 */
export function watchForUpdates(given: UpdateHooks): void {
  hooks = given
  if (!('serviceWorker' in navigator) || !window.isSecureContext) return
  let asked = false
  let offered: ServiceWorker | null = null

  // The first worker also takes over the page, so only a swap that was asked for reloads.
  navigator.serviceWorker.addEventListener('controllerchange', () => {
    if (asked) window.location.reload()
    else sayWhoIsHere()
  })

  void navigator.serviceWorker.ready.then((reg) => {
    sayWhoIsHere()
    const offer = (worker: ServiceWorker, askedFor = false): void => void offerNow(worker, askedFor)
    const offerNow = async (worker: ServiceWorker, askedFor: boolean): Promise<void> => {
      // With no worker in charge, this is the first visit: nothing is old yet.
      if (!navigator.serviceWorker.controller) return
      if (offered === worker && document.querySelector('.update-pop')) return
      if (offered === worker && snoozed && !askedFor) return
      offered = worker
      // This page came from the network, and is that version already: it takes charge with no reload.
      if (await keepsThisPage(worker)) {
        webWaiting = null
        worker.postMessage({ type: 'nook-update' })
        return
      }
      const update = async (): Promise<void> => {
        asked = true
        // The loading screen from here on, so the reload goes from one to the other with no flash.
        document.querySelector('.update-pop')?.remove()
        showBoot('Updating Nook')
        await swapToNewest(reg)
      }
      webWaiting = { worker, update }
      // Found as Nook opened, and nothing would be lost: the new version loads now, with no question.
      if ((starting() || worker === foundAtStart) && hooks.idle()) {
        void update()
        return
      }
      // Somebody not signed in is never asked: the page out of sight, or the next start, takes it in.
      if (hooks.signedOut()) {
        if (document.hidden && hooks.idle()) void update()
        return
      }
      // In the desktop app, a desktop update on its way goes first, and takes this one with it.
      if (!desktopFirst && (await desktopComing())) {
        window.setTimeout(() => {
          if (!desktopFirst && webWaiting?.worker === worker) void offerNow(worker, true)
        }, DESKTOP_WAIT_MS)
        return
      }
      if (desktopFirst) {
        // Said again, so its words say the new web version comes with it.
        if ((!snoozed || askedFor) && !document.querySelector('.update-pop button:disabled')) desktopFirst()
        return
      }
      // Nobody is looking and nothing would be lost: update now, with no question. The same screen comes back.
      if (document.hidden && hooks.idle()) {
        void update()
        return
      }
      if (snoozed && !askedFor) return
      // In a call, Update now leaves it: the new version starts out of voice.
      showOffer({ title: 'A new version of Nook is ready', button: 'Update now', busy: 'Updating…' }, update)
    }

    offerWorker = offer
    const watch = (worker: ServiceWorker | null): void => {
      // A slow download that began at the start still loads by itself when it is in.
      if (worker && starting()) foundAtStart = worker
      worker?.addEventListener('statechange', () => {
        if (worker.state === 'installed') offer(worker)
      })
    }
    if (reg.waiting) offer(reg.waiting)
    // The browser may have found it already, as the page loaded.
    watch(reg.installing)
    reg.addEventListener('updatefound', () => watch(reg.installing))
    // The start looks too, and the loading screen waits a moment for it, so an old version never shows.
    // After the watches: a new version that comes in is offered, and so loads, before the screen can go.
    if (navigator.serviceWorker.controller && starting()) holdBoot(lookAtStart(reg))
    const check = (): void => {
      if (reg.waiting) offer(reg.waiting)
      void reg.update().catch(() => undefined)
    }
    window.setInterval(check, CHECK_MS)
    document.addEventListener('visibilitychange', () => {
      if (document.visibilityState === 'visible') {
        check()
        return
      }
      // Put in the background with an update waiting: take it now, if nothing would be lost.
      if (webWaiting && !desktopFirst && !asked && hooks.idle()) {
        document.querySelector('.update-pop')?.remove()
        void webWaiting.update()
      }
    })
  })
}

/**
 * Tells the service worker whether anybody is signed in here. Somebody not signed in gets the newest
 * page from the network, as they see the page about Nook; anybody else gets the kept one at once.
 */
export function sayWhoIsHere(): void {
  if (!('serviceWorker' in navigator)) return
  navigator.serviceWorker.controller?.postMessage({ type: 'nook-signed-out', value: hooks.signedOut() })
}

/** Whether a worker keeps this page's own script: then this page is its version already. */
function keepsThisPage(worker: ServiceWorker): Promise<boolean> {
  const script = document.querySelector<HTMLScriptElement>('script[type="module"][src]')
  if (!script) return Promise.resolve(false)
  return new Promise((done) => {
    const channel = new MessageChannel()
    // A version from before it could answer says nothing.
    const timer = window.setTimeout(() => done(false), 1000)
    channel.port1.onmessage = (ev: MessageEvent) => {
      window.clearTimeout(timer)
      done(ev.data === true)
    }
    worker.postMessage({ type: 'nook-keeps', href: script.src }, [channel.port2])
  })
}

export type WebCheck = 'newest' | 'ready' | 'unsupported' | 'failed'

/** Check for updates, from the About page. A new version is offered as usual. */
export async function checkForUpdate(): Promise<WebCheck> {
  if (!('serviceWorker' in navigator) || !window.isSecureContext) return 'unsupported'
  const reg = await navigator.serviceWorker.getRegistration()
  if (!reg) return 'unsupported'
  try {
    await reg.update()
  } catch {
    return 'failed'
  }
  if (reg.installing) await settled(reg.installing)
  if (!reg.waiting || !navigator.serviceWorker.controller) return 'newest'
  document.querySelector('.update-pop')?.remove()
  offerWorker?.(reg.waiting, true)
  return 'ready'
}

/**
 * Update goes in at once: the new version downloaded in the background before it was offered.
 * It asks the server a moment for anything newer still, and takes that if it comes in quickly.
 */
async function swapToNewest(reg: ServiceWorkerRegistration): Promise<void> {
  await Promise.race([reg.update().catch(() => undefined), wait(ASK_NEWER_MS)])
  const coming = reg.installing
  if (coming) await Promise.race([settled(coming), wait(NEWER_FETCH_MS)])
  const newest = reg.waiting
  await hooks.beforeReload()
  // If nothing waits, another tab swapped already, and a reload picks the new version up.
  if (!newest) {
    window.location.reload()
    return
  }
  newest.postMessage({ type: 'nook-update' })
  // The swap reloads the page. Should the browser never say it swapped, reload anyway.
  window.setTimeout(() => window.location.reload(), SWAP_WAIT_MS)
}

/**
 * Asks the server for a new version as the page opens, and waits a moment for it to download.
 * When it has, the offer loads it at once. A slower one shows the old version first, and loads when it has.
 */
async function lookAtStart(reg: ServiceWorkerRegistration): Promise<void> {
  if (reg.waiting) return
  // Chrome answers update() only once the new version has downloaded, so its start is heard as it is found.
  const coming = await new Promise<ServiceWorker | null>((done) => {
    if (reg.installing) return done(reg.installing)
    reg.addEventListener('updatefound', () => done(reg.installing), { once: true })
    reg.update().then(
      () => done(reg.installing),
      () => done(null),
    )
    window.setTimeout(() => done(null), START_LOOK_MS)
  })
  if (coming) await Promise.race([settled(coming), wait(START_FETCH_MS)])
}

/** Waits until a worker has its files, or has given up. */
function settled(worker: ServiceWorker): Promise<void> {
  return new Promise((done) => {
    const look = (): void => {
      if (worker.state !== 'installing') {
        worker.removeEventListener('statechange', look)
        done()
      }
    }
    worker.addEventListener('statechange', look)
    look()
  })
}

const RELEASES = 'https://github.com/nookchat/nook-app/releases/latest'
/** When an old desktop app was last offered the download: once a day is enough. */
const OLD_SHELL_KEY = 'nook.desktop-offer.v1'
const OLD_SHELL_EVERY_MS = 24 * 60 * 60 * 1000

function offeredLately(): boolean {
  try {
    const at = Number(localStorage.getItem(OLD_SHELL_KEY))
    if (Date.now() - at < OLD_SHELL_EVERY_MS) return true
    localStorage.setItem(OLD_SHELL_KEY, String(Date.now()))
  } catch {
    /* storage blocked: offer it */
  }
  return false
}

interface DesktopShell {
  onUpdate?: (fn: (offer: { version: string; ready: boolean }) => void) => () => void
  installUpdate?: () => void
  checkUpdate?: () => Promise<{ state: string; version?: string }>
}

/** Whether the desktop app has a newer version downloading, which will be offered once it is in. */
async function desktopComing(): Promise<boolean> {
  const shell = (window as Window & { nookDesktop?: DesktopShell }).nookDesktop
  if (!shell?.checkUpdate) return false
  const found = await Promise.race([
    shell.checkUpdate().catch(() => ({ state: 'failed' })),
    new Promise<{ state: string }>((done) => window.setTimeout(() => done({ state: 'failed' }), 15_000)),
  ])
  // Ready or out already: the shell has said so, and its offer stands in for this one.
  return found.state === 'downloading' || found.state === 'ready' || found.state === 'available'
}

/**
 * The desktop app updates itself from the GitHub releases, apart from the page.
 * On Windows and Linux it downloads the new version, and this offers a restart
 * into it. On macOS it can only say there is one, so this offers the download.
 * A desktop app from before it could update itself is offered the download.
 */
export function watchForDesktopUpdates(): void {
  const shell = (window as Window & { nookDesktop?: DesktopShell }).nookDesktop
  if (!shell) return
  if (!shell.onUpdate || !shell.installUpdate) {
    if (hooks.signedOut() || offeredLately()) return
    showOffer(
      // This one cannot update itself. The new one can, so this is the last download by hand.
      { title: 'A new Nook desktop app is out', button: 'Download', busy: 'Opening…' },
      async () => {
        window.open(RELEASES, '_blank', 'noopener')
        document.querySelector('.update-pop')?.remove()
      },
    )
    return
  }
  const install = shell.installUpdate
  shell.onUpdate(({ version, ready }) => {
    // A waiting web version comes with it, so there is one restart, back on this screen.
    desktopFirst = () => {
      showOffer(
        ready
          ? { title: `Nook ${version} is ready`, button: 'Update now', busy: 'Restarting…' }
          : { title: `Nook ${version} is out`, button: 'Download', busy: 'Opening…' },
        async () => {
          if (ready) {
            // Out of the call first, and the new worker takes charge, so the restarted app
            // opens on the new web version, on the same screen.
            showBoot(`Restarting into Nook ${version}`, true)
            await hooks.beforeReload()
            await takeWebQuietly()
            install()
            // Still here: the restart did not happen. A reload takes the loading screen away, on the
            // new web version, and the shell offers the download if its own update failed.
            window.setTimeout(() => window.location.reload(), RESTART_WAIT_MS)
            return
          }
          install()
          document.querySelector('.update-pop')?.remove()
          // The app keeps running while the download does, so the page reloads into the new web version now.
          await webWaiting?.update()
        },
      )
    }
    // I’ll do it later means this start: it goes in on quit anyway. Nobody signed in is not asked either.
    if (!snoozed && !hooks.signedOut()) desktopFirst()
  })
}

/** Puts the waiting web version in charge with no reload: the restart that follows loads it. */
async function takeWebQuietly(): Promise<void> {
  const worker = webWaiting?.worker
  if (!worker || !('serviceWorker' in navigator)) return
  const inCharge = new Promise<void>((done) => {
    navigator.serviceWorker.addEventListener('controllerchange', () => done(), { once: true })
    window.setTimeout(done, QUIET_SWAP_MS)
  })
  worker.postMessage({ type: 'nook-update' })
  await inCharge
}

interface OfferWords {
  title: string
  button: string
  /** On the button once it is pressed. */
  busy: string
}

/** The popup that offers the new version. I’ll do it later puts it away until the next start. */
function showOffer(words: OfferWords, update: () => Promise<void>): void {
  document.querySelector('.update-pop')?.remove()
  const now = h('button', { class: 'primary', text: words.button })
  const pop = h('div', { class: 'update-pop', role: 'alertdialog', ariaLabel: words.title }, [
    h('span', { class: 'update-icon' }, [ghost({ entrance: 'peek', size: 34 })]),
    h('div', { class: 'update-words' }, [
      h('strong', { text: words.title }),
      h('div', { class: 'row wrap update-actions' }, [
        h('button', {
          class: 'ghost',
          text: 'I’ll do it later',
          on: {
            click: () => {
              snoozed = true
              pop.remove()
            },
          },
        }),
        now,
      ]),
    ]),
  ])
  now.addEventListener('click', () => {
    now.disabled = true
    now.textContent = words.busy
    void update()
  })
  document.body.append(pop)
}
