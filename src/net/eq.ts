// The equalizer: five bands, shelves at the ends and peaks between, for your own voice and for
// each person you hear. The native app (native/crates/nook-media/src/dsp.rs) has the same bands
// and presets, and both keep the gains in the same places.

/** The middle of each band, and its name. */
export const BANDS = [
  { freq: 80, name: 'Bass' },
  { freq: 300, name: 'Low mids' },
  { freq: 1000, name: 'Mids' },
  { freq: 3500, name: 'Presence' },
  { freq: 10_000, name: 'Air' },
] as const

/** Each band goes this far up or down, in dB. */
export const EQ_RANGE = 12

export type Gains = [number, number, number, number, number]

export const FLAT: Gains = [0, 0, 0, 0, 0]

export const PRESETS: { name: string; gains: Gains }[] = [
  { name: 'Flat', gains: [0, 0, 0, 0, 0] },
  { name: 'Voice clarity', gains: [-3, -2, 0, 4, 2] },
  { name: 'Bass boost', gains: [7, 2, 0, 0, 0] },
  { name: 'Warm', gains: [3, 2, 0, -2, -3] },
  { name: 'Bright', gains: [-2, 0, 0, 3, 5] },
  { name: 'Less hiss', gains: [0, 0, 0, -2, -9] },
  { name: 'Less boom', gains: [-8, -3, 0, 0, 0] },
]

export function isFlat(gains: readonly number[]): boolean {
  return gains.every((g) => Math.abs(g) < 0.05)
}

/** Five numbers, each within the range; anything else is flat. */
export function cleanGains(raw: unknown): Gains {
  const out: Gains = [0, 0, 0, 0, 0]
  if (Array.isArray(raw)) {
    for (let i = 0; i < 5; i++) {
      const v = raw[i]
      out[i] = typeof v === 'number' && Number.isFinite(v) ? Math.max(-EQ_RANGE, Math.min(EQ_RANGE, v)) : 0
    }
  }
  return out
}

export function sameGains(a: readonly number[], b: readonly number[]): boolean {
  return a.every((g, i) => Math.abs(g - (b[i] ?? 0)) < 0.05)
}

export interface Equalizer {
  input: AudioNode
  output: AudioNode
  set(gains: readonly number[]): void
  stop(): void
}

/** The five filters in a line. Flat, they pass the sound as it is. */
export function buildEq(ctx: BaseAudioContext, gains: readonly number[]): Equalizer {
  const filters = BANDS.map((band, i) => {
    const f = ctx.createBiquadFilter()
    f.type = i === 0 ? 'lowshelf' : i === BANDS.length - 1 ? 'highshelf' : 'peaking'
    f.frequency.value = band.freq
    f.Q.value = 1
    return f
  })
  for (let i = 1; i < filters.length; i++) filters[i - 1].connect(filters[i])
  const set = (next: readonly number[]): void => {
    filters.forEach((f, i) => (f.gain.value = Math.max(-EQ_RANGE, Math.min(EQ_RANGE, next[i] ?? 0))))
  }
  set(gains)
  return {
    input: filters[0],
    output: filters[filters.length - 1],
    set,
    stop: () => {
      for (const f of filters) {
        try {
          f.disconnect()
        } catch {
          /* gone */
        }
      }
    },
  }
}
