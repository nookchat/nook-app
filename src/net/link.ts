import { defaultServer, serverTag, serverUrl } from '../backend'
import { fromBase64, toBase64 } from '../bytes'
import { formatSecret, newSecret, parseSecret, shareBase } from '../room'
import { loadIdentity, saveDisplayName, secretForLinking, takeIdentity } from '../store/identity'
import { adoptServers, knownServers, newSpaceServer, ownServers } from '../store/server-spaces'
import { saveAvatar } from '../ui/avatar'
import { knownClusters, learn } from './cluster'

// A 60 bit code, stretched, readable once for ten minutes from a rate limited server.
const LINK_ROUNDS = 200_000
const BACKUP_ROUNDS = 600_000
const LINK_TTL_MS = 10 * 60 * 1000
/** The most servers one account is left on, and how long each has to take it. */
const MOST_PLACES = 8
const LEAVE_WAIT_MS = 10_000
const SALT = 'nook device link v1'
const enc = new TextEncoder()

export interface Bundle {
  k: string
  n: string
  a?: string
  servers: string[]
  own: string[]
  pick: string
  clusters: Record<string, string[]>
}

/** What each code was stretched into: both devices need it again to say how the link went. */
const derived = new Map<string, Promise<{ id: string; key: CryptoKey }>>()

function derive(code: string): Promise<{ id: string; key: CryptoKey }> {
  let made = derived.get(code)
  if (!made) derived.set(code, (made = stretch(code)))
  return made
}

async function stretch(code: string): Promise<{ id: string; key: CryptoKey }> {
  const base = await crypto.subtle.importKey('raw', enc.encode(code) as BufferSource, 'PBKDF2', false, ['deriveBits'])
  const bits = new Uint8Array(
    await crypto.subtle.deriveBits(
      { name: 'PBKDF2', hash: 'SHA-256', salt: enc.encode(SALT) as BufferSource, iterations: LINK_ROUNDS },
      base,
      384,
    ),
  )
  const id = [...bits.slice(0, 16)].map((b) => b.toString(16).padStart(2, '0')).join('')
  const key = await crypto.subtle.importKey('raw', bits.slice(16, 48) as BufferSource, 'AES-GCM', false, ['encrypt', 'decrypt'])
  return { id, key }
}

export interface Offer {
  /** As it is typed: three groups of four. */
  code: string
  server: string
  /** Every server it waits on: more than one when the new device made the code, as that one may look on any of them. */
  servers: string[]
  link: string
  /** By this device's own clock, which may be wrong: the server's word for it is not used. */
  until: number
  /** Where the link waits on the server. */
  id: string
}

export function bundleOfThisDevice(): Bundle {
  const secret = secretForLinking()
  if (!secret) throw new Error('This browser will not let your key be read back, so it cannot be copied from here.')
  return {
    k: secret,
    n: loadIdentity().name,
    servers: knownServers(),
    own: ownServers(),
    pick: newSpaceServer(),
    clusters: knownClusters(),
  }
}

/** Makes this device the account a link, a vault or a backup held. A device that is somebody already leaves that first: see become in ui/link-device. */
export function adoptBundle(bundle: Bundle): string {
  if (!takeIdentity(bundle.k)) throw new Error('This browser will not keep a key.')
  if (bundle.n) saveDisplayName(bundle.n)
  // An old link or backup may still carry the picture.
  if (typeof bundle.a === 'string' && bundle.a) saveAvatar(bundle.a)
  adoptServers(
    Array.isArray(bundle.servers) ? bundle.servers : [],
    Array.isArray(bundle.own) ? bundle.own : [],
    typeof bundle.pick === 'string' ? bundle.pick : '',
  )
  for (const [primary, others] of Object.entries(bundle.clusters ?? {})) {
    if (Array.isArray(others)) learn(primary, others.filter((u): u is string => typeof u === 'string'))
  }
  return bundle.n || ''
}

/**
 * Leaves this account for another device to take. Without `asked` the code is new, and the other
 * device is given it. With `asked`, the other device made the code and shows it: this one seals
 * the account under that code and leaves it where that device is waiting. People miss which server
 * the other device shows, so it is left on every server this one knows: only the code opens it.
 */
