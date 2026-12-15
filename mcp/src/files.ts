import { randomBytes } from 'node:crypto'
import { mkdir, open, rename, rm, stat, type FileHandle } from 'node:fs/promises'
import http from 'node:http'
import https from 'node:https'
import path from 'node:path'
import { Readable } from 'node:stream'
import { pipeline } from 'node:stream/promises'
import { fromBase64Url, toBase64Url } from '../../src/bytes'
import { MAX_FILES, type Attachment } from '../../src/store/log'

/** Plain bytes in each sealed piece: the same as the app's, so its readers open them alike. */
const CHUNK_BYTES = 256 * 1024
const IV_BYTES = 12
const TAG_BYTES = 16
const DEFAULT_MAX_BYTES = 100 * 1024 * 1024
/** How much of a picture is read to find its size. */
const PICTURE_HEAD_BYTES = 4 * 1024 * 1024
/** An upload that moves nothing for this long has failed. */
const UPLOAD_IDLE_MS = 5 * 60 * 1000

const TYPES: Record<string, string> = {
  '.png': 'image/png',
  '.jpg': 'image/jpeg',
  '.jpeg': 'image/jpeg',
  '.gif': 'image/gif',
  '.webp': 'image/webp',
  '.svg': 'image/svg+xml',
  '.avif': 'image/avif',
  '.mp4': 'video/mp4',
  '.webm': 'video/webm',
  '.mov': 'video/quicktime',
  '.mp3': 'audio/mpeg',
  '.m4a': 'audio/mp4',
  '.wav': 'audio/wav',
  '.ogg': 'audio/ogg',
  '.pdf': 'application/pdf',
  '.zip': 'application/zip',
  '.json': 'application/json',
  '.txt': 'text/plain',
  '.md': 'text/markdown',
  '.csv': 'text/csv',
  '.html': 'text/html',
  '.js': 'text/javascript',
  '.ts': 'text/plain',
  '.py': 'text/x-python',
}

function typeOf(name: string): string {
  return TYPES[path.extname(name).toLowerCase()] ?? 'application/octet-stream'
}

/** Each piece's place, and whether it is the last, are bound in, as the app does. */
function pieceLabel(index: number, last: boolean): Uint8Array {
  const label = new Uint8Array(5)
  new DataView(label.buffer).setUint32(0, index)
  label[4] = last ? 1 : 0
  return label
}

const piecesIn = (size: number, chunk: number): number => Math.max(1, Math.ceil(size / chunk))

/** Reads exactly this many bytes from a place in the file. */
async function readAt(file: FileHandle, at: number, length: number): Promise<Uint8Array> {
  const out = new Uint8Array(length)
  let got = 0
  while (got < length) {
    const { bytesRead } = await file.read(out, got, length - got, at + got)
    if (bytesRead === 0) throw new Error('The file got shorter while it was being read.')
    got += bytesRead
  }
  return out
}

/**
 * Piece by piece: an IV, then the sealed piece with its tag. The layout of src/net/files.ts. Only
 * one piece is held at a time: a build of some hundred megabytes must not sit in memory.
 */
async function* sealPieces(key: CryptoKey, file: FileHandle, size: number): AsyncGenerator<Uint8Array> {
  const count = piecesIn(size, CHUNK_BYTES)
  for (let i = 0; i < count; i++) {
    const at = i * CHUNK_BYTES
    const plain = await readAt(file, at, Math.min(CHUNK_BYTES, size - at))
    const iv = crypto.getRandomValues(new Uint8Array(IV_BYTES))
    const box = await crypto.subtle.encrypt(
      { name: 'AES-GCM', iv: iv as BufferSource, additionalData: pieceLabel(i, i === count - 1) as BufferSource },
      key,
      plain as BufferSource,
    )
    yield iv
    yield new Uint8Array(box)
  }
}

/**
 * Posts a body as it is made. Not fetch: that sends a stream without its length, and the server
 * reads the length to refuse a file that is too large before it arrives.
 */
function postStream(
  url: string,
  headers: Record<string, string>,
  length: number,
  body: AsyncIterable<Uint8Array>,
): Promise<{ status: number; text: string }> {
  return new Promise((resolve, reject) => {
    const target = new URL(url)
    const source = Readable.from(body, { objectMode: false })
    let answered = false
    const req = (target.protocol === 'https:' ? https : http).request(
      target,
      { method: 'POST', headers: { ...headers, 'content-length': String(length) } },
      (res) => {
        answered = true
        const parts: Buffer[] = []
        res.on('data', (part: Buffer) => parts.push(part))
        res.on('error', reject)
        res.on('end', () => {
          resolve({ status: res.statusCode ?? 0, text: Buffer.concat(parts).toString('utf8') })
          // A refusal can come before the whole file went: the rest need not.
          if (!req.writableFinished) req.destroy()
        })
      },
    )
    req.setTimeout(UPLOAD_IDLE_MS, () => req.destroy(new Error('the upload stopped moving')))
    // Once the server answered, its answer counts, not the write it cut off.
    pipeline(source, req).catch((err: unknown) => {
      if (!answered) reject(err)
    })
  })
}

