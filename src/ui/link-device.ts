import { confirmDanger } from './ask'
import { h, copyText } from './dom'
import { ghost } from './ghost'
import { icon } from './icons'
import { qrSvg } from './qr'
import { toast } from './toast'
import { serverTag } from '../backend'
import {
  adoptBundle,
  backupFile,
  linkInAddress,
  offerLink,
  openBackup,
  openOffer,
  readBackup,
  readOffer,
  sayLinked,
  watchLink,
  type Bundle,
  type LinkState,
  type Offer,
} from '../net/link'
import { shareBase } from '../room'
import { saveFile } from '../net/files'
import { loadIdentity, nameChosen, secretForLinking } from '../store/identity'
import { leaveAccount } from './log-out'
import { markSeen } from './whats-new'
import { knownServers, newSpaceServer } from '../store/server-spaces'

/** The new device takes the account within a second or two of it being left. */
const SLOW_MS = 15_000

export function dialog(title: string, body: HTMLElement[], onClose?: () => void): () => void {
  const previous = document.activeElement as HTMLElement | null
  const close = (): void => {
    scrim.remove()
    window.removeEventListener('keydown', onKey, true)
    onClose?.()
    previous?.focus?.()
  }
  const closeButton = h('button', { class: 'ghost', ariaLabel: 'Close', title: 'Close', on: { click: () => close() } }, [
    icon('close', 14),
  ])

  const box = h('div', { class: 'modal', role: 'dialog', ariaLabel: title }, [
    h('div', { class: 'row spread' }, [h('span', { class: 'eyebrow', text: title }), closeButton]),
    ...body,
  ])
  const scrim = h('div', { class: 'scrim', on: { click: (ev) => ev.target === scrim && close() } }, [box])

  const onKey = (ev: KeyboardEvent): void => {
    if (ev.key === 'Escape') {
      close()
      return
    }
    if (ev.key !== 'Tab') return
    const stops = [...box.querySelectorAll<HTMLElement>('button, input, [tabindex="0"], a[href]')]
    if (stops.length === 0) return
    const first = stops[0]
    const last = stops[stops.length - 1]
    const on = document.activeElement
    if (ev.shiftKey && (on === first || !box.contains(on))) {
      last.focus()
      ev.preventDefault()
    } else if (!ev.shiftKey && on === last) {
      first.focus()
      ev.preventDefault()
    }
  }

  document.body.append(scrim)
  window.addEventListener('keydown', onKey, true)
  closeButton.focus()
  return close
}

/**
 * Makes this device the account in a bundle, then starts again. A device that is somebody else
 * leaves that account first: their picture, settings and recovery key are not the next one's.
 */
export async function become(bundle: Bundle): Promise<string> {
  if (!/^[0-9a-f]{64}$/.test(bundle.k)) throw new Error('That holds no account this app can use.')
  if (nameChosen() && bundle.k !== secretForLinking()) await leaveAccount()
  const name = adoptBundle(bundle)
  // Nobody was "last here" on a device that has only just become them.
  markSeen()
  restart()
  return name
}

function restart(): void {
  window.setTimeout(() => window.location.replace(`${window.location.origin}${window.location.pathname}`), 900)
}

/** The site to open on the other device: the home site, or this copy of Nook. */
export const here = (): string => new URL(shareBase()).host

export function readout(label: string, value: string, extra: string): HTMLElement {
  return h('div', { class: 'link-readout' }, [
    h('span', { class: 'eyebrow', text: label }),
    h('div', { class: `share-code ${extra}`, text: value }),
  ])
}