export async function offerLink(asked?: { code: string; server: string }): Promise<Offer> {
  const server = asked?.server || newSpaceServer() || knownServers()[0] || ''
  if (!server) throw new Error('Add a server first: the link waits there for the other device.')
  const bundle = bundleOfThisDevice()
  const code = asked?.code ?? newSecret()
  const { id, key } = await derive(code)
  const iv = crypto.getRandomValues(new Uint8Array(12))
  const box = new Uint8Array(
    await crypto.subtle.encrypt({ name: 'AES-GCM', iv: iv as BufferSource }, key, enc.encode(JSON.stringify(bundle)) as BufferSource),
  )
  const body = JSON.stringify({ blob: `${toBase64(iv)}.${toBase64(box)}` })
  const until = Date.now() + LINK_TTL_MS
  const places = asked ? [...new Set([server, ...knownServers()])].slice(0, MOST_PLACES) : [server]
  const said = await Promise.all(
    places.map((place) =>
      fetch(`${place}/api/v1/links/${id}`, {
        method: 'PUT',
        mode: 'cors',
        headers: { 'content-type': 'application/json' },
        body,
        signal: AbortSignal.timeout(LEAVE_WAIT_MS),
      }).then((res) => res.status, () => 0),
    ),
  )
  const servers = places.filter((_, i) => said[i] >= 200 && said[i] < 300)
  if (servers.length === 0) {
    if (said.includes(409)) throw new Error('That code is already in use. Ask the other device for a new one.')
    if (said.includes(429)) throw new Error('You made a lot of codes just now. Wait ten minutes, then try again.')
    if (said.every((status) => status === 0)) throw new Error(`${serverTag(server)} could not be reached. Check your connection.`)
    throw new Error('Your server would not keep the link. Try again in a moment.')
  }
  return {
    code: formatSecret(code),
    server,
    servers,
    link: `${shareBase()}#link=${code}@${serverTag(server)}`,
    until,
    id,
  }
}

/** What became of a link: still waiting, opened on the other device, then linked or declined there, or gone. */
export type LinkState = 'waiting' | 'opened' | 'linked' | 'declined' | 'gone'

const LINK_STATES = new Set<LinkState>(['waiting', 'opened', 'linked', 'declined', 'gone'])
/** After a failed question, the next waits this long. */
const STATE_RETRY_MS = 3000

/**
 * Tells `onState` each time the link changes, until it is linked, declined or gone. The server
 * holds each question until the state changes, so this asks about once in 25 seconds. A server
 * from before this says nothing, and nothing is told. Returns a function that stops it.
 */
export function watchLink(offer: Offer, onState: (state: LinkState) => void): () => void {
  const stop = new AbortController()
  /** Where the other device took it. From then on only that server's word counts. */
  let taken = ''
  let left = offer.servers.length
  const ask = async (server: string): Promise<void> => {
    let state: LinkState = 'waiting'
    const tell = (told: LinkState): void => {
      if (stop.signal.aborted || (taken && taken !== server)) return
      // It ran out here, but may still be taken somewhere else.
      if (told === 'gone' && !taken && --left > 0) return
      if (told !== 'gone' && !taken) {
        taken = server
        for (const other of offer.servers) if (other !== server) void voidLink(other, offer.id)
      }
      onState(told)
    }
    while (!stop.signal.aborted && (!taken || taken === server)) {
      if (Date.now() > offer.until + 5000) return tell('gone')
      let res: Response
      try {
        res = await fetch(`${server}/api/v1/links/${offer.id}/state?from=${state}`, { mode: 'cors', signal: stop.signal })
      } catch {
        if (stop.signal.aborted) return
        await new Promise((done) => window.setTimeout(done, STATE_RETRY_MS))
        continue
      }
      // A server that starts again, or is busy, is back in a moment.
      if (res.status >= 500 || res.status === 429) {
        await new Promise((done) => window.setTimeout(done, STATE_RETRY_MS))
        continue
      }
      if (!res.ok) return
      const told = ((await res.json().catch(() => null)) as { state?: LinkState } | null)?.state
      if (!told || !LINK_STATES.has(told)) return
      if (told !== state) {
        state = told
        tell(state)
      }
      if (state === 'linked' || state === 'declined' || state === 'gone') return
    }
  }
  for (const server of offer.servers) void ask(server)
  return () => stop.abort()
}

