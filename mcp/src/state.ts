import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { loadIdentity, secretForLinking } from '../../src/store/identity'

/** Where the bot keeps its key, its name and its spaces. */
export const HOME = process.env.NOOK_MCP_HOME || path.join(os.homedir(), '.nook-mcp')

const IDENTITY_FILE = path.join(HOME, 'identity.json')
const SPACES_FILE = path.join(HOME, 'spaces.json')
/** The Nook key of the person the bot belongs to, written there by the command in Settings, Claude. */
const OWNER_FILE = path.join(HOME, 'owner')

const PRIV_KEY = 'nook.identity.v1'
const NAME_KEY = 'nook.name.v1'
export const DEFAULT_NAME = 'Claude'

export interface SpaceNote {
  /** The space's code, as parseSecret gives it. */
  secret: string
  password: string
  /** The invite's pass, after a ban. Shown once on joining. */
  pass: string
  server: string
  /** The room id: public, and how the server knows the space. */
  room: string
  /** The space's name when it was last seen. */
  title: string
  joinedAt: number
}

interface IdentityFile {
  secret: string
  name: string
}

function writePrivate(file: string, value: unknown): void {
  fs.mkdirSync(HOME, { recursive: true, mode: 0o700 })
  const tmp = `${file}.tmp`
  fs.writeFileSync(tmp, JSON.stringify(value, null, 2), { mode: 0o600 })
  fs.renameSync(tmp, file)
  fs.chmodSync(file, 0o600)
}

function readJson<T>(file: string): T | null {
  try {
    return JSON.parse(fs.readFileSync(file, 'utf8')) as T
  } catch {
    return null
  }
}

/**
 * Puts the bot's key and name where Nook's own code looks for them, before anything asks. A first
 * start makes a key and keeps it, readable by this user only.
 */
export function startIdentity(): { pubkey: string; name: string } {
  const saved = readJson<IdentityFile>(IDENTITY_FILE)
  const name = (saved?.name || process.env.NOOK_BOT_NAME || DEFAULT_NAME).slice(0, 24)
  localStorage.setItem(NAME_KEY, name)
  if (saved && /^[0-9a-f]{64}$/.test(saved.secret)) localStorage.setItem(PRIV_KEY, saved.secret)
  const id = loadIdentity()
  if (!saved || saved.secret !== secretForLinking() || saved.name !== name) {
    writePrivate(IDENTITY_FILE, { secret: secretForLinking(), name })
  }
  return { pubkey: id.pubkey, name: id.name }
}

/**
 * Whose bot this is: NOOK_OWNER, or the owner file. That person may change the bot's picture in
 * Nook. '' when neither says.
 */
export function loadOwner(): string {
  let raw = process.env.NOOK_OWNER ?? ''
  if (!raw) {
    try {
      raw = fs.readFileSync(OWNER_FILE, 'utf8')
    } catch {
      raw = ''
    }
  }
  const key = raw.trim().toLowerCase()
  return /^[0-9a-f]{64}$/.test(key) ? key : ''
}

export function saveName(name: string): void {
  localStorage.setItem(NAME_KEY, name)
  writePrivate(IDENTITY_FILE, { secret: secretForLinking(), name })
}

export function loadSpaces(): SpaceNote[] {
  const list = readJson<SpaceNote[]>(SPACES_FILE)
  return Array.isArray(list) ? list : []
}

export function saveSpaces(list: SpaceNote[]): void {
  writePrivate(SPACES_FILE, list)
}