/** What the code's dialog shows once the other device has it, or the code ran out. `opened`: the other device had it already. */
function linkNews(state: LinkState, opened: boolean, again: () => void, close: () => void): HTMLElement | null {
  if (state === 'opened') {
    return h('div', { class: 'link-news', role: 'status' }, [
      h('span', { class: 'link-news-ghost' }, [ghost({ mood: 'typing', size: 64 })]),
      h('h2', { class: 'link-news-title', text: 'Your other device has the code' }),
      h('p', { class: 'small faint', text: 'Waiting for it to say yes…' }),
    ])
  }
  if (state === 'linked') {
    const done = h('button', { class: 'primary big welcome-go', text: 'Done', on: { click: () => close() } })
    window.setTimeout(() => done.focus(), 0)
    return h('div', { class: 'link-news', role: 'status' }, [
      h('span', { class: 'link-news-ghost' }, [
        ghost({ mood: 'idle', entrance: 'peek', size: 64 }),
        h('span', { class: 'link-news-badge' }, [icon('check', 16)]),
      ]),
      h('h2', { class: 'link-news-title', text: 'Linked' }),
      h('p', { class: 'small faint', text: 'Your other device is you now, with your spaces and your messages.' }),
      done,
    ])
  }
  if (state === 'declined' || state === 'gone') {
    const make = h('button', { class: 'primary big welcome-go', text: 'Make a new code' })
    make.addEventListener('click', () => {
      close()
      again()
    })
    return h('div', { class: 'link-news', role: 'status' }, [
      h('span', { class: 'link-news-ghost' }, [ghost({ mood: 'still', size: 64 })]),
      h('h2', { class: 'link-news-title', text: state === 'declined' ? 'Not linked' : opened ? 'No word from the other device' : 'The code ran out' }),
      h('p', {
        class: 'small faint',
        text:
          state === 'declined'
            ? 'The other device kept its own account. The code is used up.'
            : opened
              ? 'It took the code, but never said how it went. If your spaces are there, you are done. If not, make a new code.'
              : 'A code works for ten minutes. Nobody used this one.',
      }),
      make,
    ])
  }
  return null
}