/** A link is read once, so reading one nobody needs any more ends it. */
async function voidLink(server: string, id: string): Promise<void> {
  await fetch(`${server}/api/v1/links/${id}`, { mode: 'cors' }).catch(() => undefined)
}

/** The device that took a link tells the one that made it whether it became the account. */
export async function sayLinked(offer: { code: string; server: string }, linked: boolean): Promise<void> {
  try {
    const { id } = await derive(offer.code)
    await fetch(`${offer.server}/api/v1/links/${id}/done`, {
      method: 'POST',
      mode: 'cors',
      // It goes even when this device starts again straight after.
      keepalive: true,
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ linked }),
    })
  } catch {
    /* a server from before this, or none: the other device does not hear */
  }
}

/** Reads a link, a pasted link, or `code@server`. */
export function readOffer(raw: string, server = ''): { code: string; server: string } | null {
  const text = raw.trim()
  const tail = text.includes('link=') ? text.slice(text.indexOf('link=') + 5) : text
  const [codePart, serverPart] = tail.split('@')
  const code = parseSecret(codePart ?? '')
  const where = serverUrl(serverPart ?? server)
  return code && where ? { code, server: where } : null
}

export function linkInAddress(): { code: string; server: string } | null {
  const hash = window.location.hash.slice(1)
  return hash.startsWith('link=') ? readOffer(hash) : null
}

/** What a link carries, fetched and opened, so it can be shown before this device takes it. */
export async function openOffer(offer: { code: string; server: string }): Promise<Bundle> {
  const { id } = await derive(offer.code)
  const res = await fetch(`${offer.server}/api/v1/links/${id}`, { mode: 'cors' }).catch(() => null)
  if (!res) throw new Error(`${serverTag(offer.server)} could not be reached. Check the server under the code.`)
  if (res.status === 404) throw new Error('That code has been used, or has run out. Make a new one on the other device.')
  if (!res.ok) throw new Error(`${serverTag(offer.server)} said no (${res.status}).`)
  const { blob } = (await res.json()) as { blob?: string }
  return openBlob(offer.code, blob ?? '')
}

async function openBlob(code: string, blob: string): Promise<Bundle> {
  const { key } = await derive(code)
  const [iv, box] = blob.split('.')
  let bundle: Bundle
  try {
    const plain = await crypto.subtle.decrypt({ name: 'AES-GCM', iv: fromBase64(iv) }, key, fromBase64(box))
    bundle = JSON.parse(new TextDecoder().decode(plain)) as Bundle
  } catch {
    throw new Error('That link would not open. Make a new one on the other device.')
  }
  if (typeof bundle?.k !== 'string') throw new Error('That link would not open. Make a new one on the other device.')
  return bundle
}

/** The server a new device shows beside its code: the one it knows, where the other device will look too. */
export function receiveServer(): string {
  return newSpaceServer() || knownServers()[0] || defaultServer()
}

export interface Waiting {
  /** As it is shown: three groups of four. */
  code: string
  server: string
  /** The code, bare: what the other device types back. */
  bare: string
}

export function startWaiting(server = receiveServer()): Waiting {
  const bare = newSecret()
  return { code: formatSecret(bare), server, bare }
}

/**
 * A new device shows a code, and the one that is signed in types it. This waits at the server for
 * the account to be left under the code, and opens it. It asks again each time the server has
 * nothing yet, and stops when the account arrives, when `stop` is called, or after ten minutes.
 */
