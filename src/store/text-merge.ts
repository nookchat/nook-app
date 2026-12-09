/**
 * Text that two people change at once. A change is a list of hunks against the text it started
 * from: [from, to, text] puts text in place of base.slice(from, to). Places are UTF-16 offsets,
 * and a hunk never cuts a surrogate pair in two.
 */
export type Hunk = [from: number, to: number, text: string]

/** More work than this, in steps of the diff, and the changed middle is one hunk. */
const MAX_DIFF_WORK = 4_000_000
/** Hunks this close are one, so a word changed for another is not a scatter of letters. */
const JOIN_GAP = 2

const isHigh = (c: number): boolean => c >= 0xd800 && c <= 0xdbff
const isLow = (c: number): boolean => c >= 0xdc00 && c <= 0xdfff

/** The hunks that turn a into b, in order, none touching another. */
export function diffText(a: string, b: string): Hunk[] {
  if (a === b) return []
  const max = Math.min(a.length, b.length)
  let start = 0
  while (start < max && a.charCodeAt(start) === b.charCodeAt(start)) start++
  if (start > 0 && isHigh(a.charCodeAt(start - 1))) start--
  let endA = a.length
  let endB = b.length
  while (endA > start && endB > start && a.charCodeAt(endA - 1) === b.charCodeAt(endB - 1)) {
    endA--
    endB--
  }
  if (endA < a.length && isLow(a.charCodeAt(endA))) {
    endA++
    endB++
  }
  if (endA === start || endB === start) return [[start, endA, b.slice(start, endB)]]
  const ta = Array.from(a.slice(start, endA))
  const tb = Array.from(b.slice(start, endB))
  const runs = matches(ta, tb)
  if (!runs) return [[start, endA, b.slice(start, endB)]]
  // Where each token starts, in UTF-16 units from the start of the middle.
  const at = (tokens: string[]): number[] => {
    const out = new Array<number>(tokens.length + 1)
    out[0] = 0
    for (let i = 0; i < tokens.length; i++) out[i + 1] = out[i] + tokens[i].length
    return out
  }
  const offA = at(ta)
  const offB = at(tb)
  const midB = b.slice(start, endB)
  const hunks: Hunk[] = []
  let pa = 0
  let pb = 0
  const push = (toA: number, toB: number): void => {
    if (toA === pa && toB === pb) return
    const from = start + offA[pa]
    const to = start + offA[toA]
    const text = midB.slice(offB[pb], offB[toB])
    const last = hunks[hunks.length - 1]
    if (last && from - last[1] <= JOIN_GAP) {
      last[2] += a.slice(last[1], from) + text
      last[1] = to
    } else {
      hunks.push([from, to, text])
    }
  }
  for (const [x, y, len] of runs) {
    push(x, y)
    pa = x + len
    pb = y + len
  }
  push(ta.length, tb.length)
  return hunks
}

/**
 * The runs the two have in common, [x, y, length], in order: Myers' diff. Null when it would take
 * too long, as for two texts with nothing in common.
 */
function matches(a: string[], b: string[]): [number, number, number][] | null {
  const n = a.length
  const m = b.length
  const most = n + m
  const off = most + 1
  const v = new Int32Array(2 * most + 3)
  const trace: Int32Array[] = []
  let end = -1
  for (let d = 0; d <= most; d++) {
    if (d * (n + m) > MAX_DIFF_WORK) return null
    for (let k = -d; k <= d; k += 2) {
      let x = k === -d || (k !== d && v[off + k - 1] < v[off + k + 1]) ? v[off + k + 1] : v[off + k - 1] + 1
      let y = x - k
      while (x < n && y < m && a[x] === b[y]) {
        x++
        y++
      }
      v[off + k] = x
      if (x >= n && y >= m) {
        end = d
        break
      }
    }
    trace.push(v.slice(off - d, off + d + 1))
    if (end >= 0) break
  }
  const runs: [number, number, number][] = []
  let x = n
  let y = m
  for (let d = end; d > 0; d--) {
    const prev = trace[d - 1]
    const k = x - y
    const down = k === -d || (k !== d && prev[k - 1 + d - 1] < prev[k + 1 + d - 1])
    const pk = down ? k + 1 : k - 1
    const px = prev[pk + d - 1]
    const py = px - pk
    const sx = down ? px : px + 1
    const sy = down ? py + 1 : py
    if (x > sx) runs.push([sx, sy, x - sx])
    x = px
    y = py
  }
  if (x > 0) runs.push([0, 0, x])
  return runs.reverse()
}

