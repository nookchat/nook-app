import { applyHunks, cleanHunks, mergeText } from './text-merge'

/**
 * One change to a note's text, as the log has it. `text` is the whole text; `edits` are hunks
 * against the version `base`. A change made from a version that is no longer the newest is merged
 * with what came between, so two people writing at once both keep what they wrote. A whole text
 * with no base, as older apps write, takes the place of what was there.
 */
export interface TextStep {
  id: string
  base?: string
  text?: string
  edits?: unknown
}

/** The newest versions kept, for changes made from one of them. */
const KEEP = 32
const MOST_HUNKS = 2000

interface Chain {
  ids: string[]
  version: string
  text: string
  /** The texts of recent versions, oldest first. */
  kept: Map<string, string>
}

/**
 * The text of each note, folded from its changes. The fold of the steps so far is kept, so a step
 * added at the end costs one step, not the whole history. A step that lands before the end, or a
 * base older than the versions kept, folds the note again from its first step.
 */
export class NoteTexts {
  private readonly chains = new Map<string, Chain>()
  /** The longest a text may be. */
  private readonly most: number

  constructor(most: number) {
    this.most = most
  }

  /** The text and the version it is at: the id of the last step that changed it, or ''. */
  fold(note: string, steps: readonly TextStep[]): { text: string; version: string } {
    const had = this.chains.get(note)
    let chain = had && extends_(had.ids, steps) ? had : null
    if (chain) {
      for (let i = chain.ids.length; i < steps.length && chain; i++) {
        if (!this.step(chain, steps[i])) chain = null
      }
    }
    if (!chain) chain = this.full(steps)
    this.chains.set(note, chain)
    return { text: chain.text, version: chain.version }
  }

  /** Forgets the notes that are not in this list. */
  keepOnly(notes: Set<string>): void {
    for (const id of this.chains.keys()) if (!notes.has(id)) this.chains.delete(id)
  }

  private full(steps: readonly TextStep[]): Chain {
    // Every base a step names, so the versions they need are there however old.
    const needed = new Set<string>()
    for (const s of steps) if (s.base) needed.add(s.base)
    const chain: Chain = { ids: [], version: '', text: '', kept: new Map() }
    const older = new Map<string, string>()
    for (const s of steps) this.step(chain, s, older, needed)
    return chain
  }

  /**
   * Folds one step in. False when its base is a version no longer kept: then only the whole
   * fold can tell what it changed.
   */
  private step(chain: Chain, s: TextStep, older?: Map<string, string>, needed?: Set<string>): boolean {
    chain.ids.push(s.id)
    const base = s.base ? (s.base === chain.version ? chain.text : (chain.kept.get(s.base) ?? older?.get(s.base))) : undefined
    if (s.base && base === undefined && !older && chain.ids.includes(s.base)) return false
    let next: string | null = null
    if (s.edits !== undefined) {
      if (base === undefined) return true
      const hunks = cleanHunks(s.edits, base.length, MOST_HUNKS)
      next = hunks && applyHunks(base, hunks)
    } else if (typeof s.text === 'string') {
      next = s.text
    }
    if (next === null) return true
    if (base !== undefined && s.base !== chain.version) next = mergeText(base, chain.text, next)
    chain.version = s.id
    chain.text = next.slice(0, this.most)
    chain.kept.set(s.id, chain.text)
    if (chain.kept.size > KEEP) {
      const [oldest, text] = chain.kept.entries().next().value as [string, string]
      chain.kept.delete(oldest)
      if (older && needed?.has(oldest)) older.set(oldest, text)
    }
    return true
  }
}

function extends_(ids: readonly string[], steps: readonly TextStep[]): boolean {
  if (ids.length > steps.length) return false
  for (let i = 0; i < ids.length; i++) if (ids[i] !== steps[i].id) return false
  return true
}
