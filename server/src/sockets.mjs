import { createHash, randomBytes } from 'node:crypto'
import { MAX_IP_SOCKETS, MAX_ROOM_SOCKETS, originAllowed } from './config.mjs'
import { addressOf } from './http.mjs'
import { emitLive } from './live.mjs'
import { append, kept, MAX_LINE, mayWrite, newest, ROOM, since } from './store.mjs'

const WS_MAGIC = '258EAFA5-E914-47DA-95CA-C5AB0DC85B11'
const MAX_FRAME = 1024 * 1024
const MAX_SIGNAL = 512 * 1024
const MAX_ROOMS_PER_SOCKET = 500
// A peer that dies silently is dropped within two pings.
const PING_MS = 10_000
/**
 * What may wait to go out on one socket. A page that does not read would otherwise have the
 * server hold everything sent to its room, for as long as it answers pings. Past this it is
 * closed, and it comes back from where it was, as after any drop.
 */
const MAX_QUEUED = 16 * 1024 * 1024
/** A page of history waits for the one before it to go out, past this. */
const DRAIN_AT = 1024 * 1024
/** A socket with bytes waiting that has taken none of them in this long is dropped. */
const STUCK_MS = 60_000
/** Signals a socket may send: bytes a second, and the most at once. Far over what a call needs. */
const SIGNAL_BYTES_PER_S = 2 * 1024 * 1024
const SIGNAL_BURST = 8 * 1024 * 1024
const SESSION_ID = /^[0-9a-f]{1,32}$/
/**
 * Every page says it is here once a minute. A session not heard from for this long has gone,
 * whatever its socket says: it is taken off the list, and the others are told it left.
 */
const STATE_STALE_MS = Number(process.env.NOOK_STATE_STALE_MS) || 210_000

const roomMembers = new Map()
const sockets = new Set()
const remoteSessions = new Map()

/** Whether a socket here still holds this session. */
function holdsHere(room, id) {
  for (const member of roomMembers.get(room) ?? []) if (member.state?.id === id) return true
  return false
}

/** Whether a socket here, or a peer, still holds this session. */
function holds(room, id) {
  if (holdsHere(room, id)) return true
  for (const session of remoteSessions.get(room)?.values() ?? []) if (session.id === id) return true
  return false
}

const fresh = (state, now = Date.now()) => now - state.at < STATE_STALE_MS

/** Every live session in the room, here and on the peers: the truth about who is here. */
function hereNow(room) {
  const ids = new Set()
  for (const member of roomMembers.get(room) ?? []) if (member.state && fresh(member.state)) ids.add(member.state.id)
  for (const session of remoteSessions.get(room)?.values() ?? []) if (fresh(session)) ids.add(session.id)
  // How long this server has been up: just after a start, the others are still coming back.
  return { t: 'here', ids: [...ids], up: Math.round(process.uptime() * 1000) }
}

export function localStates() {
  const out = []
  for (const [room, members] of roomMembers) {
    for (const member of members) {
      if (member.state && fresh(member.state)) out.push({ room, kind: 'state', id: member.state.id, d: member.state.d })
    }
  }
  return out
}

function wsFrame(opcode, payload) {
  const text = typeof payload === 'string'
  const len = text ? Buffer.byteLength(payload) : payload.length
  const at = len < 126 ? 2 : len < 65_536 ? 4 : 10
  const frame = Buffer.allocUnsafe(at + len)
  frame[0] = 0x80 | opcode
  if (at === 2) {
    frame[1] = len
  } else if (at === 4) {
    frame[1] = 126
    frame.writeUInt16BE(len, 2)
  } else {
    frame[1] = 127
    frame.writeBigUInt64BE(BigInt(len), 2)
  }
  if (text) frame.write(payload, at)
  else payload.copy(frame, at)
  return frame
}


const textFrame = (message) => wsFrame(1, JSON.stringify(message))

function roomFrames(room, message) {
  let single
  let many
  return (member) => (member.single ? (single ??= textFrame(message)) : (many ??= textFrame({ ...message, room })))
}

