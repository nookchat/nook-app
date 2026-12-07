import { mkdir, readFile, stat, writeFile } from 'node:fs/promises'
import path from 'node:path'
import { fromBase64Url, toBase64Url } from '../../src/bytes'
import { MAX_FILES, type Attachment } from '../../src/store/log'

/** Plain bytes in each sealed piece: the same as the app's, so its readers open them alike. */
const CHUNK_BYTES = 256 * 1024
const IV_BYTES = 12
const TAG_BYTES = 16
const DEFAULT_MAX_BYTES = 100 * 1024 * 1024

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

/** Piece by piece: an IV, then the sealed piece with its tag. The layout of src/net/files.ts. */
async function sealPieces(key: CryptoKey, bytes: Uint8Array): Promise<Uint8Array> {
  const count = Math.max(1, Math.ceil(bytes.length / CHUNK_BYTES))
  const parts: Uint8Array[] = []
  for (let i = 0; i < count; i++) {
    const plain = bytes.subarray(i * CHUNK_BYTES, (i + 1) * CHUNK_BYTES)
    const iv = crypto.getRandomValues(new Uint8Array(IV_BYTES))
    const box = await crypto.subtle.encrypt(
      { name: 'AES-GCM', iv: iv as BufferSource, additionalData: pieceLabel(i, i === count - 1) as BufferSource },
      key,
      plain as BufferSource,
    )
    parts.push(iv, new Uint8Array(box))
  }
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0))
  let at = 0
  for (const p of parts) {
    out.set(p, at)
    at += p.length
  }
  return out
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
    const bytes = new Uint8Array(await readFile(file))
    const key = await crypto.subtle.generateKey({ name: 'AES-GCM', length: 256 }, true, ['encrypt', 'decrypt'])
    const sealed = await sealPieces(key, bytes)
    const res = await fetch(`${server.replace(/\/+$/, '')}/api/v1/spaces/${room}/files`, {
      method: 'POST',
      headers: { 'content-type': 'application/octet-stream', 'x-nook-write': write },
      body: sealed as BodyInit,
    }).catch((err: unknown) => {
      throw new Error(`Could not reach the Nook server at ${server}: ${String((err as Error)?.message ?? err)}`)
    })
    const body = (await res.json().catch(() => ({}))) as { id?: string; error?: { message?: string } }
    if (!res.ok || typeof body.id !== 'string') {
      throw new Error(`The server would not take ${path.basename(file)}: ${body.error?.message ?? res.status}`)
    }
    const name = path.basename(file)
    const attachment: Attachment = {
      id: body.id,
      name,
      type: typeOf(name),
      size: bytes.length,
      key: toBase64Url(new Uint8Array(await crypto.subtle.exportKey('raw', key))),
      chunk: CHUNK_BYTES,
    }
    const size = attachment.type.startsWith('image/') ? pictureSize(bytes) : null
    if (size && size.w > 0 && size.h > 0) {
      attachment.w = size.w
      attachment.h = size.h
    }
    out.push(attachment)
  }
  return out
}

async function openSealed(keyText: string, sealed: Uint8Array, chunk: number | undefined, size: number): Promise<Uint8Array> {
  const key = await crypto.subtle.importKey('raw', fromBase64Url(keyText) as BufferSource, 'AES-GCM', false, ['decrypt'])
  // An older file is sealed whole: one IV, then one box.
  if (!chunk) {
    const plain = await crypto.subtle.decrypt({ name: 'AES-GCM', iv: sealed.subarray(0, IV_BYTES) as BufferSource }, key, sealed.subarray(IV_BYTES) as BufferSource)
    return new Uint8Array(plain)
  }
  const count = Math.max(1, Math.ceil(size / chunk))
  const out = new Uint8Array(size)
  let at = 0
  for (let i = 0; i < count; i++) {
    const plainLength = i < count - 1 ? chunk : size - i * chunk
    const iv = sealed.subarray(at, at + IV_BYTES)
    const box = sealed.subarray(at + IV_BYTES, at + IV_BYTES + plainLength + TAG_BYTES)
    if (box.length !== plainLength + TAG_BYTES) throw new Error('The file arrived cut short.')
    const plain = await crypto.subtle.decrypt(
      { name: 'AES-GCM', iv: iv as BufferSource, additionalData: pieceLabel(i, i === count - 1) as BufferSource },
      key,
      box as BufferSource,
    )
    out.set(new Uint8Array(plain), i * chunk)
    at += IV_BYTES + plainLength + TAG_BYTES
  }
  return out
}

/** Fetches a file from the space's server, opens it, and writes it to a folder on this computer. */
export async function downloadFile(server: string, room: string, file: Attachment, folder: string): Promise<string> {
  const res = await fetch(`${server.replace(/\/+$/, '')}/api/v1/spaces/${room}/files/${file.id}`).catch((err: unknown) => {
    throw new Error(`Could not reach the Nook server at ${server}: ${String((err as Error)?.message ?? err)}`)
  })
  if (!res.ok) throw new Error(`The server answered ${res.status} for ${file.name}.`)
  const plain = await openSealed(file.key, new Uint8Array(await res.arrayBuffer()), file.chunk, file.size)
  const dir = path.resolve(folder.replace(/^~(?=$|\/)/, process.env.HOME ?? '~'))
  await mkdir(dir, { recursive: true })
  // The name comes from somebody else: no folders in it, so it stays in the folder asked for.
  const base = path.basename(file.name).replace(/^\.+/, '') || 'file'
  const ext = path.extname(base)
  const stem = base.slice(0, base.length - ext.length)
  let target = path.join(dir, base)
  for (let n = 2; await stat(target).then(() => true, () => false); n++) target = path.join(dir, `${stem} (${n})${ext}`)
  await writeFile(target, plain)
  return target
}