/** The text with the hunks put in. Null when they do not fit it. */
export function applyHunks(base: string, hunks: readonly Hunk[]): string | null {
  let out = ''
  let pos = 0
  for (const [from, to, text] of hunks) {
    if (from < pos || to < from || to > base.length) return null
    out += base.slice(pos, from) + text
    pos = to
  }
  return out + base.slice(pos)
}

/** Hunks as they came over the wire, or null when they are not hunks for a text this long. */
export function cleanHunks(raw: unknown, length: number, most: number): Hunk[] | null {
  if (!Array.isArray(raw) || raw.length > most) return null
  const out: Hunk[] = []
  let pos = 0
  for (const h of raw) {
    if (!Array.isArray(h) || h.length !== 3) return null
    const [from, to, text] = h
    if (!Number.isInteger(from) || !Number.isInteger(to) || typeof text !== 'string') return null
    if (from < pos || to < from || to > length) return null
    out.push([from, to, text])
    pos = to
  }
  return out
}

/**
 * Both changes to base in one text: `ours` was there first, `theirs` came after it. Changes in
 * different places both go in. Where they meet, what either took out stays out, and what either
 * wrote goes in, ours first, so nobody's typing is lost. The same three texts always give the
 * same result, on every device.
 */
export function mergeText(base: string, ours: string, theirs: string): string {
  if (ours === theirs || theirs === base) return ours
  if (ours === base) return theirs
  type Side = { h: Hunk; side: 0 | 1 }
  const all: Side[] = [
    ...diffText(base, ours).map((h): Side => ({ h, side: 0 })),
    ...diffText(base, theirs).map((h): Side => ({ h, side: 1 })),
  ].sort((x, y) => x.h[0] - y.h[0] || x.h[1] - x.h[0] - (y.h[1] - y.h[0]) || x.side - y.side)
  let out = ''
  let pos = 0
  let i = 0
  while (i < all.length) {
    const group = [all[i]]
    const from = all[i].h[0]
    let to = all[i].h[1]
    i++
    while (i < all.length) {
      const [f, t] = all[i].h
      // Overlapping, or both writing at the very same place.
      if (!(f < to || (f === to && from === to && f === t))) break
      group.push(all[i])
      to = Math.max(to, t)
      i++
    }
    out += base.slice(pos, from)
    pos = to
    const mine = group.filter((g) => g.side === 0).map((g) => g.h)
    const yours = group.filter((g) => g.side === 1).map((g) => g.h)
    const a = region(base, from, to, mine)
    if (!yours.length) {
      out += a
      continue
    }
    const b = region(base, from, to, yours)
    if (!mine.length || a === b) {
      out += b
      continue
    }
    out += union(base, from, to, [...mine, ...yours])
  }
  return out + base.slice(pos)
}

function region(base: string, from: number, to: number, hunks: Hunk[]): string {
  let out = ''
  let pos = from
  for (const [f, t, text] of hunks) {
    out += base.slice(pos, f) + text
    pos = t
  }
  return out + base.slice(pos, to)
}

/** base.slice(from, to) with what any hunk took out gone, and what each wrote at its start. */
function union(base: string, from: number, to: number, hunks: Hunk[]): string {
  const gone = new Uint8Array(to - from)
  for (const [f, t] of hunks) gone.fill(1, f - from, t - from)
  let out = ''
  for (let p = from; p <= to; p++) {
    for (const [f, , text] of hunks) if (f === p) out += text
    if (p < to && !gone[p - from]) out += base[p]
  }
  return out
}