function send(member, frame, live = true) {
  const { socket } = member
  if (socket.destroyed) return
  if (live && member.streaming) {
    member.held.push(frame)
    member.heldBytes += frame.length
    if (member.heldBytes > MAX_QUEUED) socket.destroy()
  } else if (socket.writableLength > MAX_QUEUED) {
    socket.destroy()
  } else {
    socket.write(frame)
  }
}

/** Waits until what is queued on the socket has mostly gone out, or the socket has. */
function drained(socket) {
  if (socket.destroyed || socket.writableLength < DRAIN_AT) return Promise.resolve()
  return new Promise((done) => {
    const finish = () => {
      socket.off('drain', finish)
      socket.off('close', finish)
      done()
    }
    socket.on('drain', finish)
    socket.on('close', finish)
  })
}

/** Takes the bytes of one signal from the socket's allowance, or says it has none left. */
function mayRelay(socket, bytes) {
  const now = Date.now()
  socket.nookBudget = Math.min(SIGNAL_BURST, socket.nookBudget + ((now - socket.nookBudgetAt) / 1000) * SIGNAL_BYTES_PER_S)
  socket.nookBudgetAt = now
  if (socket.nookBudget < bytes) return false
  socket.nookBudget -= bytes
  return true
}

function deliver(member, message, live = true) {
  send(member, textFrame(member.single ? message : { ...message, room: member.room }), live)
}

function toRoom(room, message, except = null) {
  const members = roomMembers.get(room)
  if (!members) return
  const frameFor = roomFrames(room, message)
  for (const member of members) if (member !== except) send(member, frameFor(member))
}

export function fromPeerLive(peer, event) {
  if (typeof event?.room !== 'string' || !ROOM.test(event.room)) return
  if (event.kind === 'sig' && typeof event.d === 'string') {
    toRoom(event.room, { t: 'sig', d: event.d })
    return
  }
  if (typeof event.id !== 'string' || !SESSION_ID.test(event.id)) return
  const key = `${peer}|${event.id}`
  if (event.kind === 'state' && typeof event.d === 'string') {
    let sessions = remoteSessions.get(event.room)
    if (!sessions) remoteSessions.set(event.room, (sessions = new Map()))
    sessions.set(key, { peer, id: event.id, d: event.d, at: Date.now() })
    toRoom(event.room, { t: 'sig', d: event.d })
  } else if (event.kind === 'left') {
    const sessions = remoteSessions.get(event.room)
    if (!sessions) return
    const had = sessions.delete(key)
    if (sessions.size === 0) remoteSessions.delete(event.room)
    // A session that moved here from that peer has not left.
    if (had && !holds(event.room, event.id)) toRoom(event.room, { t: 'left', id: event.id })
  }
}

export function peerGone(peer) {
  for (const [room, sessions] of remoteSessions) {
    for (const [key, session] of sessions) {
      if (session.peer !== peer) continue
      sessions.delete(key)
      if (!holds(room, session.id)) toRoom(room, { t: 'left', id: session.id })
    }
    if (sessions.size === 0) remoteSessions.delete(room)
  }
}

function join(socket, room, single) {
  // A socket that has gone must never come back as a member: nothing would ever take it away.
  if (socket.nookGone || socket.destroyed) return null
  let member = socket.nookRooms.get(room)
  if (member) return member
  let members = roomMembers.get(room)
  if (members?.size >= MAX_ROOM_SOCKETS || socket.nookRooms.size >= MAX_ROOMS_PER_SOCKET) return null
  if (!members) roomMembers.set(room, (members = new Set()))
  member = { socket, room, single, state: null, streaming: false, held: [], heldBytes: 0 }
  members.add(member)
  socket.nookRooms.set(room, member)
  return member
}

function part(member) {
  const members = roomMembers.get(member.room)
  members?.delete(member)
  if (members?.size === 0) roomMembers.delete(member.room)
  member.socket.nookRooms.delete(member.room)
  if (member.state) gone(member.room, member.state.id)
}