/** A picture's width and height from its header, for PNG, GIF, JPEG and WebP. */
function pictureSize(b: Uint8Array): { w: number; h: number } | null {
  const v = new DataView(b.buffer, b.byteOffset, b.byteLength)
  if (b.length > 24 && b[0] === 0x89 && b[1] === 0x50) return { w: v.getUint32(16), h: v.getUint32(20) }
  if (b.length > 10 && b[0] === 0x47 && b[1] === 0x49 && b[2] === 0x46) return { w: v.getUint16(6, true), h: v.getUint16(8, true) }
  if (b.length > 30 && b[0] === 0x52 && b[8] === 0x57 && b[9] === 0x45 && b[10] === 0x42 && b[11] === 0x50) {
    const kind = String.fromCharCode(b[12], b[13], b[14], b[15])
    if (kind === 'VP8 ') return { w: v.getUint16(26, true) & 0x3fff, h: v.getUint16(28, true) & 0x3fff }
    if (kind === 'VP8L') {
      const bits = v.getUint32(21, true)
      return { w: (bits & 0x3fff) + 1, h: ((bits >> 14) & 0x3fff) + 1 }
    }
    if (kind === 'VP8X') return { w: 1 + (b[24] | (b[25] << 8) | (b[26] << 16)), h: 1 + (b[27] | (b[28] << 8) | (b[29] << 16)) }
    return null
  }
  if (b.length > 4 && b[0] === 0xff && b[1] === 0xd8) {
    let at = 2
    while (at + 9 < b.length) {
      if (b[at] !== 0xff) return null
      const marker = b[at + 1]
      const len = v.getUint16(at + 2)
      // The start-of-frame markers carry the size; C4, C8 and CC are other things.
      if (marker >= 0xc0 && marker <= 0xcf && marker !== 0xc4 && marker !== 0xc8 && marker !== 0xcc) {
        return { w: v.getUint16(at + 7), h: v.getUint16(at + 5) }
      }
      at += 2 + len
    }
  }
  return null
}

async function largestFile(server: string): Promise<number> {
  try {
    const res = await fetch(`${server.replace(/\/+$/, '')}/api/v1/health`, { signal: AbortSignal.timeout(5000) })
    const body = (await res.json()) as { files?: { max?: number } }
    return typeof body.files?.max === 'number' ? body.files.max : DEFAULT_MAX_BYTES
  } catch {
    return DEFAULT_MAX_BYTES
  }
}

function readAnswer(text: string): { id?: string; error?: { message?: string } } {
  try {
    return (JSON.parse(text) ?? {}) as { id?: string; error?: { message?: string } }
  } catch {
    return {}
  }
}

/** Reads files from this computer, seals each under a new key, and puts it on the space's server. */
export async function uploadFiles(server: string, room: string, write: string, paths: string[]): Promise<Attachment[]> {
  if (paths.length > MAX_FILES) throw new Error(`At most ${MAX_FILES} files go with one message.`)
  const most = await largestFile(server)
  const out: Attachment[] = []
  for (const raw of paths) {
    const file = path.resolve(raw.replace(/^~(?=$|\/)/, process.env.HOME ?? '~'))
    const info = await stat(file).catch(() => null)
    if (!info?.isFile()) throw new Error(`No file at ${file}.`)
    if (info.size > most) throw new Error(`${path.basename(file)} is ${info.size} bytes. The server takes at most ${most}.`)
    const name = path.basename(file)
    const type = typeOf(name)
    const key = await crypto.subtle.generateKey({ name: 'AES-GCM', length: 256 }, true, ['encrypt', 'decrypt'])
    const handle = await open(file, 'r')
    try {
      const { size } = await handle.stat()
      const sealedSize = size + piecesIn(size, CHUNK_BYTES) * (IV_BYTES + TAG_BYTES)
      const res = await postStream(
        `${server.replace(/\/+$/, '')}/api/v1/spaces/${room}/files`,
        { 'content-type': 'application/octet-stream', 'x-nook-write': write },
        sealedSize,
        sealPieces(key, handle, size),
      ).catch((err: unknown) => {
        throw new Error(`Could not send ${name} to the Nook server at ${server}: ${String((err as Error)?.message ?? err)}`)
      })
      const body = readAnswer(res.text)
      if (res.status < 200 || res.status > 299 || typeof body.id !== 'string') {
        throw new Error(`The server would not take ${name}: ${body.error?.message ?? res.status}`)
      }
      const attachment: Attachment = {
        id: body.id,
        name,
        type,
        size,
        key: toBase64Url(new Uint8Array(await crypto.subtle.exportKey('raw', key))),
        chunk: CHUNK_BYTES,
      }
      const picture = type.startsWith('image/') ? pictureSize(await readAt(handle, 0, Math.min(size, PICTURE_HEAD_BYTES))) : null
      if (picture && picture.w > 0 && picture.h > 0) {
        attachment.w = picture.w
        attachment.h = picture.h
      }
      out.push(attachment)
    } finally {
      await handle.close()
    }
  }
  return out
}