export function waitForLink(waiting: Waiting): { arrived: Promise<Bundle>; stop(): void } {
  const stop = new AbortController()
  const until = Date.now() + LINK_TTL_MS
  const arrived = (async (): Promise<Bundle> => {
    const { id } = await derive(waiting.bare)
    while (!stop.signal.aborted && Date.now() < until) {
      let res: Response
      try {
        res = await fetch(`${waiting.server}/api/v1/links/${id}?wait=1`, { mode: 'cors', signal: stop.signal })
      } catch {
        if (stop.signal.aborted) break
        await new Promise((done) => window.setTimeout(done, 3000))
        continue
      }
      // A server from before waiting answers 404 at once: ask again in a moment.
      if (res.status === 404) {
        await new Promise((done) => window.setTimeout(done, 2000))
        continue
      }
      // Nor is a server that starts again, or is busy, the end of it.
      if (res.status >= 500 || res.status === 429) {
        await new Promise((done) => window.setTimeout(done, 3000))
        continue
      }
      if (!res.ok) throw new Error(`${serverTag(waiting.server)} said no (${res.status}).`)
      const { blob } = (await res.json()) as { blob?: string | null }
      if (blob) return openBlob(waiting.bare, blob)
    }
    throw new Error(stop.signal.aborted ? 'Stopped.' : 'The code ran out. Make a new one.')
  })()
  return { arrived, stop: () => stop.abort() }
}

interface BackupFile {
  nook: 'backup'
  version: 1
  keep: string
  saved: string
  name: string
  account?: Bundle
  sealed?: { salt: string; iv: string; box: string }
}

const KEEP =
  'This file is your Nook account. Anybody who has it can be you, so keep it somewhere private. ' +
  'To use it, open Nook, choose "I have an account", then "Use a backup file".'

async function passwordKey(password: string, salt: Uint8Array): Promise<CryptoKey> {
  const base = await crypto.subtle.importKey('raw', enc.encode(password) as BufferSource, 'PBKDF2', false, ['deriveKey'])
  return crypto.subtle.deriveKey(
    { name: 'PBKDF2', hash: 'SHA-256', salt: salt as BufferSource, iterations: BACKUP_ROUNDS },
    base,
    { name: 'AES-GCM', length: 256 },
    false,
    ['encrypt', 'decrypt'],
  )
}

export async function backupFile(password = ''): Promise<{ name: string; blob: Blob }> {
  const account = bundleOfThisDevice()
  const file: BackupFile = { nook: 'backup', version: 1, keep: KEEP, saved: new Date().toISOString(), name: account.n }
  if (password) {
    const salt = crypto.getRandomValues(new Uint8Array(16))
    const iv = crypto.getRandomValues(new Uint8Array(12))
    const key = await passwordKey(password, salt)
    const box = new Uint8Array(
      await crypto.subtle.encrypt({ name: 'AES-GCM', iv: iv as BufferSource }, key, enc.encode(JSON.stringify(account)) as BufferSource),
    )
    file.sealed = { salt: toBase64(salt), iv: toBase64(iv), box: toBase64(box) }
  } else {
    file.account = account
  }
  const safe = (account.n || 'account').replace(/[^\w -]+/g, '').trim().replace(/\s+/g, '-') || 'account'
  return { name: `nook-${safe}.json`, blob: new Blob([JSON.stringify(file, null, 2)], { type: 'application/json' }) }
}

export function readBackup(text: string): { locked: boolean; name: string } | null {
  try {
    const file = JSON.parse(text) as Partial<BackupFile>
    if (file.nook !== 'backup' || (!file.account && !file.sealed)) return null
    return { locked: !!file.sealed, name: typeof file.name === 'string' ? file.name : '' }
  } catch {
    return null
  }
}

export async function openBackup(text: string, password = ''): Promise<Bundle> {
  const file = JSON.parse(text) as BackupFile
  let account = file.account
  if (file.sealed) {
    try {
      const plain = await crypto.subtle.decrypt(
        { name: 'AES-GCM', iv: fromBase64(file.sealed.iv) },
        await passwordKey(password, fromBase64(file.sealed.salt)),
        fromBase64(file.sealed.box),
      )
      account = JSON.parse(new TextDecoder().decode(plain)) as Bundle
    } catch {
      throw new Error('That is not the password this backup was saved with.')
    }
  }
  if (!account || typeof account.k !== 'string') throw new Error('That file is not a Nook backup.')
  return account
}