/** A session has no socket here any more. It has left unless another socket here still holds it. */
function gone(room, id) {
  if (holdsHere(room, id)) return
  if (!holds(room, id)) toRoom(room, { t: 'left', id })
  emitLive({ room, kind: 'left', id })
}

async function stream(member, from, live) {
  member.streaming = true
  member.held = []
  member.heldBytes = 0
  let cursor = from
  try {
    for (;;) {
      // The next page is read only once the last one is mostly out: a page that does not read
      // keeps one page here, not the whole room.
      await drained(member.socket)
      if (member.socket.destroyed) return
      const page = await since(member.room, cursor)
      if (page.lines.length || !page.more) {
        deliver(member, { t: 'page', at: page.at, lines: page.lines, more: page.more }, false)
      }
      cursor = page.at
      if (!page.more) break
    }
    if (live) {
      for (const other of roomMembers.get(member.room) ?? []) {
        if (other !== member && other.state && fresh(other.state)) deliver(member, { t: 'sig', d: other.state.d }, false)
      }
      for (const session of remoteSessions.get(member.room)?.values() ?? []) {
        if (fresh(session)) deliver(member, { t: 'sig', d: session.d }, false)
      }
      deliver(member, hereNow(member.room), false)
      const top = await newest(member.room)
      // `top` lets a device that kept lines see that this server holds fewer: it was started over.
      // `at` is what was sent, not `top`: a line newer than that is held here, and goes out next.
      deliver(member, { t: 'live', at: cursor, top }, false)
    }
  } finally {
    member.streaming = false
    for (const frame of member.held) if (!member.socket.destroyed) member.socket.write(frame)
    member.held = []
    member.heldBytes = 0
  }
}

async function onMessage(socket, single, payload) {
  // Frames that came in with the close are handled after it, and the socket is gone by then.
  if (socket.nookGone || socket.destroyed) return
  let message
  try {
    message = JSON.parse(payload.toString('utf8'))
  } catch {
    return
  }
  const room = single ?? message?.room
  if (typeof room !== 'string' || !ROOM.test(room)) return
  const isSingle = single !== null

  if (message.t === 'leave') {
    // Only the newest rooms left are kept: a socket can leave rooms it never joined.
    if (socket.nookLeft.size >= MAX_ROOMS_PER_SOCKET) socket.nookLeft.delete(socket.nookLeft.values().next().value)
    socket.nookLeft.add(room)
    const member = socket.nookRooms.get(room)
    if (member) part(member)
    return
  }
  // After a leave, only a hello comes back in. A last announce that was on its way would
  // have the session back, on a socket that stays open, and nothing would take it away.
  if (message.t === 'hello' || message.t === 'get') socket.nookLeft.delete(room)
  else if (socket.nookLeft.has(room)) return

  const member = join(socket, room, isSingle)
  if (!member) {
    const refusal = { t: 'nack', code: 'full', message: 'Too many connections.' }
    socket.write(textFrame(isSingle ? refusal : { ...refusal, room }))
    return
  }

  switch (message.t) {
    case 'hello':
    case 'get': {
      const from = Math.max(0, Math.floor(Number(message.from)) || 0)
      await stream(member, from, message.t === 'hello')
      return
    }
    case 'put': {
      const id = String(message.id ?? '').slice(0, 64)
      if (!(await mayWrite(room, message.w))) {
        deliver(member, { t: 'nack', id, code: 'wrong_token', message: 'That is not the write token this space was claimed with.' })
        return
      }
      const lines = (Array.isArray(message.lines) ? message.lines : []).filter(
        (e) => typeof e === 'string' && e.length > 0 && e.length <= MAX_LINE,
      )
      const fresh = await append(room, lines)
      const at = fresh.length ? fresh[fresh.length - 1].seq : await newest(room)
      deliver(member, { t: 'ack', id, at })
      return
    }
    case 'sig': {
      if (typeof message.d !== 'string' || message.d.length > MAX_SIGNAL) return
      if (!mayRelay(socket, message.d.length)) return
      toRoom(room, { t: 'sig', d: message.d }, member)
      emitLive({ room, kind: 'sig', d: message.d })
      return
    }
    case 'state': {
      if (typeof message.d !== 'string' || message.d.length > MAX_SIGNAL) return
      if (typeof message.id !== 'string' || !SESSION_ID.test(message.id)) return
      if (!mayRelay(socket, message.d.length)) return
      const was = member.state?.id
      member.state = { id: message.id, d: message.d, at: Date.now() }
      if (was && was !== message.id) gone(room, was)
      toRoom(room, { t: 'sig', d: message.d }, member)
      emitLive({ room, kind: 'state', id: message.id, d: message.d })
      return
    }
    case 'who': {
      deliver(member, hereNow(room))
      return
    }
    default:
      return
  }
}

