import { deriveRoom, formatSecret, takePass, type Room } from '../../src/room'
import { RoomChat } from '../../src/store/room-chat'
import { passProof, type LogEvent } from '../../src/store/log'
import { SpaceKeys, tagged, untag } from '../../src/space/keys'
import { openLine, sealEvent } from '../../src/net/server-api'
import { loadOwner, type SpaceNote } from './state'

/** The most lines the server sends in one page. */
const PAGE_LINES = 5000
/** Lines under a key the bot does not hold yet are kept, up to this many, until it comes. */
const HELD_LINES_LIMIT = 20000

async function call(server: string, path: string, init?: RequestInit): Promise<Response> {
  const url = `${server.replace(/\/+$/, '')}${path}`
  let res: Response
  try {
    res = await fetch(url, init)
  } catch (err) {
    throw new Error(`Could not reach the Nook server at ${server}: ${String((err as Error)?.message ?? err)}`)
  }
  if (!res.ok) {
    const body = (await res.json().catch(() => null)) as { error?: { message?: string } } | null
    throw new Error(`The Nook server answered ${res.status}${body?.error?.message ? `: ${body.error.message}` : ''}`)
  }
  return res
}

/**
 * One space, as a member sees it: the whole log, read from the server page by page and opened
 * here, and what the bot writes sealed here and kept on the server. Nothing in it rotates keys or
 * hands them out: that is left to the people's own devices.
 */
export class BotSpace {
  readonly chat: RoomChat
  readonly keys: SpaceKeys
  /** The server's place in the log: the next read asks for what came after it. */
  private at = 0
  /** How many lines the server has sent: each line's place in its order. */
  private count = 0
  private held: { line: string; place: number }[] = []
  private outbox: LogEvent[] = []
  private syncing: Promise<void> | null = null

  private constructor(
    readonly note: SpaceNote,
    readonly room: Room,
  ) {
    this.keys = new SpaceKeys(room.key)
    this.chat = new RoomChat(room.id)
    // Its profile says it is an AI agent, and whose: everybody sees the mark, and its owner may change its picture.
    this.chat.bot = { kind: 'ai', owner: loadOwner() }
    this.chat.onLocal = (event) => this.outbox.push(event)
  }

  static async open(note: SpaceNote): Promise<BotSpace> {
    const room = await deriveRoom(note.secret, note.password)
    return new BotSpace(note, room)
  }

  get server(): string {
    return this.note.server
  }

  get name(): string {
    return this.chat.spaceName() || this.note.title || formatSecret(this.note.secret)
  }

  /** Whether the server holds any line for this space: a wrong password names an empty one. */
  async exists(): Promise<boolean> {
    const res = await call(this.server, `/api/v1/spaces/${this.room.id}/events?limit=1`)
    const body = (await res.json()) as { events?: unknown[] }
    return Array.isArray(body.events) && body.events.length > 0
  }

  /** Reads what came since the last read. Two at once share one read. */
  sync(): Promise<void> {
    if (!this.syncing) {
      this.syncing = this.readAll().finally(() => {
        this.syncing = null
      })
    }
    return this.syncing
  }

  private async readAll(): Promise<void> {
    for (;;) {
      const res = await call(this.server, `/api/v1/spaces/${this.room.id}/events?after=${this.at}&limit=${PAGE_LINES}`)
      const page = (await res.json()) as { at: number; events: unknown[]; more: boolean }
      const lines = Array.isArray(page.events) ? page.events : []
      const places = lines.map((_, i) => this.count + i)
      this.count += lines.length
      if (typeof page.at === 'number') this.at = page.at
      await this.deliver(lines, places)
      await this.learnKeys()
      if (!page.more || lines.length === 0) break
    }
  }

  private async openOne(line: unknown, place: number): Promise<unknown> {
    if (typeof line !== 'string') return null
    const { tag, wire } = untag(line)
    const key = this.keys.key(tag)
    if (!key) {
      if (this.held.length >= HELD_LINES_LIMIT) this.held.shift()
      this.held.push({ line, place })
      return null
    }
    const event = await openLine(key, wire).catch(() => null)
    return this.keys.mayStand(tag, event) ? event : null
  }

  /** Opens lines in the order the server sent them, and adds the events to the log. */
  private async deliver(lines: unknown[], places: number[]): Promise<void> {
    const opened: unknown[] = []
    const at: number[] = []
    for (let i = 0; i < lines.length; i++) {
      const event = await this.openOne(lines[i], places[i])
      if (event) {
        opened.push(event)
        at.push(places[i])
      }
    }
    if (opened.length) await this.chat.absorb(opened, at)
  }

  /** Opens any key sealed for the bot, and webhooks' keys, then any line that waited for one. */
  private async learnKeys(): Promise<void> {
    for (let round = 0; round < 4; round++) {
      await this.keys.learn(this.chat.log, this.chat.me)
      await this.keys.learnHooks(this.chat.log.hooks().map(({ key, pub }) => ({ key, pub })))
      const ready = this.held.filter((h) => this.keys.key(untag(h.line).tag))
      if (ready.length === 0) return
      this.held = this.held.filter((h) => !this.keys.key(untag(h.line).tag))
      await this.deliver(
        ready.map((h) => h.line),
        ready.map((h) => h.place),
      )
    }
  }

  /** The space has a newer key than the bot holds: what is written now it cannot read yet. */
  waitingForKey(): boolean {
    const newest = this.chat.log.keyEpochs().at(-1)
    return !!newest && !this.keys.has(newest.id) && !this.chat.log.authority().isKicked(this.chat.me)
  }

  /** Sends what the bot wrote: a key event under the code's own key, the rest under the newest held. */
  async flush(): Promise<void> {
    const events = this.outbox
    this.outbox = []
    if (events.length === 0) return
    const lines = await Promise.all(
      events.map(async (event) => {
        const { tag, key } = event.kind === 'key' ? { tag: '', key: this.keys.base } : this.keys.writing
        return tagged(tag, await sealEvent(key, event))
      }),
    )
    // On a failure the caller drops this copy of the space, so it never shows what nobody got.
    await call(this.server, `/api/v1/spaces/${this.room.id}/events`, {
      method: 'POST',
      headers: { 'content-type': 'application/json', 'x-nook-write': this.room.write },
      body: JSON.stringify({ events: lines }),
    })
  }

  /** Says who the bot is, once, and shows an invite's pass when it came with one. */
  async introduce(name: string): Promise<void> {
    const pass = this.note.pass || takePass(this.note.secret)
    if (pass) {
      const proof = await passProof(pass, this.chat.me)
      if (!this.chat.log.joins().get(this.chat.me)?.includes(proof)) await this.chat.showPass(proof)
    }
    await this.chat.announceName(name)
    await this.flush()
  }

  /** Runs one write, then sends it. */
  async write<T>(work: (chat: RoomChat) => Promise<T>): Promise<T> {
    const out = await work(this.chat)
    await this.flush()
    return out
  }
}