/** Takes exact lengths from a body that arrives in parts of any length. */
class Pieces {
  private readonly parts: AsyncIterator<Uint8Array>
  private left: Uint8Array = new Uint8Array(0)

  constructor(body: AsyncIterable<Uint8Array>) {
    this.parts = body[Symbol.asyncIterator]()
  }

  async take(length: number): Promise<Uint8Array> {
    const out = new Uint8Array(length)
    let got = 0
    while (got < length) {
      if (this.left.length === 0) {
        const next = await this.parts.next()
        if (next.done) throw new Error('The file arrived cut short.')
        this.left = next.value
        continue
      }
      const some = this.left.subarray(0, length - got)
      out.set(some, got)
      got += some.length
      this.left = this.left.subarray(some.length)
    }
    return out
  }

  /** Lets go of the body, read to its end or not. */
  async drop(): Promise<void> {
    await this.parts.return?.()
  }
}

/** Opens a sealed body piece by piece, and writes each to the file as it opens. */
async function openInto(out: FileHandle, res: Response, file: Attachment): Promise<void> {
  const key = await crypto.subtle.importKey('raw', fromBase64Url(file.key) as BufferSource, 'AES-GCM', false, ['decrypt'])
  // An older file is sealed whole: one IV, then one box. It opens only in one go.
  if (!file.chunk) {
    const sealed = new Uint8Array(await res.arrayBuffer())
    const plain = await crypto.subtle.decrypt({ name: 'AES-GCM', iv: sealed.subarray(0, IV_BYTES) as BufferSource }, key, sealed.subarray(IV_BYTES) as BufferSource)
    await out.writeFile(new Uint8Array(plain))
    return
  }
  if (!res.body) throw new Error('The file arrived cut short.')
  const pieces = new Pieces(res.body as unknown as AsyncIterable<Uint8Array>)
  const count = piecesIn(file.size, file.chunk)
  try {
    for (let i = 0; i < count; i++) {
      const plainLength = i < count - 1 ? file.chunk : file.size - i * file.chunk
      const iv = await pieces.take(IV_BYTES)
      const box = await pieces.take(plainLength + TAG_BYTES)
      const plain = await crypto.subtle.decrypt(
        { name: 'AES-GCM', iv: iv as BufferSource, additionalData: pieceLabel(i, i === count - 1) as BufferSource },
        key,
        box as BufferSource,
      )
      await out.writeFile(new Uint8Array(plain))
    }
  } finally {
    await pieces.drop().catch(() => undefined)
  }
}

/** Fetches a file from the space's server, opens it, and writes it to a folder on this computer. */
export async function downloadFile(server: string, room: string, file: Attachment, folder: string): Promise<string> {
  const res = await fetch(`${server.replace(/\/+$/, '')}/api/v1/spaces/${room}/files/${file.id}`).catch((err: unknown) => {
    throw new Error(`Could not reach the Nook server at ${server}: ${String((err as Error)?.message ?? err)}`)
  })
  if (!res.ok) throw new Error(`The server answered ${res.status} for ${file.name}.`)
  const dir = path.resolve(folder.replace(/^~(?=$|\/)/, process.env.HOME ?? '~'))
  await mkdir(dir, { recursive: true })
  // The name comes from somebody else: no folders in it, so it stays in the folder asked for.
  const base = path.basename(file.name).replace(/^\.+/, '') || 'file'
  const ext = path.extname(base)
  const stem = base.slice(0, base.length - ext.length)
  // Under another name until every piece opened, so half a file never passes for the whole one.
  const part = path.join(dir, `.nook-${randomBytes(6).toString('hex')}.part`)
  try {
    const out = await open(part, 'wx')
    try {
      await openInto(out, res, file)
    } finally {
      await out.close()
    }
    let target = path.join(dir, base)
    for (let n = 2; await stat(target).then(() => true, () => false); n++) target = path.join(dir, `${stem} (${n})${ext}`)
    await rename(part, target)
    return target
  } catch (err) {
    await rm(part, { force: true })
    throw err
  }
}