// Whoever wrote them gets them too: the next line's number covers theirs, and their device would
// never ask for it again.
kept.on('lines', (room, rows) => {
  if (!roomMembers.has(room)) return
  toRoom(room, { t: 'ev', at: rows[rows.length - 1].seq, lines: rows.map((r) => r.body) })
})

/** Open sockets from each address. */
const perAddress = new Map()

function open(req, socket, single, address) {
  const key = req.headers['sec-websocket-key']
  const accept = createHash('sha1').update(key + WS_MAGIC).digest('base64')
  socket.write(
    'HTTP/1.1 101 Switching Protocols\r\n' +
      'Upgrade: websocket\r\n' +
      'Connection: Upgrade\r\n' +
      `Sec-WebSocket-Accept: ${accept}\r\n\r\n`,
  )
  socket.setNoDelay(true)
  socket.nookAlive = true
  socket.nookPing = null
  socket.nookRooms = new Map()
  socket.nookLeft = new Set()
  socket.nookBudget = SIGNAL_BURST
  socket.nookBudgetAt = Date.now()
  socket.nookFlushed = 0
  socket.nookFlushedAt = Date.now()
  sockets.add(socket)
  perAddress.set(address, (perAddress.get(address) ?? 0) + 1)

  const away = () => {
    if (socket.nookGone) return
    socket.nookGone = true
    sockets.delete(socket)
    const left = (perAddress.get(address) ?? 1) - 1
    if (left > 0) perAddress.set(address, left)
    else perAddress.delete(address)
    for (const member of socket.nookRooms.values()) part(member)
  }
  const goodbye = (code) => {
    try {
      const reason = Buffer.alloc(2)
      reason.writeUInt16BE(code, 0)
      socket.write(wsFrame(8, reason))
    } catch {
      /* already gone */
    }
    away()
    socket.destroy()
  }

  // One message at a time per connection, so a page is never interleaved with an ack.
  let queue = Promise.resolve()

  // RFC 6455: a client frame is always masked. Fragmented frames are refused.
  let held = Buffer.alloc(0)
  let pending = []
  let pendingBytes = 0
  let need = 2
  socket.on('data', (chunk) => {
    pending.push(chunk)
    pendingBytes += chunk.length
    if (held.length + pendingBytes < need) return
    held = held.length === 0 && pending.length === 1 ? chunk : Buffer.concat([held, ...pending])
    pending = []
    pendingBytes = 0
    for (;;) {
      need = 2
      if (held.length < need) return
      const fin = (held[0] & 0x80) !== 0
      const opcode = held[0] & 0x0f
      const masked = (held[1] & 0x80) !== 0
      let len = held[1] & 0x7f
      let at = 2
      if (len === 126) {
        need = at + 2
        if (held.length < need) return
        len = held.readUInt16BE(at)
        at += 2
      } else if (len === 127) {
        need = at + 8
        if (held.length < need) return
        const big = held.readBigUInt64BE(at)
        if (big > BigInt(MAX_FRAME)) return goodbye(1009)
        len = Number(big)
        at += 8
      }
      if (len > MAX_FRAME) return goodbye(1009)
      if (!masked) return goodbye(1002)
      need = at + 4 + len
      if (held.length < need) return
      const mask = held.subarray(at, at + 4)
      const payload = held.subarray(at + 4, need)
      for (let i = 0; i < payload.length; i++) payload[i] ^= mask[i & 3]
      held = held.subarray(need)

      if (opcode === 8) return goodbye(1000)
      if (opcode === 9) {
        socket.write(wsFrame(10, payload))
        continue
      }
      if (opcode === 10) {
        // Only a pong that gives back the ping's own bytes counts (RFC 6455 5.5.3), as a browser's
        // does: one sent unasked would keep alive a socket that reads nothing.
        if (socket.nookPing && payload.equals(socket.nookPing)) {
          socket.nookPing = null
          socket.nookAlive = true
        }
        continue
      }
      if (opcode !== 1 || !fin) return goodbye(1003)
      queue = queue.then(() => onMessage(socket, single, payload)).catch((err) => console.error('[nook]', err))
    }
  })

  socket.on('close', away)
  // The HTTP server keeps half-closed sockets. A page that hung up is gone: it must not count
  // against its address until the next ping finds it.
  socket.on('end', () => {
    away()
    socket.destroy()
  })
  socket.on('error', () => {
    away()
    socket.destroy()
  })
}