/** The box on the device that is signed in: the new device shows a code, and this is where it is typed. */
function typedCodeBox(sent: (offer: Offer) => void): HTMLElement {
  const code = h('input', { type: 'text', ariaLabel: 'The code the new device shows', placeholder: 'XXXX-XXXX-XXXX' })
  code.autocomplete = 'off'
  code.spellcheck = false
  code.setAttribute('autocapitalize', 'characters')
  const server = h('input', { type: 'text', ariaLabel: 'The server the new device shows', placeholder: 'For example, nook.example.org' })
  server.autocomplete = 'off'
  server.spellcheck = false
  server.value = serverTag(newSpaceServer() || knownServers()[0] || '')
  const serverField = h('label', { class: 'welcome-field hidden' }, [h('span', { class: 'eyebrow', text: 'Server' }), server])
  const other = h('button', { class: 'ghost small start', text: 'The new device shows another server' })
  other.addEventListener('click', () => {
    other.classList.add('hidden')
    serverField.classList.remove('hidden')
    server.focus()
  })
  const send = h('button', { class: 'primary', text: 'Link it' })
  send.disabled = true
  const shape = (): void => {
    const typed = code.value
    if (!/[#/=@.:]/.test(typed) && code.selectionStart === typed.length) {
      const bare = typed.toUpperCase().replace(/[^0-9A-Z]/g, '').slice(0, 12)
      const shaped = (bare.match(/.{1,4}/g) ?? []).join('-')
      if (shaped !== typed) code.value = shaped
    }
    send.disabled = !readOffer(code.value, server.value)
  }
  const run = async (): Promise<void> => {
    const asked = readOffer(code.value, server.value)
    if (!asked || send.disabled) return
    send.disabled = true
    try {
      sent(await offerLink(asked))
    } catch (err) {
      toast(err instanceof Error ? err.message : 'That did not work.', 'bad', 7000)
      shape()
    }
  }
  code.addEventListener('input', shape)
  server.addEventListener('input', shape)
  send.addEventListener('click', () => void run())
  for (const field of [code, server]) {
    field.addEventListener('keydown', (ev) => {
      if (ev.key === 'Enter') void run()
    })
  }
  return h('div', { class: 'stack tight' }, [
    h('label', { class: 'welcome-field' }, [h('span', { class: 'eyebrow', text: 'Code on the new device' }), code]),
    serverField,
    other,
    send,
  ])
}

export function showLinkCode(): void {
  const body = h('div', { class: 'link-offer' }, [h('div', { class: 'tiny faint', text: 'Making a link…' })])
  const left = h('div', { class: 'tiny faint' })
  let timer = 0
  let open = true
  let stopWatching = (): void => undefined
  let slow = 0
  const close = dialog('Link a device', [body, left], () => {
    open = false
    window.clearTimeout(slow)
    stopWatching()
    window.clearInterval(timer)
  })

  /** The other device says how it went, and this one shows it. Closed before then, a toast says. */
  const watch = (offer: Offer): void => {
    stopWatching()
    let opened = false
    stopWatching = watchLink(offer, (state) => {
      if (!open) return
      const news = linkNews(state, opened, showLinkCode, close)
      if (!news) return
      opened ||= state === 'opened'
      window.clearTimeout(slow)
      // The code is used: no time is left to count.
      window.clearInterval(timer)
      body.replaceChildren(news)
      left.textContent = ''
    })
  }
  const count = (offer: Offer): void => {
    window.clearInterval(timer)
    const tick = (): void => {
      const seconds = Math.max(0, Math.round((offer.until - Date.now()) / 1000))
      left.textContent = `It works once, for ${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')} more.`
      if (seconds > 0) return
      window.clearInterval(timer)
      stopWatching()
      left.textContent = ''
      const news = linkNews('gone', false, showLinkCode, close)
      if (news) body.replaceChildren(news)
    }
    tick()
    timer = window.setInterval(tick, 1000)
  }

  void offerLink().then(
    (offer) => {
      watch(offer)
      const frame = h('div', { class: 'qr-frame' })
      try {
        frame.append(qrSvg(offer.link, { pixels: 200 }))
      } catch {
        frame.append(h('div', { class: 'small', text: 'That link will not fit in a QR code.' }))
      }
      const copy = h('button', { class: 'ghost' }, [icon('link', 15), 'Copy link'])
      copy.addEventListener('click', async () => {
        const ok = await copyText(offer.link)
        toast(ok ? 'Link copied. Open it on the other device.' : 'Could not copy it.', ok ? 'info' : 'warn')
      })
      // On a phone or a Mac the link goes to the other device by AirDrop or a message, with no camera.
      const share = h('button', { class: 'primary' }, [icon('share', 15), 'Send the link'])
      share.addEventListener('click', () => {
        navigator.share({ title: 'Link my Nook account', text: 'Open this on the device to link. It works once.', url: offer.link }).catch(() => undefined)
      })
      const actions = [...(typeof navigator.share === 'function' ? [share] : []), copy]
      const code = readout('Code', offer.code, 'link-code')
      code.lastElementChild?.setAttribute('data-link', offer.link)
      code.lastElementChild?.setAttribute('data-server', offer.server)
      const other = h('button', { class: 'ghost small', text: 'The new device shows a code instead' })
      body.replaceChildren(
        h('p', { class: 'link-lead', text: 'Point the camera of the new device at this code.' }),
        frame,
        h('div', { class: 'row wrap center' }, actions),
        h('div', { class: 'link-or tiny faint', text: `or open ${here()} on it, choose “I have an account”, and type these` }),
        h('div', { class: 'link-pair' }, [code, readout('Server', serverTag(offer.server), 'link-server')]),
        other,
        h('div', { class: 'link-warn tiny' }, [
          icon('shield', 14),
          h('span', { text: 'Only use this on your own device. Whoever uses it becomes you.' }),
        ]),
      )
      const show = [...body.children]
      const back = h('button', { class: 'ghost small', text: 'Show a code here instead' })
      back.addEventListener('click', () => {
        left.classList.remove('hidden')
        body.replaceChildren(...show)
      })
      const type = [
        h('p', { class: 'link-lead', text: 'On the new device, choose “I have an account”, then have it show a code. Type that code here.' }),
        typedCodeBox((sentOffer) => {
          watch(sentOffer)
          count(sentOffer)
          left.classList.remove('hidden')
          body.replaceChildren(
            h('div', { class: 'link-news', role: 'status' }, [
              h('span', { class: 'link-news-ghost' }, [ghost({ mood: 'typing', size: 64 })]),
              h('h2', { class: 'link-news-title', text: 'Sent to the new device' }),
              h('p', { class: 'small faint', text: 'It asks for the account in a moment.' }),
            ]),
          )
          // It looks every moment, so this long with no word means it looks somewhere else.
          slow = window.setTimeout(() => {
            const again = h('button', { class: 'primary', text: 'Type the code again' })
            again.addEventListener('click', () => {
              close()
              showLinkCode()
            })
            const places = sentOffer.servers.map(serverTag).join(', ')
            body.replaceChildren(
              h('div', { class: 'link-news', role: 'status' }, [
                h('span', { class: 'link-news-ghost' }, [ghost({ mood: 'typing', size: 64 })]),
                h('h2', { class: 'link-news-title', text: 'The new device has not picked it up' }),
                h('p', { class: 'small faint', text: `Check that it still shows ${sentOffer.code}, and that the server under the code is ${places}.` }),
                again,
              ]),
            )
          }, SLOW_MS)
        }),
        back,
        h('div', { class: 'link-warn tiny' }, [
          icon('shield', 14),
          h('span', { text: 'Only type a code from a device you are holding. It becomes you.' }),
        ]),
      ]
      other.addEventListener('click', () => {
        left.classList.add('hidden')
        body.replaceChildren(...type)
        body.querySelector('input')?.focus()
      })
      count(offer)
    },
    (err: unknown) => {
      body.replaceChildren(h('div', { class: 'small', text: err instanceof Error ? err.message : 'The link could not be made.' }))
    },
  )
}

const SAVED_KEY = 'nook.backup.v1'

export function lastBackup(): Date | null {
  try {
    const at = new Date(localStorage.getItem(SAVED_KEY) ?? '')
    return Number.isNaN(at.getTime()) ? null : at
  } catch {
    return null
  }
}

export function showBackup(onSaved?: () => void): void {
  const password = h('input', { type: 'password', ariaLabel: 'Password for the backup', placeholder: 'A password for the file' })
  password.autocomplete = 'new-password'
  const passwordRow = h('div', { class: 'stack tight hidden' }, [
    password,
    h('div', { class: 'tiny faint', text: 'You need it to open the backup. Nobody can get it back if you forget it.' }),
  ])
  const addPassword = h('button', { class: 'ghost small start' }, [icon('plus', 14), 'Add a password (you can skip this)'])
  addPassword.addEventListener('click', () => {
    addPassword.remove()
    passwordRow.classList.remove('hidden')
    password.focus()
  })
  const save = h('button', { class: 'primary big' }, [icon('download', 16), 'Save backup file'])
  const close = dialog('Save a backup', [
    h('div', { class: 'backup-words' }, [
      h('p', { text: 'This puts your account in one small file.' }),
      h('p', {
        class: 'small faint',
        text: `If this browser ever forgets you, open ${here()}, choose “I have an account”, then “Use a backup file”. Your spaces and messages come back.`,
      }),
      h('div', { class: 'link-warn tiny' }, [
        icon('shield', 14),
        h('span', { text: 'Keep the file private. Anybody with it can be you.' }),
      ]),
    ]),
    addPassword,
    passwordRow,
    save,
  ])
  const run = async (): Promise<void> => {
    save.disabled = true
    try {
      const { name, blob } = await backupFile(password.value)
      saveFile(blob, name)
      try {
        localStorage.setItem(SAVED_KEY, new Date().toISOString())
      } catch {}
      onSaved?.()
      close()
    } catch (err) {
      toast(err instanceof Error ? err.message : 'The backup could not be made.', 'bad', 7000)
      save.disabled = false
    }
  }
  save.addEventListener('click', () => void run())
  password.addEventListener('keydown', (ev) => {
    if (ev.key === 'Enter') void run()
  })
}

interface Taker {
  el: HTMLElement
  stop(): void
}

/** Asks before this device stops being somebody. Nobody is asked to become who they are. */
export async function mayReplace(bundle: Bundle): Promise<boolean> {
  if (!nameChosen() || bundle.k === secretForLinking()) return true
  const about = `This device stops being ${loadIdentity().name} and becomes ${bundle.n || 'the other account'}. Save a backup first if ${loadIdentity().name} is not on another device.`
  return confirmDanger('Replace this account?', about, 'Go on')
}

export function backupTaker(): Taker & { take(file: File): void } {
  const picker = h('input', { type: 'file', class: 'hidden', ariaLabel: 'Backup file' })
  picker.accept = 'application/json,.json'
  const drop = h('button', { class: 'backup-drop' }, [
    icon('file', 22),
    h('span', { class: 'backup-drop-title', text: 'Choose your backup file' }),
    h('span', { class: 'tiny faint', text: 'or drop it here. Its name starts with “nook-”.' }),
  ])
  const password = h('input', { type: 'password', ariaLabel: 'The backup’s password', placeholder: 'The password you gave it' })
  password.autocomplete = 'current-password'
  const go = h('button', { class: 'primary big', text: 'Restore' })
  const locked = h('div', { class: 'stack tight hidden' }, [
    h('div', { class: 'small', text: '' }),
    h('label', { class: 'welcome-field' }, [h('span', { class: 'eyebrow', text: 'Password' }), password]),
    go,
  ])
  const el = h('div', { class: 'stack' }, [drop, picker, locked])

  let text = ''
  const restore = async (): Promise<void> => {
    const seen = readBackup(text)
    if (!seen) return
    go.disabled = true
    try {
      const bundle = await openBackup(text, password.value)
      if (await mayReplace(bundle)) await become(bundle)
      else go.disabled = false
    } catch (err) {
      toast(err instanceof Error ? err.message : 'That backup would not open.', 'bad', 7000)
      go.disabled = false
      password.select()
    }
  }
  const take = (file: File): void => {
    void file.text().then((read) => {
      const seen = readBackup(read)
      if (!seen) {
        toast('That file is not a Nook backup. Its name starts with “nook-”.', 'warn', 6000)
        return
      }
      text = read
      if (!seen.locked) {
        void restore()
        return
      }
      locked.firstElementChild!.textContent = `${seen.name ? `The backup of ${seen.name}` : 'This backup'} has a password.`
      locked.classList.remove('hidden')
      password.focus()
    })
  }

  drop.addEventListener('click', () => picker.click())
  picker.addEventListener('change', () => {
    const file = picker.files?.[0]
    picker.value = ''
    if (file) take(file)
  })
  drop.addEventListener('dragover', (ev) => {
    ev.preventDefault()
    drop.classList.add('over')
  })
  drop.addEventListener('dragleave', () => drop.classList.remove('over'))
  drop.addEventListener('drop', (ev) => {
    ev.preventDefault()
    ev.stopPropagation()
    drop.classList.remove('over')
    const file = ev.dataTransfer?.files[0]
    if (file) take(file)
  })
  go.addEventListener('click', () => void restore())
  password.addEventListener('keydown', (ev) => {
    if (ev.key === 'Enter') void restore()
  })
  return { el, take, stop: () => undefined }
}

interface Reader {
  detect(source: HTMLVideoElement): Promise<{ rawValue: string }[]>
}

/** Whether this browser can read a QR code from its camera. */
export const scans = (): boolean => 'BarcodeDetector' in window

export function linkTaker(done?: () => void): Taker {
  const code = h('input', { type: 'text', ariaLabel: 'The link or code', placeholder: 'XXXX-XXXX-XXXX' })
  code.autocomplete = 'off'
  code.spellcheck = false
  code.setAttribute('autocapitalize', 'characters')
  const server = h('input', { type: 'text', ariaLabel: 'The server', placeholder: 'For example, nook.example.org' })
  server.autocomplete = 'off'
  server.spellcheck = false
  server.setAttribute('autocapitalize', 'off')
  server.value = serverTag(newSpaceServer())
  const serverField = h('label', { class: 'welcome-field' }, [h('span', { class: 'eyebrow', text: 'Server' }), server])
  // This device's own server is almost always the one the code waits on: it is asked about only when it is not.
  let askServer = !server.value
  const otherServer = h('button', { class: 'ghost small start', text: 'The code is on another server' })
  otherServer.addEventListener('click', () => {
    askServer = true
    shapeCode()
    server.focus()
  })
  const go = h('button', { class: 'primary big', text: 'Link this device' })
  const scan = h('button', { class: 'big' }, [icon('qr', 16), 'Scan the QR code'])
  const video = h('video', { class: 'scan-video hidden' })
  video.muted = true
  video.playsInline = true
  const el = h('div', { class: 'stack' }, [
    scan,
    video,
    h('label', { class: 'welcome-field' }, [h('span', { class: 'eyebrow', text: 'Code' }), code]),
    serverField,
    otherServer,
    go,
  ])

  const isLink = (text: string): boolean => text.includes('link=')

  const shapeCode = (): void => {
    const typed = code.value
    if (!/[#/=@.:]/.test(typed) && code.selectionStart === typed.length) {
      const bare = typed.toUpperCase().replace(/[^0-9A-Z]/g, '').slice(0, 12)
      const shaped = (bare.match(/.{1,4}/g) ?? []).join('-')
      if (shaped !== typed) code.value = shaped
    }
    const named = isLink(code.value) || code.value.includes('@')
    serverField.classList.toggle('hidden', named || !askServer)
    otherServer.classList.toggle('hidden', named || askServer)
    go.disabled = !readOffer(code.value, server.value)
  }

  let busy = false
  const take = async (text: string): Promise<void> => {
    if (busy) return
    const offer = readOffer(text, server.value)
    if (!offer) {
      toast(server.value.trim() ? 'That is not a code. A code is three groups of four.' : 'Type the server too. It is under the code.', 'warn')
      return
    }
    busy = true
    go.disabled = true
    go.textContent = 'Linking…'
    try {
      const bundle = await openOffer(offer)
      const yes = await mayReplace(bundle)
      await sayLinked(offer, yes)
      if (yes) await become(bundle)
      stop()
      done?.()
      // The code is used up either way.
      code.value = ''
      busy = false
      shapeCode()
      go.textContent = 'Link this device'
    } catch (err) {
      toast(err instanceof Error ? err.message : 'That did not work.', 'bad', 7000)
      // The code may wait on another server: ask for it now.
      askServer = true
      shapeCode()
      busy = false
      go.disabled = false
      go.textContent = 'Link this device'
    }
  }
  code.addEventListener('input', () => {
    shapeCode()
    if (isLink(code.value)) void take(code.value)
  })
  server.addEventListener('input', shapeCode)
  go.addEventListener('click', () => void take(code.value))
  for (const field of [code, server]) {
    field.addEventListener('keydown', (ev) => {
      if (ev.key === 'Enter') void take(code.value)
    })
  }
  shapeCode()

  let stream: MediaStream | null = null
  let stopped = false
  const stop = (): void => {
    stopped = true
    for (const track of stream?.getTracks() ?? []) track.stop()
    stream = null
    video.classList.add('hidden')
    scan.classList.remove('hidden')
  }

  const Detector = (window as unknown as { BarcodeDetector?: new (o: { formats: string[] }) => Reader }).BarcodeDetector
  if (!Detector) {
    scan.remove()
    return { el, stop }
  }
  scan.addEventListener('click', async () => {
    scan.classList.add('hidden')
    stopped = false
    try {
      stream = await navigator.mediaDevices.getUserMedia({ video: { facingMode: 'environment' } })
      if (stopped) {
        stop()
        return
      }
      video.classList.remove('hidden')
      video.srcObject = stream
      await video.play()
    } catch {
      scan.classList.remove('hidden')
      toast('No camera here, or it was refused. Type the code instead.', 'warn')
      return
    }
    const reader = new Detector({ formats: ['qr_code'] })
    const look = async (): Promise<void> => {
      if (stopped) return
      try {
        const hit = (await reader.detect(video)).find((f) => f.rawValue.includes('#link='))
        if (hit) {
          void take(hit.rawValue)
          return
        }
      } catch {}
      window.setTimeout(() => void look(), 250)
    }
    void look()
  })
  return { el, stop }
}

/** Shows who a link from the address would make this device, and waits for a choice. */
function askToBecome(card: HTMLElement, words: HTMLElement, bundle: Bundle): Promise<boolean> {
  const incoming = bundle.n || 'another account'
  const current = loadIdentity().name
  words.textContent = `This link makes this device ${incoming}.`
  const warn = h('div', { class: 'link-warn tiny' }, [
    icon('shield', 14),
    h('span', {
      text: 'Only go on if you made this link yourself, on your other device, just now. Whoever made it holds the key this device would use, and could read what you write from here on.',
    }),
  ])
  const parts: HTMLElement[] = [warn]
  if (nameChosen()) {
    const save = h('button', { class: 'ghost', text: 'Save a backup of this account first' })
    save.addEventListener('click', () => showBackup())
    parts.push(h('p', { class: 'small faint', text: `This device is ${current} now. That account goes from this device.` }), save)
  }
  const keep = h('button', { class: 'primary big welcome-go', text: 'Keep this device as it is' })
  const become = h('button', { class: 'danger', text: `Become ${incoming}` })
  card.append(...parts, keep, become)
  keep.focus()
  return new Promise((done) => {
    keep.addEventListener('click', () => done(false))
    become.addEventListener('click', () => done(true))
  })
}

export async function linkFromAddress(mount: HTMLElement): Promise<boolean> {
  const offer = linkInAddress()
  if (!offer) return false
  const words = h('p', { class: 'welcome-text', text: `Fetching you from ${serverTag(offer.server)}…` })
  const card = h('div', { class: 'welcome-card' }, [h('h1', { class: 'welcome-title', text: 'Linking this device' }), words])
  mount.replaceChildren(h('main', { class: 'welcome' }, [card]))
  const clean = (): void => history.replaceState(null, '', `${window.location.pathname}${window.location.search}`)
  try {
    const bundle = await openOffer(offer)
    clean()
    // Anybody can send a link like this. Taking it makes this device whoever made it, with a key
    // they hold: they would read what is written from here on. So it is said plainly, every time.
    const yes = await askToBecome(card, words, bundle)
    // The device that showed the code says Linked, or that this one kept its own account.
    await sayLinked(offer, yes)
    if (!yes) return false
    const name = await become(bundle)
    words.textContent = name ? `Linked. Welcome back, ${name}.` : 'Linked.'
    return true
  } catch (err) {
    clean()
    words.textContent = err instanceof Error ? err.message : 'That did not work.'
    const on = h('button', { class: 'primary big welcome-go', text: 'Skip' })
    card.append(on)
    await new Promise<void>((done) => on.addEventListener('click', () => done()))
    return false
  }
}
