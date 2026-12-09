import type { NoteInfo } from '../store/log'
import { diffText, mergeText } from '../store/text-merge'
import { clear, h } from './dom'
import { renderMarkdown } from './markdown'
import { NoteCursors, type NoteCursor } from './note-cursors'

/** A pause this long in the typing sends what was written. */
const SAVE_AFTER_MS = 400
/** And typing that does not pause is sent this often, so others see it as it comes. */
const SAVE_WITHIN_MS = 1500
const PREVIEW_AFTER_MS = 120
/** The cursor goes out at most this often while it moves. */
const CURSOR_EVERY_MS = 60
/** The most faces of others in the note shown in its bar. */
const MOST_FACES = 5

export interface NoteHooks {
  /**
   * Sends the text, written from the version `base` whose text was `was`. Returns the note as it
   * is once that is in, or nothing when the note is gone.
   */
  save(id: string, base: string, was: string, text: string): Promise<NoteInfo | undefined>
  nameOf(key: string): string
  /** The buttons in the note's bar, for what may be done to it. */
  tools(note: NoteInfo): HTMLElement[]
  /**
   * Tells the others which note is open here, and where the cursor is: start below 0 for none
   * yet. A null note: none is open.
   */
  cursor(note: string | null, start: number, end: number): void
  /** A person's small round picture. */
  face(key: string, name: string): HTMLElement
}

/** One shared note: the markdown on the left, how it reads on the right. */
export class NoteEditor {
  readonly root: HTMLElement
  private readonly hooks: NoteHooks
  private readonly source: HTMLTextAreaElement
  private readonly reader: HTMLElement
  private readonly status: HTMLElement
  /** The note's buttons. The space puts them in its head, in place of search and the pins. */
  readonly tools = h('div', { class: 'note-tools row' })
  private note: NoteInfo | null = null
  /** The version of the note the box was last in step with, and its text. What differs is ours. */
  private version = ''
  private shownText = ''
  private saveTimer: number | null = null
  /** When the oldest change not yet sent was made. */
  private dirtySince: number | null = null
  private previewTimer: number | null = null
  private saving = false
  /** More was written while a save was on its way. */
  private again = false
  private readonly cursors: NoteCursors
  /** The others in this note, in its bar. */
  private readonly people = h('div', { class: 'note-people row' })
  private peopleSig = ''
  /** The text as the last input left it, to tell what that input changed. */
  private lastValue = ''
  /** Whether the box has had the focus since the note opened: before that, there is no cursor. */
  private touched = false
  private cursorTimer: number | null = null
  private sentCursor = ''

  constructor(hooks: NoteHooks) {
    this.hooks = hooks
    this.source = h('textarea', {
      class: 'note-source',
      placeholder: '# A heading\n\nWrite in markdown. Everybody in this space can read and change it.',
      ariaLabel: 'Note in markdown',
      on: {
        input: () => {
          this.cursors.shift(this.lastValue, this.source.value)
          this.lastValue = this.source.value
          this.later()
          this.previewSoon()
          this.cursorSoon()
        },
        blur: () => this.saveNow(),
        keydown: (ev) => this.onKey(ev as KeyboardEvent),
        focus: () => {
          this.touched = true
          this.cursorSoon()
        },
        keyup: () => this.cursorSoon(),
        mouseup: () => this.cursorSoon(),
        select: () => this.cursorSoon(),
        selectionchange: () => this.cursorSoon(),
      },
    })
    this.source.spellcheck = true
    this.cursors = new NoteCursors(this.source)
    this.reader = h('div', { class: 'note-reader md' })
    this.status = h('span', { class: 'tiny faint note-status' })

    this.root = h('div', { class: 'note-view hidden' }, [
      h('div', { class: 'note-panes' }, [h('div', { class: 'note-source-box' }, [this.source, this.cursors.layer]), this.reader]),
    ])
  }

  /** The others in the open note, and their cursors. */
  setOthers(others: NoteCursor[]): void {
    this.cursors.set(others)
    const sig = others.map((o) => `${o.key}:${o.name}`).join('|')
    if (sig === this.peopleSig) return
    this.peopleSig = sig
    const faces = others.slice(0, MOST_FACES).map((o) => this.hooks.face(o.key, o.name))
    if (others.length > MOST_FACES) faces.push(h('span', { class: 'tiny faint note-more', text: `+${others.length - MOST_FACES}` }))
    this.people.replaceChildren(...faces)
    this.people.title = others.length ? `Here: ${others.map((o) => o.name).join(', ')}` : ''
  }

  /** Sends where the cursor is, now and then while it moves. `force` sends it even if unmoved. */
  cursorSoon(force = false): void {
    if (force) this.sentCursor = ''
    if (this.cursorTimer !== null) return
    this.cursorTimer = window.setTimeout(() => {
      this.cursorTimer = null
      this.sendCursor()
    }, CURSOR_EVERY_MS)
  }

  private sendCursor(): void {
    const note = this.note
    if (!note) return
    const start = this.touched ? this.source.selectionStart : -1
    const end = this.touched ? this.source.selectionEnd : -1
    // Where the selection was made from: the cursor is at that end.
    const backward = this.source.selectionDirection === 'backward'
    const [s, e] = backward ? [end, start] : [start, end]
    const sig = `${note.id}:${s}:${e}`
    if (sig === this.sentCursor) return
    this.sentCursor = sig
    this.hooks.cursor(note.id, s, e)
  }