export function upgrade(req, socket) {
  const path = (req.url ?? '').split('?')[0]
  const many = path === '/api/v1/socket'
  const one = /^\/api\/v1\/spaces\/([0-9a-f]{32})\/socket$/.exec(path)
  const key = req.headers['sec-websocket-key']
  if ((!many && !one) || typeof key !== 'string' || !/websocket/i.test(String(req.headers.upgrade ?? ''))) {
    socket.write('HTTP/1.1 400 Bad Request\r\n\r\n')
    socket.destroy()
    return
  }
  if (!originAllowed(req.headers.origin)) {
    socket.write('HTTP/1.1 403 Forbidden\r\n\r\n')
    socket.destroy()
    return
  }
  const address = addressOf(req)
  if ((perAddress.get(address) ?? 0) >= MAX_IP_SOCKETS) {
    socket.write('HTTP/1.1 429 Too Many Requests\r\n\r\n')
    socket.destroy()
    return
  }
  open(req, socket, one ? one[1] : null, address)
}

export function closeAll() {
  for (const socket of sockets) socket.destroy()
}

/** Takes off every session that has not said it is here for a while, here and from the peers. */
function dropStale() {
  const now = Date.now()
  for (const [room, members] of roomMembers) {
    for (const member of members) {
      if (!member.state || fresh(member.state, now)) continue
      const { id } = member.state
      member.state = null
      gone(room, id)
    }
  }
  for (const [room, sessions] of remoteSessions) {
    for (const [key, session] of sessions) {
      if (fresh(session, now)) continue
      sessions.delete(key)
      if (!holds(room, session.id)) toRoom(room, { t: 'left', id: session.id })
    }
    if (sessions.size === 0) remoteSessions.delete(room)
  }
}

setInterval(() => {
  dropStale()
  const now = Date.now()
  for (const socket of sockets) {
    if (!socket.nookAlive) {
      socket.destroy()
      continue
    }
    // Bytes waiting, and none of them taken for a while: a page that stopped reading.
    const flushed = socket.bytesWritten - socket.writableLength
    if (socket.writableLength === 0 || flushed > socket.nookFlushed) {
      socket.nookFlushed = flushed
      socket.nookFlushedAt = now
    } else if (now - socket.nookFlushedAt > STUCK_MS) {
      socket.destroy()
      continue
    }
    socket.nookAlive = false
    socket.nookPing = randomBytes(8)
    try {
      socket.write(wsFrame(9, socket.nookPing))
    } catch {
      socket.destroy()
    }
  }
}, PING_MS).unref()
