import { cleanGains, isFlat, type Gains } from './eq'

const KEY = 'nook.volume.v1'
export const VOLUMES_CHANGED = 'nook:volumes'
/** Twice as loud as they send it: past 1 the voice goes through a gain. */
export const LOUDEST = 2

interface Saved {
  level: Record<string, number>
  muted: Record<string, boolean>
  /** Each person's equalizer: five band gains in dB. */
  eq: Record<string, number[]>
}

function load(): Saved {
  try {
    const raw = JSON.parse(localStorage.getItem(KEY) ?? '{}') as Partial<Saved>
    return { level: raw.level ?? {}, muted: raw.muted ?? {}, eq: raw.eq ?? {} }
  } catch {
    return { level: {}, muted: {}, eq: {} }
  }
}

function save(next: Saved): void {
  try {
    localStorage.setItem(KEY, JSON.stringify(next))
  } catch {
    /* for this visit only */
  }
  window.dispatchEvent(new Event(VOLUMES_CHANGED))
}

function levelIn(saved: Saved, key: string): number {
  const level = saved.level[key]
  return typeof level === 'number' && level >= 0 && level <= LOUDEST ? level : 1
}

export function volumeFor(key: string): number {
  return levelIn(load(), key)
}

export function mutedFor(key: string): boolean {
  return load().muted[key] === true
}

export function heardAt(key: string): number {
  const saved = load()
  return saved.muted[key] === true ? 0 : levelIn(saved, key)
}

export function setVolumeFor(key: string, level: number): void {
  const saved = load()
  saved.level[key] = Math.min(LOUDEST, Math.max(0, level))
  save(saved)
}

export function setMutedFor(key: string, muted: boolean): void {
  const saved = load()
  if (muted) saved.muted[key] = true
  else delete saved.muted[key]
  save(saved)
}

export function eqFor(key: string): Gains {
  return cleanGains(load().eq[key])
}

export function setEqFor(key: string, gains: readonly number[]): void {
  const saved = load()
  const clean = cleanGains(gains)
  if (isFlat(clean)) delete saved.eq[key]
  else saved.eq[key] = clean.map((g) => Math.round(g * 10) / 10)
  save(saved)
}
