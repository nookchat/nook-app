import { Capacitor } from '@capacitor/core'
import { h } from './dom'
import { lockup } from './ghost'
import { icon } from './icons'
import { bootDone } from './boot'
import { desktopOs, RELEASES } from './desktop-offer'

/** 'app' or 'browser', when somebody chose Remember my choice. */
export const OPEN_CHOICE_KEY = 'nook.open-in.v1'

type Choice = 'app' | 'browser'

function remembered(): Choice | null {
  try {
    const v = localStorage.getItem(OPEN_CHOICE_KEY)
    return v === 'app' || v === 'browser' ? v : null
  } catch {
    return null
  }
}

function remember(choice: Choice | null): void {
  try {
    if (choice) localStorage.setItem(OPEN_CHOICE_KEY, choice)
    else localStorage.removeItem(OPEN_CHOICE_KEY)
  } catch {}
}

/** The same link for the desktop app, which reads only what comes after the #. */
export function appLinkFor(hash: string): string {
  return `nook://open/${hash.startsWith('#') ? hash : `#${hash}`}`
}

/** A browser on a computer: the desktop app could open the link instead. Not the app itself, and not a phone. */
function couldUseApp(): boolean {
  if ((window as Window & { nookDesktop?: unknown }).nookDesktop) return false
  if (Capacitor.isNativePlatform()) return false
  return desktopOs() !== null
}

/**
 * A space link opened in a browser on a computer: offers the desktop app first, as Zoom and Discord
 * do. Resolves when the space is to open here in the browser. A link the app opened leaves this
 * page waiting, with the way back to the browser still there.
 */
export async function offerApp(mount: HTMLElement): Promise<void> {
  if (!couldUseApp() || remembered() === 'browser') return
  const link = appLinkFor(window.location.hash)
  const os = desktopOs()
  bootDone()

  return new Promise<void>((done) => {
    const card = h('div', { class: 'welcome-card open-in-app' })
    mount.replaceChildren(h('main', { class: 'welcome' }, [card]))

    const download = (): HTMLElement => {
      const a = h('a', { text: os ? `Download Nook for ${os}` : 'Download Nook' })
      a.href = RELEASES
      a.target = '_blank'
      a.rel = 'noopener noreferrer'
      return h('p', { class: 'tiny faint welcome-agree' }, ['No app yet? ', a])
    }
    const inBrowser = (keep: () => boolean): HTMLButtonElement =>
      h('button', {
        class: 'secondary big welcome-go',
        text: 'Continue in the browser',
        on: {
          click: () => {
            if (keep()) remember('browser')
            done()
          },
        },
      })

    const ask = (): void => {
      const keep = h('input', { type: 'checkbox' })
      const open = h(
        'button',
        {
          class: 'primary accent big welcome-go',
          data: { href: link },
          on: {
            click: () => {
              if (keep.checked) remember('app')
              opening()
            },
          },
        },
        [icon('monitor', 18), 'Open in the Nook app'],
      )
      card.replaceChildren(
        h('div', { class: 'welcome-brand' }, [lockup(44)]),
        h('h1', { class: 'welcome-title', text: 'Open this space in the app?' }),
        h('p', {
          class: 'welcome-text',
          text: 'The Nook app opens it in its own window. You can also use Nook here in the browser.',
        }),
        open,
        inBrowser(() => keep.checked),
        h('label', { class: 'row open-in-remember' }, [keep, h('span', { text: 'Remember my choice' })]),
        download(),
      )
    }

    const opening = (): void => {
      window.location.href = link
      const again = h('button', {
        class: 'primary accent big welcome-go',
        text: 'Try again',
        data: { href: link },
        on: { click: () => (window.location.href = link) },
      })
      const chosen = remembered() === 'app'
      const reset = h('button', {
        class: 'ghost welcome-link',
        text: 'Ask me each time',
        on: {
          click: () => {
            remember(null)
            ask()
          },
        },
      })
      card.replaceChildren(
        h('div', { class: 'welcome-brand' }, [lockup(44)]),
        h('h1', { class: 'welcome-title', text: 'Opening the Nook app' }),
        h('p', {
          class: 'welcome-text',
          text: 'Your browser may ask if it can open Nook. Nothing happened? You may not have the app yet.',
        }),
        again,
        inBrowser(() => false),
        ...(chosen ? [reset] : []),
        download(),
      )
    }

    if (remembered() === 'app') opening()
    else ask()
  })
}