  get openId(): string | null {
    return this.note?.id ?? null
  }

  /**
   * Shows a note. Calling it again with a newer version takes in what others changed, around
   * what we are writing, and leaves the cursor where it was in the text.
   */
  show(note: NoteInfo): void {
    const other = this.note?.id !== note.id
    if (other) {
      this.saveNow()
      this.note = note
      this.version = note.version
      this.shownText = note.text
      this.source.value = note.text
      this.lastValue = note.text
      this.dirtySince = null
      this.touched = document.activeElement === this.source
      this.setOthers([])
      this.cursorSoon(true)
      this.drawReader()
      this.root.classList.remove('hidden')
      this.paintStatus()
      this.paintTools()
      return
    }
    this.note = note
    // While a save is on its way, its answer brings the newest version.
    if (!this.saving) this.takeIn(note)
    this.paintStatus()
    this.paintTools()
  }

  /** Puts what others changed since our version into the box, keeping what we wrote since. */
  private takeIn(note: NoteInfo): void {
    if (note.version === this.version && note.text === this.shownText) return
    const value = this.source.value
    // Ours goes after theirs, as it will in the log when it is sent.
    const merged = value === this.shownText ? note.text : mergeText(this.shownText, note.text, value)
    this.version = note.version
    this.shownText = note.text
    if (merged !== value) {
      const top = this.source.scrollTop
      // From the end, so each hunk's place is still right. The selection moves with the text.
      for (const [from, to, text] of diffText(value, merged).reverse()) this.source.setRangeText(text, from, to, 'preserve')
      this.source.scrollTop = top
      this.lastValue = this.source.value
      this.drawReader()
      this.cursors.drawSoon()
      // Our cursor moved in the text with what came in: the others see it where it is now.
      this.cursorSoon(true)
    }
    if (this.source.value !== this.shownText && this.saveTimer === null) this.later()
  }

  private paintTools(): void {
    if (!this.note) return
    // The save status sits in the head with the buttons, not in a strip of its own.
    this.tools.replaceChildren(this.people, this.status, ...this.hooks.tools(this.note))
  }

  hide(): void {
    this.saveNow()
    if (this.note) this.hooks.cursor(null, -1, -1)
    this.sentCursor = ''
    this.setOthers([])
    this.note = null
    this.root.classList.add('hidden')
  }

  focus(): void {
    this.source.focus()
  }

  private drawReader(): void {
    clear(this.reader)
    const text = this.source.value
    if (text.trim()) this.reader.append(renderMarkdown(text))
    else this.reader.append(h('p', { class: 'faint', text: 'Nothing here yet.' }))
  }

  private previewSoon(): void {
    if (this.previewTimer !== null) window.clearTimeout(this.previewTimer)
    this.previewTimer = window.setTimeout(() => {
      this.previewTimer = null
      this.drawReader()
    }, PREVIEW_AFTER_MS)
  }

  private later(): void {
    this.paintStatus()
    const now = Date.now()
    this.dirtySince ??= now
    if (this.saveTimer !== null) window.clearTimeout(this.saveTimer)
    const wait = Math.max(0, Math.min(SAVE_AFTER_MS, this.dirtySince + SAVE_WITHIN_MS - now))
    this.saveTimer = window.setTimeout(() => this.saveNow(), wait)
  }

  private saveNow(): void {
    if (this.saveTimer !== null) window.clearTimeout(this.saveTimer)
    this.saveTimer = null
    const note = this.note
    if (!note) return
    if (this.saving) {
      this.again = true
      return
    }
    const text = this.source.value
    if (text === this.shownText) return
    this.dirtySince = null
    this.saving = true
    this.paintStatus()
    const id = note.id
    void this.hooks
      .save(id, this.version, this.shownText, text)
      .then((fresh) => {
        if (this.note?.id !== id || !fresh) return
        // What we sent is in. The note as it is now may hold others' changes as well.
        this.saving = false
        this.shownText = text
        this.version = ''
        this.takeIn(fresh)
      })
      .catch(() => {
        // Still unsaved: the next edit, or leaving, tries again.
      })
      .finally(() => {
        this.saving = false
        this.paintStatus()
        if (this.again) {
          this.again = false
          this.saveNow()
        }
      })
  }

  private paintStatus(): void {
    const note = this.note
    if (!note) return
    const dirty = this.source.value !== this.shownText
    if (this.saving) this.status.textContent = 'Saving...'
    else if (dirty) this.status.textContent = 'Not saved yet'
    else {
      const who = this.hooks.nameOf(note.by) || 'somebody'
      const when = new Date(note.at).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' })
      this.status.textContent = `Saved · ${who}, ${when}`
    }
  }

  private onKey(ev: KeyboardEvent): void {
    if ((ev.metaKey || ev.ctrlKey) && ev.key.toLowerCase() === 's') {
      ev.preventDefault()
      this.saveNow()
      return
    }
    if (ev.key === 'Tab' && !ev.metaKey && !ev.ctrlKey && !ev.altKey) {
      ev.preventDefault()
      const { selectionStart: start, selectionEnd: end, value } = this.source
      if (ev.shiftKey) {
        const lineStart = value.lastIndexOf('\n', start - 1) + 1
        if (value.startsWith('  ', lineStart)) {
          this.source.setRangeText('', lineStart, lineStart + 2, 'preserve')
        }
      } else {
        this.source.setRangeText('  ', start, end, 'end')
      }
      this.source.dispatchEvent(new Event('input'))
    }
  }
}
