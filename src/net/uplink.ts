export type UplinkSource = 'default' | 'browser-hint' | 'measured'

export interface UplinkEstimate {
  kbps: number
  source: UplinkSource
}

const MIN_KBPS = 800
const MAX_KBPS = 25_000
const DEFAULT_KBPS = 6000

interface NetworkInformation {
  effectiveType?: string
  saveData?: boolean
  type?: string
}

function networkInformation(): NetworkInformation | null {
  const nav = navigator as Navigator & {
    connection?: NetworkInformation
    mozConnection?: NetworkInformation
    webkitConnection?: NetworkInformation
  }
  return nav.connection ?? nav.mozConnection ?? nav.webkitConnection ?? null
}

function clamp(kbps: number): number {
  return Math.max(MIN_KBPS, Math.min(MAX_KBPS, Math.round(kbps)))
}

/**
 * The hints describe the downlink, never the uplink, so they only spot a clearly small connection.
 * The numeric `downlink` is ignored: on a fresh page it often reads far below the truth.
 */
export function initialUplink(): UplinkEstimate {
  const c = networkInformation()
  if (!c) return { kbps: DEFAULT_KBPS, source: 'default' }
  if (c.saveData) return { kbps: 1500, source: 'browser-hint' }
  const type = c.effectiveType ?? ''
  if (type === 'slow-2g' || type === '2g') return { kbps: MIN_KBPS, source: 'browser-hint' }
  if (type === '3g') return { kbps: 2500, source: 'browser-hint' }
  if (c.type === 'cellular') return { kbps: 4000, source: 'browser-hint' }
  return { kbps: DEFAULT_KBPS, source: 'browser-hint' }
}

export interface Observation {
  /** What the encoders would use if the budget were unlimited. */
  demandKbps: number
  sendingKbps: number
  /** What WebRTC reports the path will carry, summed over the viewers. 0 when the browser does not say. */
  availableKbps: number
  /**
   * The loss of the viewer who loses least. A full upload loses on every path, so one viewer on bad
   * wifi must not make the picture worse for everybody else.
   */
  lossPct: number
  /** The packets behind lossPct. One lost packet of thirty, from a still screen, is no news. */
  packets: number
}

/** Under one sample apart, so a clean stream can grow at each sample. */
const SETTLE_MS = 1500
/** Each step up, with no loss. A cut to the floor is back at full quality in about 15 seconds. */
const STEP_UP = 1.3
const CONGESTED_SAMPLES = 2
const LOSSY_PCT = 5
const CLEAN_PCT = 2
/** Fewer packets than this in a sample, about a megabit a second, say nothing about loss. */
const MIN_PACKETS = 150
/** One cut takes away at most this much of the budget, however little was being sent. */
const MOST_CUT = 0.3

export class UplinkMeter {
  private kbps: number
  private src: UplinkSource
  private congested = 0
  private lastChange = 0

  constructor(initial: UplinkEstimate = initialUplink()) {
    this.kbps = initial.kbps
    this.src = initial.source
  }

  get estimateKbps(): number {
    return this.kbps
  }

  get source(): UplinkSource {
    return this.src
  }

  /** True when the estimate moved. */
  observe(o: Observation, now = Date.now()): boolean {
    if (o.sendingKbps <= 0) return false
    const counted = o.packets >= MIN_PACKETS

    if (counted && o.lossPct > LOSSY_PCT) {
      this.congested += 1
      if (this.congested < CONGESTED_SAMPLES) return false
      this.congested = 0
      // A step down, never a fall to what a still screen happened to send.
      const next = clamp(Math.max(o.sendingKbps * 0.85, this.kbps * (1 - MOST_CUT)))
      if (next >= this.kbps) return false
      this.moveTo(next, now)
      return true
    }
    this.congested = 0
    if (counted && o.lossPct > CLEAN_PCT) return false

    // Grow only when the budget is what holds the picture back: the picture wants more, and what
    // goes out is near the budget. A still screen sends little and proves nothing.
    if (o.demandKbps <= this.kbps * 0.9) return false
    if (o.sendingKbps < this.kbps * 0.6) return false
    if (now - this.lastChange < SETTLE_MS) return false
    // The path says it carries clearly less than the budget: wait.
    if (o.availableKbps > 0 && o.availableKbps < this.kbps * 0.9) return false

    // The browser's figure stays near what is sent, so it cannot be the only way up. With no loss
    // a step a little past it is safe, and that is how a budget cut by loss comes back. Firefox
    // gives no figure at all.
    const probe = o.availableKbps > 0 ? Math.min(this.kbps * STEP_UP, o.availableKbps * 1.2) : this.kbps * STEP_UP
    const next = clamp(Math.min(this.kbps * 1.5, Math.max(o.availableKbps, probe)))
    if (next <= this.kbps) return false
    this.moveTo(next, now)
    return true
  }

  private moveTo(kbps: number, now: number): void {
    this.kbps = kbps
    this.src = 'measured'
    this.lastChange = now
  }
}
