import type { StatsSnapshot } from './stats'

/**
 * Why a stream is below full quality.
 *
 * cpu       the sharer's computer cannot encode fast enough
 * upload    the sharer's upload, shared between the viewers, is the limit
 * download  only this viewer's path is slow, so it is their download
 * link      the one path is slow, and with one viewer nobody can tell which end
 * loss      packets go missing on the way to this viewer
 * stalled   the viewer gets nothing at all
 */
export type StreamIssue = 'cpu' | 'upload' | 'download' | 'link' | 'loss' | 'stalled'

const ISSUES: readonly StreamIssue[] = ['cpu', 'upload', 'download', 'link', 'loss', 'stalled']

export function isIssue(v: unknown): v is StreamIssue {
  return typeof v === 'string' && (ISSUES as readonly string[]).includes(v)
}

/** A connection starts slow and climbs for some seconds: what it says then is no news. */
export const SETTLE_MS = 8000
const LOSSY_PCT = 5
/** Below this, in a two second sample, one lost packet looks like a lot. */
const MIN_PACKETS = 60

function lossy(s: StatsSnapshot): boolean {
  return s.packets >= MIN_PACKETS && s.lossPct >= LOSSY_PCT
}

/**
 * Why one viewer gets less than the full picture, as the sharer sees it. all holds every settled
 * viewer's stats, this one's too. squeezed says the sharer's budget, split between the viewers,
 * is well below what the picture needs.
 */
export function sentIssue(one: StatsSnapshot, all: StatsSnapshot[], squeezed: boolean): StreamIssue | null {
  if (one.limit === 'cpu') return 'cpu'
  if (squeezed) return 'upload'
  if (one.limit === 'bandwidth') {
    const others = all.filter((s) => s !== one)
    if (others.length === 0) return 'link'
    // A full upload holds back every viewer. Only this one held back is their own path.
    return others.every((s) => s.limit === 'bandwidth') ? 'upload' : 'download'
  }
  if (lossy(one)) return 'loss'
  return null
}

/** What the viewer sees for itself, when the sharer says nothing or runs an older Nook. */
export function receivedIssue(s: StatsSnapshot): StreamIssue | null {
  if (s.kbps === 0 && s.packets === 0) return 'stalled'
  if (lossy(s)) return 'loss'
  return null
}

const SHOW_AFTER = 2
const CLEAR_AFTER = 3

/** Holds a reason back until it is seen twice in a row, and keeps it until three clean samples. */
export class IssueWatch {
  shown: StreamIssue | null = null
  private seen: StreamIssue | null = null
  private count = 0
  private clean = 0

  /** True when what is shown changed. */
  push(issue: StreamIssue | null): boolean {
    if (issue === null) {
      this.seen = null
      this.count = 0
      if (this.shown === null) return false
      this.clean += 1
      if (this.clean < CLEAR_AFTER) return false
      this.shown = null
      this.clean = 0
      return true
    }
    this.clean = 0
    if (issue === this.shown) {
      this.seen = null
      this.count = 0
      return false
    }
    this.count = issue === this.seen ? this.count + 1 : 1
    this.seen = issue
    if (this.count < SHOW_AFTER) return false
    this.shown = issue
    this.count = 0
    return true
  }
}

export interface Notice {
  text: string
  /** What to do about it, for the tooltip. */
  tip: string
}

/** The note on a stream you watch. sharer is the sharer's name. */
export function viewerNotice(issue: StreamIssue | null, sharer: string): Notice | null {
  switch (issue) {
    case 'cpu':
      return {
        text: `${sharer}'s computer is too busy to send full quality`,
        tip: `${sharer} can close other apps, or pick a lighter preset.`,
      }
    case 'upload':
      return {
        text: `${sharer}'s upload is too slow for full quality`,
        tip: `${sharer} can pick Slow connection, or fewer people can watch.`,
      }
    case 'download':
      return {
        text: 'Your connection is too slow for full quality',
        tip: 'Stop other downloads, or move closer to the wifi.',
      }
    case 'link':
      return {
        text: `The connection to ${sharer} is too slow for full quality`,
        tip: 'Either end can be the slow one. Stop other downloads and uploads, or try a wired connection.',
      }
    case 'loss':
      return {
        text: 'Your connection is losing data, so the picture can stutter',
        tip: 'Move closer to the wifi, or try a wired connection.',
      }
    case 'stalled':
      return {
        text: `No picture is coming from ${sharer}`,
        tip: `${sharer}'s connection may have dropped. Close the stream and open it again.`,
      }
    default:
      return null
  }
}

function names(list: string[]): string {
  if (list.length <= 2) return list.join(' and ')
  return `${list.slice(0, 2).join(', ')} and ${list.length - 2} more`
}

/** The note on your own screen: the worst of what your viewers get. */
export function sharerNotice(viewers: { name: string; issue: StreamIssue | null }[]): Notice | null {
  const hit = viewers.filter((v) => v.issue !== null)
  if (hit.some((v) => v.issue === 'cpu')) {
    return {
      text: 'Your computer is too busy to send full quality',
      tip: 'Close other apps, or pick a lighter preset in the menu at the top right.',
    }
  }
  if (hit.some((v) => v.issue === 'upload')) {
    const many = viewers.length > 1 ? ` for ${viewers.length} viewers` : ''
    return {
      text: `Your upload is too slow for full quality${many}`,
      tip: 'Pick Slow connection in the menu at the top right, or stop other uploads.',
    }
  }
  const slow = hit.filter((v) => v.issue === 'download' || v.issue === 'link' || v.issue === 'loss')
  if (slow.length === 0) return null
  return {
    text: `Slow connection to ${names(slow.map((v) => v.name))}`,
    tip: 'They get a smaller or less smooth picture. Everybody else gets full quality.',
  }
}
