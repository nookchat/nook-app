import { h } from './dom'
import { spaceHue } from './space-switcher'

/** Somebody else in the note, and where their cursor is in the text. */
export interface NoteCursor {
  /** Their public key: the person, the same on each of their devices. */
  key: string
  name: string
  /** Where their selection starts and ends. Below 0: in the note, with no cursor in the text. */
  start: number
  end: number
  /** When it last moved, by this device's clock. */
  movedAt: number
}

/** The name beside a cursor shows this long after it moves. */
const FLAG_FOR_MS = 3000

/** The textarea's styles that decide where each letter lands, copied to the copy of its text. */
const COPIED = [
  'boxSizing',
  'paddingTop',
  'paddingRight',
  'paddingBottom',
  'paddingLeft',
  'fontFamily',
  'fontSize',
  'fontWeight',
  'fontStyle',
  'fontVariantLigatures',
  'letterSpacing',
  'lineHeight',
  'tabSize',
  'textIndent',
  'textTransform',
  'wordSpacing',
] as const

/**
 * Other people's cursors and selections, drawn over a textarea. A textarea draws only its own
 * cursor, so an unseen copy of its text, laid out the same way, says where each place is.
 */
export class NoteCursors {
  /** Goes over the textarea, in a box with it. */
  readonly layer: HTMLElement
  private readonly source: HTMLTextAreaElement
  private readonly copy: HTMLElement
  private readonly words: Text
  private readonly marks: HTMLElement
  private cursors: NoteCursor[] = []
  private drawQueued = false
  private flagTimer: number | null = null

  constructor(source: HTMLTextAreaElement) {
    this.source = source
    this.words = document.createTextNode('')
    this.copy = h('div', { class: 'note-copy' })
    this.copy.setAttribute('aria-hidden', 'true')
    this.copy.append(this.words)
    this.marks = h('div', { class: 'note-marks' })
    this.layer = h('div', { class: 'note-cursors' }, [this.copy, this.marks])
    this.layer.setAttribute('aria-hidden', 'true')
    source.addEventListener('scroll', () => this.drawSoon())
    new ResizeObserver(() => this.drawSoon()).observe(source)
  }

  get count(): number {
    return this.cursors.length
  }

  set(cursors: NoteCursor[]): void {
    this.cursors = cursors
    this.drawSoon()
  }

  /**
   * Moves the cursors with a change written here: a cursor after it moves by what it added or
   * took out, so it stays with the words it was beside.
   */
  shift(before: string, after: string): void {
    if (!this.cursors.length || before === after) return
    let from = 0
    const most = Math.min(before.length, after.length)
    while (from < most && before.charCodeAt(from) === after.charCodeAt(from)) from++
    let endBefore = before.length
    let endAfter = after.length
    while (endBefore > from && endAfter > from && before.charCodeAt(endBefore - 1) === after.charCodeAt(endAfter - 1)) {
      endBefore--
      endAfter--
    }
    const move = (at: number): number => (at < 0 || at <= from ? at : at >= endBefore ? at + endAfter - endBefore : endAfter)
    for (const c of this.cursors) {
      c.start = move(c.start)
      c.end = move(c.end)
    }
    this.drawSoon()
  }

  drawSoon(): void {
    if (this.drawQueued) return
    this.drawQueued = true
    requestAnimationFrame(() => {
      this.drawQueued = false
      this.draw()
    })
  }

  private draw(): void {
    const placed = this.cursors.filter((c) => c.start >= 0)
    if (!placed.length || !this.source.isConnected || this.source.clientWidth === 0) {
      this.marks.replaceChildren()
      this.words.data = ''
      return
    }
    const style = getComputedStyle(this.source)
    for (const prop of COPIED) this.copy.style[prop] = style[prop]
    this.copy.style.width = `${this.source.clientWidth}px`
    this.copy.style.transform = `translate(${-this.source.scrollLeft}px, ${-this.source.scrollTop}px)`
    const text = this.source.value
    // The space after it gives an empty last line a place, as the textarea gives it one.
    if (this.words.data !== `${text} `) this.words.data = `${text} `
    const origin = this.layer.getBoundingClientRect()
    const lineHeight = parseFloat(style.lineHeight) || parseFloat(style.fontSize) * 1.4
    const now = Date.now()
    const out: HTMLElement[] = []
    for (const c of placed) {
      const hue = String(spaceHue(c.key))
      const start = Math.min(c.start, c.end, text.length)
      const end = Math.min(Math.max(c.start, c.end), text.length)
      const range = document.createRange()
      if (end > start) {
        range.setStart(this.words, start)
        range.setEnd(this.words, end)
        for (const r of range.getClientRects()) {
          if (r.width < 1) continue
          const box = h('div', { class: 'note-pick' })
          box.style.setProperty('--hue', hue)
          place(box, r.left - origin.left, r.top - origin.top, r.width, r.height)
          out.push(box)
        }
      }
      // The cursor is at the end they moved last: where the selection ends.
      const at = Math.min(c.end, text.length)
      range.setStart(this.words, at)
      range.setEnd(this.words, at)
      const r = range.getClientRects()[0] ?? range.getBoundingClientRect()
      const left = r.left - origin.left
      const top = r.top - origin.top + (r.height - lineHeight) / 2
      const caret = h('div', { class: 'note-caret' })
      caret.style.setProperty('--hue', hue)
      place(caret, left, top, 2, lineHeight)
      if (now - c.movedAt < FLAG_FOR_MS) {
        const flag = h('span', { class: 'note-flag', text: c.name })
        // Under the cursor on the first line, where above it is out of sight.
        if (top < lineHeight) flag.classList.add('below')
        caret.append(flag)
      }
      out.push(caret)
    }
    this.marks.replaceChildren(...out)
    // Takes the names away once they have been there long enough.
    const nextFlag = Math.min(...placed.map((c) => c.movedAt + FLAG_FOR_MS).filter((at) => at > now))
    if (this.flagTimer !== null) window.clearTimeout(this.flagTimer)
    this.flagTimer = Number.isFinite(nextFlag) ? window.setTimeout(() => this.drawSoon(), nextFlag - now + 20) : null
  }
}

function place(el: HTMLElement, left: number, top: number, width: number, height: number): void {
  el.style.transform = `translate(${left}px, ${top}px)`
  el.style.width = `${width}px`
  el.style.height = `${height}px`
}
