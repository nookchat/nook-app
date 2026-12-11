import { BANDS, EQ_RANGE, PRESETS, sameGains, type Gains } from '../net/eq'
import { h } from './dom'

/**
 * An equalizer to change: the ready-made settings, then a slider for each band. `get` reads the
 * gains as kept, and `set` keeps new ones; each change is heard at once.
 */
export function eqEditor(get: () => Gains, set: (gains: Gains) => void, compact = false): HTMLElement {
  const chips = h('div', { class: 'eq-presets row wrap' })
  const rows: { input: HTMLInputElement; shown: HTMLElement }[] = []
  const say = (g: number): string => (Math.abs(g) < 0.05 ? '0 dB' : `${g > 0 ? '+' : ''}${g.toFixed(1)} dB`)

  const paint = (): void => {
    const gains = get()
    chips.querySelectorAll<HTMLButtonElement>('button').forEach((b, i) => b.classList.toggle('on', sameGains(gains, PRESETS[i].gains)))
    rows.forEach((row, i) => {
      row.input.value = String(gains[i])
      row.shown.textContent = say(gains[i])
    })
  }

  for (const preset of PRESETS) {
    const chip = h('button', { class: 'eq-preset', text: preset.name, type: 'button' })
    chip.addEventListener('click', (ev) => {
      ev.stopPropagation()
      set([...preset.gains] as Gains)
      paint()
    })
    chips.append(chip)
  }

  const bands = h('div', { class: 'eq-bands stack tight' })
  BANDS.forEach((band, i) => {
    const input = h('input', { type: 'range', ariaLabel: `${band.name} gain` }) as HTMLInputElement
    input.min = String(-EQ_RANGE)
    input.max = String(EQ_RANGE)
    input.step = '0.5'
    const shown = h('span', { class: 'tiny faint eq-value' })
    input.addEventListener('input', () => {
      const next = [...get()] as Gains
      next[i] = Number(input.value)
      set(next)
      shown.textContent = say(next[i])
      paint()
    })
    // Double click puts a band back to flat.
    input.addEventListener('dblclick', () => {
      const next = [...get()] as Gains
      next[i] = 0
      set(next)
      paint()
    })
    const hz = band.freq >= 1000 ? `${band.freq / 1000}k` : String(band.freq)
    rows.push({ input, shown })
    bands.append(
      h('label', { class: 'eq-band' }, [
        h('span', { class: 'eq-band-name' }, [h('span', { text: band.name }), h('span', { class: 'tiny faint', text: ` ${hz}Hz` })]),
        input,
        shown,
      ]),
    )
  })
  paint()
  return h('div', { class: `eq-editor stack tight${compact ? ' compact' : ''}` }, [chips, bands])
}
