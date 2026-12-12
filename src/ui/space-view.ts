import { checkSupport, hostBlocker } from '../diagnostics'
import { captureScreen, CaptureError, type ScreenCapture } from '../media/capture'
import { AudioMixer } from '../media/mixer'
import type { Mesh, MeshPeer } from '../net/mesh'
import type { Voice } from '../net/voice'
import { UplinkMeter } from '../net/uplink'
import { LISTENING_CHANGED, cleanListening, listeningNow, type Listening } from '../net/listening'
import { PLAYING_CHANGED, cleanGameName, cleanSteamId, playingNow, type Playing } from '../net/playing'
import { eqFor, LOUDEST, mutedFor, setEqFor, setMutedFor, setVolumeFor, volumeFor, VOLUMES_CHANGED } from '../net/volume'
import { eqEditor } from './eq-editor'
import { isFlat } from '../net/eq'
import { changeMic, cleanVoice, micSettings, MIC_CHANGED, VOICES, type VoiceId } from '../net/mic'
import { gifs as serverGifs, preview, serverHasGifs } from '../net/server-api'
import { formatSecret, messageLink, newPass, roomLink, setLinkSecret, type Room } from '../room'
import { HostPeer } from '../rtc/host-peer'
import { ViewerPeer } from '../rtc/viewer-peer'
import type { StatsSnapshot } from '../rtc/stats'
import { NO_HARDWARE, probeHardwareEncoders, type HardwareProbe } from '../rtc/hardware'
import { useServedIce } from '../rtc/config'
import {
  isIssue,
  IssueWatch,
  receivedIssue,
  sentIssue,
  sharerNotice,
  viewerNotice,
  SETTLE_MS as HEALTH_SETTLE_MS,
  type StreamIssue,
} from '../rtc/health'
import { fetchIce, serverTag } from '../backend'
import {
  availableCodecs,
  capHeight,
  planFor,
  PRESETS,
  presetById,
  type CodecChoice,
  type PresetId,
  type QualityPlan,
} from '../rtc/quality'
import type { SignalBus } from '../signal/bus'
import type { Envelope } from '../signal/envelope'
import { loadSettings, saveSettings, type HostSettings } from '../settings'
import { cleanName, mentionsMe } from '../chat'
import { addServer, bookFor } from '../store/server-spaces'
import { loadIdentity, saveDisplayName, shortKey, signClaim, verifyClaim } from '../store/identity'
import { favouriteGifs, gifLink, isClip, isFavouriteGif, toggleFavouriteGif, type Gif } from '../store/gifs'
import {
  DEFAULT_CHANNEL,
  DEFAULT_VOICE,
  MAX_SPACE_PICTURE,
  MAX_TEXT,
  MEMBER,
  OWNER,
  cleanChannel,
  cleanNoteId,
  type ChannelInfo,
  type HookInfo,
  type LogEvent,
  type Message,
  type NoteInfo,
  type WhiteboardInfo,
  type ThreadInfo,
} from '../store/log'
import type { RoomChat } from '../store/room-chat'
import { filesFor, isCallChannel, type SpaceRuntime } from '../space/runtime'
import { spaces } from '../space/registry'
import { spaceFace, spaceHue, switcherButton } from './space-switcher'
import { voiceDock } from './call'
import { chirpMention, chirpMessage, chirpStream, isNews, speak } from './sounds'
import type { LinkQuality } from '../net/voice'
import {
  CUSTOM,
  decodeClip,
  noteSoundSent,
  openSoundboard,
  playClip,
  soundsSent,
  soundTurn,
  SOUND_HOUR_MS,
  soundWait,
  SOUNDS_PER_HOUR,
  type Sound,
  type SoundGroup,
} from './soundboard'
import { canUseYouTube, makeSound, MAX_SOUND_BYTES } from './sound-maker'
import { ask, askChannel, askSound, confirmDanger, pickSome } from './ask'
import { saveScreen } from '../store/screen'
import { channelMuted, channelMutedItself, MUTED_CHANGED, muteChannel, muteSpace, spaceMuted } from '../store/mute'
import { cleanPresence, cleanStatusText, loadStatus, presenceLook, STATUS_CHANGED, type Presence } from '../store/status'
import { avatarOf, botBadge, ChatPanel, formatInline } from './chat-panel'
import { imageLinks } from '../pictures'
import { clear, copyText, fmtKbps, h, keyed, onPress, roleInk, type KeyedRow } from './dom'
import { forHowLong } from './game-card'
import { profileCard } from './profile-card'
import { emojiField, type FieldMark } from './twemoji'
import { marquee } from './marquee'
import { ghost } from './ghost'
import { icon, type IconName } from './icons'
import { spinner } from './spinner'
import { myStatusDot, openStatusMenu } from './status-menu'
import { closeMenu, onContextMenu, openMenu, type MenuItem, type MenuEntry } from './menu'
import { viewArea } from './place'
import type { HookActions, MemberRow, SoundboardActions } from './space-settings'
import { hookUrl } from '../space/webhook'
import { actionFor, type Action } from './shortcuts'
import type { NoteCursor } from './note-cursors'
import { NoteEditor } from './notes-view'
import { WHITEBOARDS, WhiteboardView } from './whiteboard-view'
import { LOOKING_CHANGED, nookInView } from './looking'
import { placeNear } from './emoji'
import { playWhileSeen } from './clips'
import { asSheet, closeOnBack, MIDDLE, onDrag, phone, PHONE, scrollsThatWay } from './gestures'
import { loadAvatar, squareThumb } from './avatar'
import { setTitleFace, type WindowChrome } from './shell'
import { toast } from './toast'
import { VideoSurface } from './video-surface'

const RECENT_MS = 14 * 24 * 60 * 60 * 1000
const NO_TALKING = 'No talking in this channel: your mic stays off'
const STATS_MS = 2000
/** How often a sharer says again why a viewer's picture is below full quality, while it is. */
const QUALITY_TELL_MS = 10_000
/** After the history is in, how long a remembered channel may still turn up. */
const RESUME_GIVE_UP_MS = 5000
/** How long a message link waits for its message to come in with the history. */
const MESSAGE_LINK_WAIT_MS = 8000
const SOUND_EVERY_MS = 120
/** How long the ring shows when the length of the sound is not known here. */
const SOUND_RING_S = 1.5
const LINK_EVERY_MS = 3000

/** 4:05, or 1:04:05 past the hour. */
function clockFor(ms: number): string {
  const all = Math.max(0, Math.floor(ms / 1000))
  const hours = Math.floor(all / 3600)
  const minutes = Math.floor((all % 3600) / 60)
  const seconds = String(all % 60).padStart(2, '0')
  return hours ? `${hours}:${String(minutes).padStart(2, '0')}:${seconds}` : `${minutes}:${seconds}`
}
const TTS_EVERY_MS = 5000
/** Watchers of one share at once. Each is a connection with its own picture, so a few dozen at most. */
const MAX_WATCHERS = 32
/** A move to another voice channel counts only this long after it was signed. */
const MOVE_FRESH_MS = 10 * 60 * 1000
const TTS_MAX_CHARS = 280
const TYPING_EVERY_MS = 2000
const TYPING_FOR_MS = 5000
/** Who is in a note says so again this often, so somebody who opens it later sees them. */
const NOTE_CURSOR_EVERY_MS = 5000
/** Somebody not heard from in a note for this long has left it. */
const NOTE_CURSOR_FOR_MS = 15_000
const SEARCH_LIMIT = 40
const WATCHING_MAX = 12
const SERVER_SILENCE_MS = 10_000
/** How long a newcomer waits for the space's key before they are told why it may not come. */
const KEY_WAIT_MS = 20_000
/** How long a ban waits for its new key, to put a link that still works in the address bar. */
const BAN_LINK_WAIT_MS = 30_000
/** A volume this close to 100% is 100%. */
const SNAP_PERCENT = 4

interface PersonRow {
  key: string
  name: string
  here: boolean
  talking: boolean
  sharing: boolean
  voice: string | null
  you: boolean
  away: boolean
  playing: Playing | null
  listening: Listening | null
  status: Presence
  statusText: string
}

interface StageTile {
  peer: ViewerPeer | null
  surface: VideoSurface
  tile: HTMLElement
  tag: HTMLElement
  /** What the sharer last said is wrong with this stream, or null. */
  told: StreamIssue | null
  /** When the sharer last said it. */
  toldAt: number
  /** What this page sees wrong for itself, held steady. */
  health: IssueWatch
}

interface LiveStream {
  id: string
  name: string
  you: boolean
  key: string
}

interface SearchQuery {
  words: string
  from: string
  /** The person from: names, when it names somebody in full. */
  fromKey: string
  in: string
  has: string
}

/** A from:, in: or has: in the search box, and where it is. */
interface SearchFilter {
  key: 'from' | 'in' | 'has'
  at: number
  /** Where its value starts, and the value as typed. */
  valueAt: number
  value: string
  /** For from:, the person it names in full, or ''. */
  who: string
}

/** What a search can keep to, by the chips over its results or by has: in the box. */
type SearchKind = 'all' | 'text' | 'files' | 'pictures' | 'links' | 'code' | 'polls' | 'pinned'

const SEARCH_KINDS: [SearchKind, string][] = [
  ['all', 'All'],
  ['text', 'Text'],
  ['files', 'Files'],
  ['pictures', 'Pictures'],
  ['links', 'Links'],
  ['code', 'Code'],
  ['polls', 'Polls'],
  ['pinned', 'Pinned'],
]

/** The words after has: for each kind; the first is the one the tip names. */
const HAS_WORDS: Record<string, SearchKind> = {
  text: 'text',
  file: 'files',
  files: 'files',
  image: 'pictures',
  images: 'pictures',
  picture: 'pictures',
  pictures: 'pictures',
  video: 'pictures',
  link: 'links',
  links: 'links',
  code: 'code',
  poll: 'polls',
  polls: 'polls',
  pin: 'pinned',
  pinned: 'pinned',
}

const VISUAL_FILE = /^(image|video)\//

function isKind(m: Message, kind: SearchKind): boolean {
  const files = m.files ?? []
  switch (kind) {
    case 'all':
      return true
    case 'text':
      return !m.poll && files.length === 0 && m.text.trim().length > 0 && imageLinks(m.text).length === 0
    case 'files':
      return files.length > 0
    case 'pictures':
      return files.some((f) => VISUAL_FILE.test(f.type)) || imageLinks(m.text).length > 0
    case 'links':
      return /https?:\/\//.test(m.text)
    case 'code':
      return m.text.includes('`')
    case 'polls':
      return Boolean(m.poll)
    case 'pinned':
      return Boolean(m.pinned)
  }
}

const COMMANDS = [
  { name: 'me', note: 'Say what you are doing' },
  { name: 'dm', note: 'Write to one person', takesName: true, also: ['msg'] },
  { name: 'poll', note: 'Ask a question with answers' },
  { name: 'nick', note: 'Change your name' },
  { name: 'topic', note: 'Say what this channel is for' },
  { name: 'rename', note: 'Rename this channel' },
  { name: 'gif', note: 'Look for a GIF to send' },
  { name: 'sound', note: 'Play a noise for everybody' },
  { name: 'tts', note: 'Say it out loud' },
  { name: 'shrug', note: '\u00af\\_(\u30c4)_/\u00af' },
  { name: 'invite', note: 'Copy the invite link' },
  { name: 'leave', note: 'Leave this space' },
  { name: 'help', note: 'List these' },
]

/** What can sit in place of the chat. */
type PageKind = 'note' | 'whiteboard'

function parseNote<T extends object>(raw: string, type: string): T | null {
  if (!raw.startsWith(`{"t":"${type}"`)) return null
  try {
    const note = JSON.parse(raw) as T & { t?: string }
    return note.t === type ? note : null
  } catch {
    return null
  }
}

// Checked on receipt too, because a modified sender keeps no promise to ration itself.
function allowNow(lastAt: Map<string, number>, key: string, everyMs: number): boolean {
  const now = Date.now()
  if (now - (lastAt.get(key) ?? 0) < everyMs) return false
  lastAt.set(key, now)
  return true
}

function watchedSessions(raw: unknown): string[] {
  // A lone string is the older wire format.
  if (typeof raw === 'string') return [raw]
  if (!Array.isArray(raw)) return []
  return raw.filter((x): x is string => typeof x === 'string').slice(0, WATCHING_MAX)
}

function dropOtherDeviceRows(rows: Map<string, PersonRow>, myName: string): void {
  const hereByName = new Set(
    [...rows.values()].filter((r) => r.here && r.name).map((r) => r.name.toLowerCase()),
  )
  for (const [key, row] of rows) {
    if (!row.here && row.name && hereByName.has(row.name.toLowerCase())) rows.delete(key)
  }
  const mine = myName.toLowerCase()
  if (!mine) return
  for (const [key, row] of rows) {
    if (!row.you && row.name.toLowerCase() === mine) rows.delete(key)
  }
}

/**
 * Reads the search box: its filters and its other words. A from: takes a whole name, spaces and
 * all, when it is somebody's: from:Jin Yang is one filter, not from:Jin and the word yang.
 */
function readSearch(raw: string, people: Map<string, string>): { filters: SearchFilter[]; words: string[] } {
  const filters: SearchFilter[] = []
  const words: string[] = []
  let i = 0
  while (i < raw.length) {
    if (/\s/.test(raw[i])) {
      i += 1
      continue
    }
    const rest = raw.slice(i)
    const head = /^(from|in|has):/i.exec(rest)
    if (!head) {
      const word = /^\S+/.exec(rest)![0]
      words.push(word.toLowerCase())
      i += word.length
      continue
    }
    const key = head[1].toLowerCase() as SearchFilter['key']
    const valueAt = i + head[0].length
    const after = raw.slice(valueAt)
    let value = ''
    let who = ''
    if (key === 'from') {
      const lower = after.toLowerCase()
      for (const [person, name] of people) {
        const n = name.toLowerCase()
        if (!n || n.length <= value.length || !lower.startsWith(n)) continue
        if (after.length > n.length && !/\s/.test(after[n.length])) continue
        value = after.slice(0, n.length)
        who = person
      }
    }
    if (!value) value = /^\S*/.exec(after)![0]
    if (value) filters.push({ key, at: i, valueAt, value, who })
    i = valueAt + value.length
  }
  return { filters, words }
}

function parseSearch(raw: string, people: Map<string, string>): SearchQuery {
  const q: SearchQuery = { from: '', fromKey: '', in: '', has: '', words: '' }
  const { filters, words } = readSearch(raw, people)
  for (const f of filters) {
    q[f.key] = f.value.toLowerCase()
    if (f.key === 'from') q.fromKey = f.who
  }
  q.words = words.join(' ')
  return q
}

function gifCell(g: Gif): HTMLVideoElement | HTMLImageElement {
  if (isClip(g.preview)) {
    const clip = h('video', { class: 'gif-choice gif-skeleton' })
    clip.addEventListener('loadeddata', () => clip.classList.remove('gif-skeleton'), { once: true })
    clip.src = g.preview
    clip.loop = true
    clip.muted = true
    clip.playsInline = true
    clip.setAttribute('muted', '')
    clip.setAttribute('playsinline', '')
    playWhileSeen(clip)
    return clip
  }
  const img = h('img', { class: 'gif-choice gif-skeleton' })
  img.addEventListener('load', () => img.classList.remove('gif-skeleton'), { once: true })
  img.src = g.preview
  img.alt = ''
  img.loading = 'lazy'
  img.referrerPolicy = 'no-referrer'
  return img
}

/** What a share from outside voice is kept under: no channel name can be this. */
const NO_VOICE = '*'
/** A share heard of this soon after it started has just started, and plays its sound. */
const SHARE_NEW_MS = 10_000
/** An iPhone or an iPad cannot share a screen, in a browser or in the app, so it shows no way to. */
const SHARES_SCREEN = !checkSupport().isIOS

/** 16 hex digits: the id of a sound or a group on the board. */
function randomId(): string {
  return [...crypto.getRandomValues(new Uint8Array(8))].map((b) => b.toString(16).padStart(2, '0')).join('')
}


/** A channel's icon; a channel kept to some levels wears a small lock, as in Discord. */
/** A channel's mark, or the emoji it was given in its place. */
function channelIcon(name: 'image' | 'hash' | 'volume', size: number, kept: boolean, emoji = ''): SVGElement | HTMLElement {
  const mark = emoji
    ? h('span', { class: 'channel-emoji', text: emoji, style: { width: `${size}px`, height: `${size}px` } })
    : icon(name, size)
  if (!kept) return mark
  return h('span', { class: 'channel-icon kept', title: 'Kept to some levels' }, [
    mark,
    h('span', { class: 'channel-lock' }, [icon('lock', 9)]),
  ])
}

export class SpaceView {
  private readonly root: HTMLElement
  private readonly chrome: WindowChrome | null
  readonly secret: string
  readonly space: SpaceRuntime
  private readonly selfId: string
  private unlisten: (() => void)[] = []
  private readonly onDirectOut: (space: SpaceRuntime, key: string) => void
  private settings: HostSettings = loadSettings()

  private room: Room | null = null
  private bus: SignalBus | null = null
  private mesh: Mesh | null = null
  private chat: RoomChat | null = null
  private chatPanel!: ChatPanel

  private channel = DEFAULT_CHANNEL
  /** The channel you were in before a reload or a restart, opened once it has loaded. */
  private wantChannel: string | null = null
  /** The channel being dragged to a new place. Its list is not drawn again until the drag ends. */
  private channelDrag: { name: string; voice: boolean } | null = null
  /** The key of somebody being dragged into a voice channel. The lists wait for the drop. */
  private personDrag: string | null = null
  private drawQueued = false
  readonly locked: boolean
  readonly server: string
  private spaceTitle!: HTMLSpanElement
  private spaceFace!: HTMLSpanElement
  private gifClose: (() => void) | null = null
  private dock: { root: HTMLElement; stop(): void } = { root: h('div', { class: 'hidden' }), stop: () => undefined }
  private voice: Voice | null = null
  private stopped = false
  private timers: number[] = []
  private readonly onLeave: () => void
  private forgotten = false
  private closing = false
  private loaded = false
  private settingsOpen: 'user' | 'space' | 'channel' | null = null

  private capture: ScreenCapture | null = null
  /** When this page's share started, by this clock. */
  private sharedAt = 0
  private mixer: AudioMixer | null = null
  private outStream: MediaStream | null = null
  private readonly watchers = new Map<string, HostPeer>()
  private gpu: HardwareProbe = NO_HARDWARE
  private readonly uplink = new UplinkMeter()

  private readonly watched = new Map<string, StageTile>()
  private readonly sharers = new Map<string, string>()
  private streamBar!: HTMLDivElement
  private offline: HTMLDivElement | null = null
  private removed: HTMLDivElement | null = null

  private readonly newestMoveBy = new Map<string, number>()
  private readonly watchingBy = new Map<string, string[]>()
  private soundSentAt = 0
  private readonly clips = new Map<string, Promise<AudioBuffer | null>>()
  private readonly soundHeard = new Map<string, number>()
  /** When each person's sounds played in the last hour, by key, against the hour's allowance. */
  private readonly soundHour = new Map<string, number[]>()
  /** When this device played sounds here, for its own allowance. Kept on disk too. */
  private soundsSent: number[] = []
  /** Sessions whose soundboard sound is playing now, for the ring round their face. */
  private readonly sounding = new Map<string, { until: number; label: string }>()
  private ttsSentAt = 0
  private readonly ttsHeard = new Map<string, number>()
  private serverWarned = false
  private serverTimer: number | null = null

  private channelList!: HTMLDivElement
  private voiceList!: HTMLDivElement
  private newTextButton!: HTMLButtonElement
  private newVoiceButton!: HTMLButtonElement
  private threadList!: HTMLDivElement
  private noteList!: HTMLDivElement
  private noteEditor!: NoteEditor
  /** The note on screen in place of the chat, if any. */
  private noteId: string | null = null
  private boardList!: HTMLDivElement
  private boardView!: WhiteboardView
  /** The whiteboard on screen in place of the chat, if any. */
  private boardId: string | null = null
  private boardListSig: string | null = null
  private peopleList!: HTMLDivElement
  private voiceBar!: HTMLDivElement
  private shell!: HTMLElement
  private stage!: HTMLDivElement
  private shareButton!: HTMLButtonElement
  private railShareButton!: HTMLButtonElement
  /** Where Share your screen goes, once the space is open. */
  private shareStart!: HTMLDivElement
  private shareList!: HTMLDivElement
  private shareButtonSharing: boolean | null = null
  private channelTitle!: HTMLDivElement
  private channelTitleSig = ''
  private noteListSig: string | null = null
  private threadListSig: string | null = null
  /**
   * A press on a side bar, until the click it makes has landed. The lists there are drawn anew
   * on every change, and one drawn between the press and the release takes the click with it,
   * so they wait, and are drawn once the click is in.
   */
  private pressing = false
  private missedDraw = false
  private pressTimer = 0
  private pressWired = false
  private searchInput!: HTMLInputElement
  private searchWrap!: HTMLDivElement
  private searchResults!: HTMLDivElement
  private searchNames: HTMLDivElement | null = null
  private searchKind: SearchKind = 'all'
  /** A press outside the search puts its results away. The words stay, for the next look. */
  private readonly searchAway = (ev: PointerEvent): void => {
    const at = ev.target as Node
    if (this.searchWrap.contains(at) || this.searchNames?.contains(at)) return
    if (!this.searchInput.value.trim()) {
      this.closeSearch()
      return
    }
    this.searchShown = false
    this.renderSearch()
  }
  /** Whether the results show: from the search opening until a press outside or a pick. */
  private searchShown = false
  /** When the pointer last went down in the search: the box's blur then is not leaving it. */
  private searchPressAt = 0
  private pinsButton!: HTMLButtonElement
  private channelsButton!: HTMLButtonElement
  private peopleButton!: HTMLButtonElement
  private meFace!: HTMLSpanElement
  private meName!: HTMLSpanElement
  private membersHidden = false
  private peopleSlide: Animation | null = null
  private railOpen: 'left' | 'right' | null = null
  /** While a side bar is out on a phone, the back button puts it away: this undoes that. */
  private railBack: ((stepBack?: boolean) => void) | null = null

  private thread: string | null = null
  private read: Record<string, number> = {}
  private readWhenOpened = 0
  private readonly away = new Set<string>()
  /** What each session says of itself: idle, do not disturb, invisible, and its own words. */
  private readonly statusBy = new Map<string, { mode: Presence; text: string }>()
  /** Sessions in voice that have muted or deafened themselves. */
  private readonly quiet = new Map<string, 'muted' | 'deafened'>()
  /** Sessions in voice with their camera on. */
  private readonly filming = new Set<string>()
  private cameras!: HTMLDivElement
  private cameraButton!: HTMLButtonElement
  /** Null until the devices are listed; unknown counts as having one. */
  private hasCamera: boolean | null = null
  private readonly cameraTiles = new Map<string, { tile: HTMLElement; video: HTMLVideoElement; tag: HTMLElement; track: MediaStreamTrack | null }>()
  /** The newest look at the voice connection, taken every few seconds while in voice. */
  private link: {
    peers: LinkQuality[]
    pingMs: number | null
    jitterMs: number | null
    lossPct: number | null
    serverMs: number | null
  } | null = null
  private linkBusy = false
  /** A slow getStats must not start a second tick over the first. */
  private tickBusy = false
  /** When each session in voice came into its channel, by our clock. */
  private readonly voiceSince = new Map<string, number>()
  /** The game each session says it plays, and since when by our clock. */
  private readonly playingBy = new Map<string, Playing>()
  /** The song each session plays on Spotify, when they show it. */
  private readonly listeningBy = new Map<string, Listening>()
  /** Keys I've muted for myself, as of the last redraw — so a slider drag doesn't redraw unless it actually changed. */
  private mutedKeysSeen = new Set<string>()
  /** My own voice changer, as of the last redraw — so other mic settings don't force one. */
  private voiceSeen: VoiceId = micSettings().voice
  private readonly boardButton = h(
    'button',
    {
      class: 'voice-tool voice-board',
      ariaLabel: 'Soundboard',
      data: { tip: 'Soundboard' },
    },
    [icon('music', 19)],
  )
  private readonly typing = new Map<string, { channel: string; at: number }>()
  private lastTypingSent = 0
  /** Who has which note open, by session, and where their cursor is in it. */
  private readonly noteCursors = new Map<string, { note: string; heard: number; cursor: NoteCursor }>()
  /** The line that says which note is open here, sent again now and then. */
  private myNoteCursor: string | null = null
  private noteCursorsSig = ''
  private mentions = 0

  constructor(
    root: HTMLElement,
    space: SpaceRuntime,
    chrome: WindowChrome | null,
    onLeave: () => void,
    onDirect: (space: SpaceRuntime, key: string) => void = () => undefined,
  ) {
    this.root = root
    this.space = space
    this.secret = space.secret
    this.selfId = space.selfId
    this.chrome = chrome
    this.locked = space.locked
    this.server = space.server
    this.onDirectOut = onDirect
    this.onLeave = onLeave
  }

  get isLive(): boolean {
    return this.capture !== null || this.watchingAnyone()
  }

  private watchingAnyone(): boolean {
    for (const id of this.watched.keys()) if (id !== this.selfId) return true
    return false
  }

  async start(): Promise<void> {
    this.renderShell()
    const space = this.space
    try {
      await space.ready
    } catch {
      this.stage.classList.remove('hidden')
      this.stage.append(h('div', { class: 'empty', text: 'That room code is not valid.' }))
      return
    }
    if (this.stopped) return
    addServer(this.server)
    // Nobody gave us the space's newest key: most likely an old invite, after a ban.
    window.setTimeout(() => {
      if (this.stopped || !space.waitingForKey()) return
      toast('Nobody has let you in yet. If somebody was banned here, an old invite no longer works: ask for a new link.', 'warn', 15_000)
    }, KEY_WAIT_MS)
    this.room = space.room
    this.soundsSent = soundsSent(space.room.id)
    this.chatPanel.setFiles(filesFor(space))
    const chat = space.chat
    this.chat = chat
    this.bus = space.bus
    this.mesh = space.mesh
    this.chatPanel.setMe(chat.me)
    this.chatPanel.setName(chat.displayName)
    this.chatPanel.useDraft(this.channel)
    this.read = { ...(space.note?.read ?? {}) }
    this.readWhenOpened = this.read[this.channel] ?? 0
    saveScreen({ kind: 'space', room: space.room.id, channel: this.wantChannel ?? this.channel })

    void fetchIce(this.server).then((ice) => {
      if (!this.stopped) useServedIce(ice.iceServers, ice.relayOnly)
    })
    this.voice = space.voice

    space.extras = () => ({
      // The voice channel, or true for a share from outside voice.
      sharing: this.capture ? (this.voice?.state.channel ?? true) : undefined,
      // How long, not since when: the clocks of two devices differ.
      sharingFor: this.capture ? Math.max(0, Date.now() - this.sharedAt) : undefined,
      watching: this.watchingAnyone()
        ? [...this.watched.keys()].filter((id) => id !== this.selfId)
        : undefined,
    })

    this.findCameras()
    navigator.mediaDevices?.addEventListener?.('devicechange', this.findCameras)
    this.unlisten.push(() => navigator.mediaDevices?.removeEventListener?.('devicechange', this.findCameras))
    this.unlisten.push(
      space.on('changed', () => this.draw()),
      space.on('voice', () => this.draw()),
      space.on('signal', (env) => void this.onSignal(env)),
      space.on('data', (from, raw) => this.onMeshData(from, raw)),
      space.on('peers', () => {
        this.prunePeers()
        // Somebody new: they learn at once who is in the note.
        if (this.myNoteCursor) this.mesh?.broadcast(this.myNoteCursor)
        this.draw()
      }),
      space.on('status', () => {
        this.status()
        this.watchServer()
      }),
      space.on('fresh', (events) => this.noticeFresh(events)),
    )
    for (const env of space.presence.values()) void this.onSignal(env)

    this.showOwnLink()
    // Wanted only to share a screen: asked once the space is open, not while it opens.
    const probe = (): void => void probeHardwareEncoders(availableCodecs()).then((found) => (this.gpu = found))
    if ('requestIdleCallback' in window) requestIdleCallback(probe, { timeout: 3000 })
    else setTimeout(probe, 1000)

    this.timers.push(window.setInterval(() => void this.tick(), STATS_MS))
    this.timers.push(window.setInterval(() => this.tickTimers(), 1000))
    this.timers.push(window.setInterval(() => void this.sampleLink(), LINK_EVERY_MS))
    this.timers.push(
      window.setInterval(() => {
        if (this.myNoteCursor) this.mesh?.broadcast(this.myNoteCursor)
        this.showNoteCursors()
      }, NOTE_CURSOR_EVERY_MS),
    )
    this.boardButton.addEventListener('click', () => this.openBoard(this.boardButton))
    document.addEventListener('visibilitychange', this.onVisible)
    window.addEventListener(LOOKING_CHANGED, this.onVisible)
    window.addEventListener(PLAYING_CHANGED, this.onPlaying)
    window.addEventListener(LISTENING_CHANGED, this.onPlaying)
    window.addEventListener(MUTED_CHANGED, this.onPlaying)
    window.addEventListener(STATUS_CHANGED, this.onPlaying)
    window.addEventListener(VOLUMES_CHANGED, this.onVolumes)
    window.addEventListener(MIC_CHANGED, this.onMic)
    window.addEventListener('keydown', this.onShortcut)
    this.draw()
    this.status()
  }

  get sharingIn(): string | null {
    return this.capture ? this.space.room.id : null
  }

  private readonly onVisible = (): void => {
    this.announceMe()
    this.draw()
  }

  private readonly onPlaying = (): void => this.draw()

  private readonly onVolumes = (): void => {
    const keys = this.mutedKeysNow()
    const same = keys.size === this.mutedKeysSeen.size && [...keys].every((k) => this.mutedKeysSeen.has(k))
    if (same) return
    this.mutedKeysSeen = keys
    this.renderVoice()
  }

  /** Everyone currently in a voice channel that I've muted for myself. */
  private mutedKeysNow(): Set<string> {
    const keys = new Set<string>()
    for (const channel of this.chat?.channelInfo(true) ?? [{ name: DEFAULT_VOICE, label: DEFAULT_VOICE, topic: '', emoji: '', levels: [], nsfw: false, mediaOnly: false, noTalking: false }]) {
      for (const id of this.voice?.membersOf(channel.name) ?? []) {
        const key = this.keyOf(id)
        if (mutedFor(key)) keys.add(key)
      }
    }
    return keys
  }

  private readonly onMic = (): void => {
    const voice = micSettings().voice
    if (voice === this.voiceSeen) return
    this.voiceSeen = voice
    this.renderVoice()
  }

  private readonly onShortcut = (ev: KeyboardEvent): void => {
    if (ev.key === 'Escape' && this.railOpen) {
      this.showRail(null)
      return
    }
    if (ev.key === 'Escape' && this.watched.size > 0) {
      const target = ev.target as HTMLElement | null
      const writing = target?.closest('input, textarea, [contenteditable]') != null
      const menuOpen = document.querySelector('.menu') !== null
      if (!writing && !menuOpen) {
        this.stopWatching()
        this.draw()
        return
      }
    }
    const action = actionFor(ev)
    // On a whiteboard, its own keys come first: the search is not in view there anyway.
    if (action === 'search' && (ev.target as Element | null)?.closest?.('.whiteboard-view')) return
    if (action) {
      ev.preventDefault()
      this.runShortcut(action)
      return
    }
    if (!(ev.metaKey || ev.ctrlKey) || ev.shiftKey || ev.altKey) return
    if (/^[1-9]$/.test(ev.key)) {
      const wanted = (this.chat?.channels() ?? [])[Number(ev.key) - 1]
      if (!wanted) return
      ev.preventDefault()
      this.openChannel(wanted)
      this.chatPanel.focus()
    }
  }

  private runShortcut(action: Action): void {
    if (action === 'search') this.openSearchBox()
    else if (action === 'mute') this.toggleMute()
    else if (action === 'deafen') this.toggleDeafen()
    else if (action === 'share' && SHARES_SCREEN) void this.toggleShare()
    else if (action === 'leave') this.leaveVoice()
    else {
      const names = this.chat?.channels() ?? []
      const wanted = names[names.indexOf(this.channel) + (action === 'channel-up' ? -1 : 1)]
      if (!wanted) return
      this.openChannel(wanted)
      this.chatPanel.focus()
    }
  }

  private toggleMute(): void {
    const state = this.voice?.state
    if (!state?.channel) return
    if (state.muted && !this.voice?.canTalk) return void toast(NO_TALKING, 'info')
    this.voice?.setMuted(!state.muted)
    this.draw()
  }

  private toggleDeafen(): void {
    const state = this.voice?.state
    if (!state?.channel) return
    this.voice?.setDeafened(!state.deafened)
    this.draw()
  }

  destroy(): void {
    if (this.stopped) return
    this.stopped = true
    if (this.myNoteCursor) this.mesh?.broadcast(JSON.stringify({ t: 'ncur', n: null }))
    this.railBack?.(false)
    this.railBack = null
    document.removeEventListener('visibilitychange', this.onVisible)
    window.removeEventListener('pointerdown', this.searchAway, true)
    window.removeEventListener(LOOKING_CHANGED, this.onVisible)
    window.removeEventListener(PLAYING_CHANGED, this.onPlaying)
    window.removeEventListener(LISTENING_CHANGED, this.onPlaying)
    window.removeEventListener(MUTED_CHANGED, this.onPlaying)
    window.removeEventListener(STATUS_CHANGED, this.onPlaying)
    window.removeEventListener(VOLUMES_CHANGED, this.onVolumes)
    window.removeEventListener(MIC_CHANGED, this.onMic)
    window.removeEventListener('keydown', this.onShortcut)
    for (const t of this.timers) window.clearInterval(t)
    this.timers = []
    this.stopSharing()
    this.stopWatching()
    this.dock.stop()
    for (const off of this.unlisten) off()
    this.unlisten = []
    this.space.extras = () => ({})
    this.space.announce()
    this.bus = null
    useServedIce()
    void bookFor(this.server).flush()
    document.title = 'Nook'
    setTitleFace(null)
  }

  // Only the cosmetic maps: a relay outage empties the roster while media keeps flowing.
  private prunePeers(): void {
    const alive = new Set((this.mesh?.peers() ?? []).map((p) => p.id))
    const known = new Set([
      ...this.sharers.keys(),
      ...this.away,
      ...this.statusBy.keys(),
      ...this.quiet.keys(),
      ...this.filming,
      ...this.typing.keys(),
      ...this.noteCursors.keys(),
      ...this.watchingBy.keys(),
      ...this.playingBy.keys(),
      ...this.listeningBy.keys(),
      ...this.sounding.keys(),
    ])
    for (const id of known) if (!alive.has(id)) this.forgetSession(id)
  }

  private forgetSession(id: string): void {
    this.sharers.delete(id)
    this.away.delete(id)
    this.statusBy.delete(id)
    this.quiet.delete(id)
    this.filming.delete(id)
    this.voiceSince.delete(id)
    this.typing.delete(id)
    if (this.noteCursors.delete(id)) this.showNoteCursors()
    this.watchingBy.delete(id)
    this.playingBy.delete(id)
    this.listeningBy.delete(id)
    this.sounding.delete(id)
  }

  private peersById(): Map<string, MeshPeer> {
    return new Map((this.mesh?.peers() ?? []).map((p) => [p.id, p]))
  }

  private keyOf(session: string): string {
    return this.mesh?.peers().find((p) => p.id === session)?.key || session
  }

  private async onSignal(env: Envelope): Promise<void> {
    await this.mesh?.handle(env)

    const data = (env.data ?? {}) as Record<string, unknown>
    switch (env.type) {
      case 'announce': {
        this.onAnnounce(env.from, data)
        return
      }
      case 'hello': {
        if (!this.outStream || !this.mayWatch(env.from)) return
        this.closeWatcher(env.from)
        this.admitWatcher(env.from)
        return
      }
      case 'offer': {
        // Only a session we asked to watch can put a picture here.
        await this.watched
          .get(env.from)
          ?.peer?.onOffer(data as unknown as RTCSessionDescriptionInit)
        return
      }
      case 'answer': {
        await this.watchers.get(env.from)?.onAnswer(data as unknown as RTCSessionDescriptionInit)
        return
      }
      case 'ice': {
        // side names the connection, since one person can watch us while we watch them; none is an older peer.
        const side = typeof data.side === 'string' ? data.side : ''
        const forViewer = side === 'host' || (side === '' && !this.watchers.has(env.from))
        if (forViewer) {
          await this.watched
            .get(env.from)
            ?.peer?.onIce(data as unknown as RTCIceCandidateInit)
        } else if (this.watchers.has(env.from)) {
          await this.watchers.get(env.from)?.onIce(data as unknown as RTCIceCandidateInit)
        }
        return
      }
      case 'squality': {
        // Only the sharer of a stream we watch can say what is wrong with it.
        const entry = this.watched.get(env.from)
        if (!entry?.peer) return
        entry.told = isIssue(data.issue) ? data.issue : null
        entry.toldAt = Date.now()
        return
      }
      case 'vmove': {
        await this.onMoved(data)
        return
      }
      case 'bye': {
        this.closeWatcher(env.from)
        if (this.watched.has(env.from)) this.dropTile(env.from)
        this.forgetSession(env.from)
        this.draw()
        return
      }
      default:
        return
    }
  }

  private onAnnounce(from: string, data: Record<string, unknown>): void {
    const wasAway = this.away.has(from)
    if (data.away === true) this.away.add(from)
    else this.away.delete(from)

    const hadStatus = this.statusBy.get(from)
    const status = { mode: cleanPresence(data.status), text: cleanStatusText(data.statusText) }
    if (status.mode === 'online' && !status.text) this.statusBy.delete(from)
    else this.statusBy.set(from, status)
    if ((hadStatus?.mode ?? 'online') !== status.mode || (hadStatus?.text ?? '') !== status.text) this.draw()

    if (typeof data.voiceFor === 'number' && Number.isFinite(data.voiceFor) && data.voiceFor >= 0) {
      const since = Date.now() - data.voiceFor
      const had = this.voiceSince.get(from)
      // Announces repeat; the first answer is the best, unless they left and came back.
      if (!had || Math.abs(had - since) > 5000) this.voiceSince.set(from, since)
    } else {
      this.voiceSince.delete(from)
    }

    const wasQuiet = this.quiet.get(from)
    const quiet = data.deafened === true ? 'deafened' : data.muted === true ? 'muted' : null
    if (quiet) this.quiet.set(from, quiet)
    else this.quiet.delete(from)

    const wasFilming = this.filming.has(from)
    if (data.camera === true && typeof data.voice === 'string') this.filming.add(from)
    else this.filming.delete(from)
    if (wasFilming !== this.filming.has(from)) this.draw()

    const sharing =
      data.sharing === true ? NO_VOICE : typeof data.sharing === 'string' ? cleanChannel(data.sharing) : ''
    const wasSharing = this.sharers.get(from)
    if (sharing) this.sharers.set(from, sharing)
    else this.sharers.delete(from)
    if (sharing && !wasSharing && this.shareIsNew(sharing, data.sharingFor)) chirpStream()

    const game = cleanGameName(data.playing)
    const hadGame = this.playingBy.get(from)
    if (game) {
      const lasted = typeof data.playingFor === 'number' && Number.isFinite(data.playingFor) ? Math.max(0, data.playingFor) : 0
      // Announces repeat; keep the first start unless the game changed.
      const steam = cleanSteamId(data.steam)
      this.playingBy.set(from, hadGame?.name === game ? hadGame : { name: game, steam, since: Date.now() - lasted })
    } else {
      this.playingBy.delete(from)
    }

    const song = cleanListening(data.listening)
    const hadSong = this.listeningBy.get(from)
    if (song) this.listeningBy.set(from, song)
    else this.listeningBy.delete(from)
    if (`${hadSong?.title}|${hadSong?.artist}` !== `${song?.title}|${song?.artist}`) this.draw()

    const eyes = watchedSessions(data.watching)
    const hadEyes = (this.watchingBy.get(from) ?? []).join()
    if (eyes.length) this.watchingBy.set(from, eyes)
    else this.watchingBy.delete(from)

    if (wasQuiet !== this.quiet.get(from) || (hadGame?.name ?? '') !== game) this.draw()
    if (wasAway !== this.away.has(from) || (wasSharing ?? '') !== sharing || hadEyes !== eyes.join()) this.draw()
    if (!sharing && this.watched.has(from)) {
      this.dropTile(from)
      this.announceMe()
      this.draw()
    }
  }

  private noticeFresh(fresh: LogEvent[]): void {
    const chat = this.chat
    if (!chat) return
    this.doneTyping(fresh)
    // Only what you can read, from a channel you have not muted: a mention of you has its own sound.
    const heard = fresh.filter((e) => {
      if (e.kind !== 'said' || e.author === chat.me || !isNews(e.at)) return false
      const where = cleanChannel(String(e.body.channel ?? '')) || DEFAULT_CHANNEL
      return chat.mayEnter(chat.me, where) && chat.mayEnter(e.author, where) && !channelMuted(this.space.room.id, where)
    })
    if (heard.length) {
      const names = this.everybody()
      if (heard.some((e) => mentionsMe(String(e.body.text ?? ''), names, chat.me))) chirpMention()
      else chirpMessage()
    }
    this.noticeMentions(fresh)
  }

  private onMeshData(from: string, raw: string): void {
    if (this.takeTyping(from, raw) || this.takeNoteCursor(from, raw) || this.takeSound(from, raw) || this.takeRemoteSound(from, raw)) return
    this.takeSpoken(from, raw)
  }

  private sayTyping(): void {
    const now = Date.now()
    if (now - this.lastTypingSent < TYPING_EVERY_MS) return
    this.lastTypingSent = now
    this.mesh?.broadcast(JSON.stringify({ t: 'typing', c: this.channel }))
  }

  private takeTyping(from: string, raw: string): boolean {
    const note = parseNote<{ c?: unknown }>(raw, 'typing')
    if (!note) return false
    this.typing.set(from, {
      channel: typeof note.c === 'string' ? cleanChannel(note.c) : DEFAULT_CHANNEL,
      at: Date.now(),
    })
    this.showTyping()
    window.setTimeout(() => {
      if (!this.stopped) this.showTyping()
    }, TYPING_FOR_MS + 100)
    return true
  }

  private sayNoteCursor(note: string | null, start: number, end: number): void {
    const raw = JSON.stringify(note ? { t: 'ncur', n: note, s: start, e: end } : { t: 'ncur', n: null })
    this.myNoteCursor = note ? raw : null
    this.mesh?.broadcast(raw)
  }

  private takeNoteCursor(from: string, raw: string): boolean {
    const line = parseNote<{ n?: unknown; s?: unknown; e?: unknown }>(raw, 'ncur')
    if (!line) return false
    const note = typeof line.n === 'string' ? cleanNoteId(line.n) : ''
    const place = (v: unknown): number => (Number.isInteger(v) && (v as number) >= -1 && (v as number) <= MAX_TEXT ? (v as number) : -1)
    if (!note) {
      this.noteCursors.delete(from)
    } else {
      const start = place(line.s)
      const end = start < 0 ? -1 : place(line.e) < 0 ? start : place(line.e)
      const had = this.noteCursors.get(from)
      const key = this.peersById().get(from)?.key ?? ''
      const now = Date.now()
      const moved = !had || had.note !== note || had.cursor.start !== start || had.cursor.end !== end
      // The same object each time: the editor moves it along with what is written here.
      const cursor = had?.cursor ?? { key, name: '', start, end, movedAt: now }
      cursor.key = key || cursor.key
      cursor.start = start
      cursor.end = end
      if (moved && start >= 0) cursor.movedAt = now
      this.noteCursors.set(from, { note, heard: now, cursor })
    }
    this.showNoteCursors()
    return true
  }

  /** Gives the open note the others in it, once each, the one who moved last for a person on two devices. */
  private showNoteCursors(): void {
    const open = this.noteEditor?.openId
    const me = this.chat?.me ?? ''
    const cutoff = Date.now() - NOTE_CURSOR_FOR_MS
    const byKey = new Map<string, NoteCursor>()
    for (const [session, seen] of this.noteCursors) {
      if (seen.heard < cutoff) {
        this.noteCursors.delete(session)
        continue
      }
      const c = seen.cursor
      if (seen.note !== open || !c.key || c.key === me) continue
      c.name = this.chat?.nameOf(c.key) || shortKey(c.key)
      const other = byKey.get(c.key)
      if (!other || c.movedAt > other.movedAt) byKey.set(c.key, c)
    }
    const others = [...byKey.values()].sort((a, b) => (a.key < b.key ? -1 : 1))
    const sig = `${open}|${others.map((c) => `${c.key}:${c.name}:${c.start}:${c.end}:${c.movedAt}`).join('|')}`
    if (sig === this.noteCursorsSig) return
    this.noteCursorsSig = sig
    this.noteEditor?.setOthers(others)
  }

  /** What somebody was typing has come: they are not typing now, whatever their last note said. */
  private doneTyping(fresh: LogEvent[]): void {
    const authors = new Set(fresh.filter((e) => e.kind === 'said').map((e) => e.author))
    if (authors.size === 0 || this.typing.size === 0) return
    const peers = this.peersById()
    let cleared = false
    for (const session of [...this.typing.keys()]) {
      if (!authors.has(peers.get(session)?.key ?? '')) continue
      this.typing.delete(session)
      cleared = true
    }
    if (cleared) this.showTyping()
  }

  private showTyping(): void {
    const cutoff = Date.now() - TYPING_FOR_MS
    const peers = this.peersById()
    const people = new Map<string, string>()
    for (const [session, note] of this.typing) {
      if (note.at < cutoff) {
        this.typing.delete(session)
        continue
      }
      if (note.channel !== this.channel) continue
      const key = peers.get(session)?.key || session
      people.set(key, this.chat?.nameOf(key) || shortKey(key))
    }
    this.chatPanel.setTyping([...people.values()])
  }

  /** The sounds people added here, by wire id. */
  private allSounds(): Sound[] {
    return (this.chat?.boardSounds() ?? []).map((b) => ({ id: CUSTOM + b.id, label: b.label, emoji: b.emoji, group: b.group }))
  }

  private allGroups(): SoundGroup[] {
    return (this.chat?.boardGroups() ?? []).map((g) => ({ id: g.id, label: g.label, emoji: g.emoji }))
  }

  private findSound(id: string): Sound | null {
    return this.allSounds().find((s) => s.id === id) ?? null
  }

  private findSoundByName(text: string): Sound | null {
    const want = text.trim().toLowerCase().replace(/\s+/g, '')
    if (!want) return null
    return this.allSounds().find((s) => s.label.toLowerCase().replace(/\s+/g, '') === want) ?? null
  }

  /** Decoded once, then kept: a sound somebody added is fetched and opened like any file. */
  private clip(id: string): Promise<AudioBuffer | null> {
    const had = this.clips.get(id)
    if (had) return had
    const board = this.chat?.boardSounds().find((b) => CUSTOM + b.id === id)
    if (!board) return Promise.resolve(null)
    const work = filesFor(this.space)
      .open(board.file)
      .then((blob) => blob.arrayBuffer())
      .then((bytes) => decodeClip(bytes))
      .catch(() => {
        this.clips.delete(id)
        return null
      })
    this.clips.set(id, work)
    return work
  }

  /** Opened ahead, so the first play of an added sound is not late. */
  private warmClips(): void {
    for (const b of this.chat?.boardSounds() ?? []) void this.clip(CUSTOM + b.id)
  }

  /** Resolves with how long it plays, or 0 when it does not play here. */
  private async play(id: string): Promise<number> {
    if (!id.startsWith(CUSTOM)) return 0
    const buffer = await this.clip(id)
    return buffer ? playClip(id, buffer) : 0
  }

  /** The talking ring round whoever played a sound, while it plays. No toast: the ring says who. */
  private ringFor(session: string, label: string, seconds: number): void {
    const ms = (seconds > 0 ? seconds : SOUND_RING_S) * 1000
    const until = Date.now() + ms
    this.sounding.set(session, { until, label })
    this.renderVoice()
    window.setTimeout(() => {
      if (this.stopped || this.sounding.get(session)?.until !== until) return
      this.sounding.delete(session)
      this.renderVoice()
    }, ms + 50)
  }

  private soundingNow(session: string): { until: number; label: string } | null {
    const on = this.sounding.get(session)
    return on && on.until > Date.now() ? on : null
  }

  private sendSound(id: string): void {
    if (!this.chat?.can('soundboard')) {
      toast('Your level cannot use the soundboard.', 'warn')
      return
    }
    const sound = this.findSound(id)
    if (!sound) return
    const here = this.voice?.state.channel
    if (!here) {
      toast('Join a voice channel to play sounds. Only the people in it hear them.', 'warn')
      return
    }
    // Played as fast as it is clicked; a flood beyond that is only thinned out.
    const now = Date.now()
    if (now - this.soundSentAt < SOUND_EVERY_MS) return
    const wait = soundWait(this.soundsSent, now)
    if (wait > 0) {
      const minutes = Math.max(1, Math.ceil(wait / 60_000))
      toast(`That is ${SOUNDS_PER_HOUR} sounds in the last hour. The next one can go in ${minutes} minute${minutes === 1 ? '' : 's'}.`, 'warn', 5000)
      return
    }
    this.soundSentAt = now
    this.soundsSent = [...this.soundsSent.filter((t) => t > now - SOUND_HOUR_MS), now]
    if (this.room) noteSoundSent(this.room.id, now)
    this.mesh?.broadcast(JSON.stringify({ t: 'sound', s: sound.id, v: here }))
    if (this.voice?.state.deafened) {
      this.ringFor(this.selfId, sound.label, 0)
      return
    }
    void this.play(sound.id).then((seconds) => {
      if (!seconds) toast(`${sound.label} went out. Your own sounds are off in Settings.`, 'info', 4000)
      this.ringFor(this.selfId, sound.label, seconds)
    })
  }

  private takeSound(from: string, raw: string): boolean {
    const note = parseNote<{ s?: unknown; v?: unknown }>(raw, 'sound')
    if (!note) return false
    const sound = typeof note.s === 'string' ? this.findSound(note.s) : null
    if (!sound) return true
    // Played by somebody whose level has no soundboard: a changed app, so nobody hears it.
    if (!this.chat?.log.can(this.keyOf(from), 'soundboard')) return true
    // Only for the people standing in the same voice channel as the one who played it.
    const here = this.voice?.state.channel
    if (!here || note.v !== here || this.voice?.whereIs(from) !== here) return true
    if (!allowNow(this.soundHeard, this.keyOf(from), SOUND_EVERY_MS)) return true
    if (!soundTurn(this.soundHour, this.keyOf(from))) return true
    if (this.voice?.state.deafened) {
      this.ringFor(from, sound.label, 0)
      return true
    }
    void this.play(sound.id).then((seconds) => this.ringFor(from, sound.label, seconds))
    return true
  }

  /** Asks the device of yours that is in the call to play the sound. It is not played here. */
  private sendRemoteSound(id: string): void {
    if (!this.space.askSound(id)) toast('Your other device has left the call.', 'warn')
  }

  /**
   * A sound asked for by another device of yours. Only your own key may ask, and only while this
   * device is in that channel: it then plays the sound as itself, as if it had been clicked here.
   */
  private takeRemoteSound(from: string, raw: string): boolean {
    const note = parseNote<{ s?: unknown; v?: unknown }>(raw, 'remote')
    if (!note) return false
    if (from === this.selfId || this.keyOf(from) !== this.chat?.me) return true
    const here = this.voice?.state.channel
    if (!here || isCallChannel(here) || note.v !== here || typeof note.s !== 'string') return true
    this.sendSound(note.s)
    return true
  }

  private openRemoteBoard(anchor: HTMLElement): void {
    if (!this.chat?.can('soundboard')) {
      toast('Your level cannot use the soundboard.', 'warn')
      return
    }
    this.warmClips()
    openSoundboard({
      anchor,
      onPick: (id) => this.sendRemoteSound(id),
      sounds: this.allSounds(),
      groups: this.allGroups(),
      onManage: () => void this.openSpaceSettings('soundboard'),
      onAdd: () => void this.addSound(),
      clip: (id) => this.clip(id),
    })
  }

  private openBoard(anchor: HTMLElement | null): void {
    if (!this.chat?.can('soundboard')) {
      toast('Your level cannot use the soundboard.', 'warn')
      return
    }
    const button = anchor ?? this.voiceList.querySelector<HTMLElement>('button[aria-label="Soundboard"]')
    if (!button) {
      toast('Join a voice channel to play sounds.', 'warn')
      return
    }
    this.warmClips()
    openSoundboard({
      anchor: button,
      onPick: (id) => this.sendSound(id),
      sounds: this.allSounds(),
      groups: this.allGroups(),
      onManage: () => void this.openSpaceSettings('soundboard'),
      onAdd: () => void this.addSound(),
      clip: (id) => this.clip(id),
    })
  }

  /** Whoever added a sound or made a group may change it, and so may a channel keeper. */
  private mayChangeBoard(maker: string | undefined): boolean {
    const chat = this.chat
    return !!maker && !!chat && (maker === chat.me || chat.can('channels'))
  }

  /** Asks first. `id` is the wire id, with CUSTOM before it. */
  private async removeSound(id: string): Promise<void> {
    const sound = this.findSound(id)
    if (!sound || !(await confirmDanger(`Take ${sound.label} off the soundboard?`, 'It goes for everybody.', 'Take off'))) return
    await this.publish((c) => c.dropBoardSound(id.slice(CUSTOM.length)))
  }

  /** Puts a sound in a group, or in none with ''. */
  private async moveSound(id: string, group: string): Promise<void> {
    await this.publish((c) => c.moveBoardSound(id.slice(CUSTOM.length), group))
  }

  /** Asks first. Its sounds stay, outside any group. */
  private async removeGroup(id: string): Promise<void> {
    const group = this.allGroups().find((g) => g.id === id)
    if (!group || !(await confirmDanger(`Take the group ${group.label} off?`, 'It goes for everybody. Its sounds stay, outside any group.', 'Take off'))) return
    await this.publish((c) => c.dropBoardGroup(id))
  }

  /** The soundboard, for the space settings. */
  private boardActions(): SoundboardActions {
    const reopen = (): void => {
      if (this.settingsOpen === 'space') void this.openSpaceSettings('soundboard')
    }
    const after = (work: Promise<unknown>): Promise<void> => work.then(reopen)
    const chat = this.chat
    return {
      groups: () =>
        (chat?.boardGroups() ?? []).map((g) => ({ id: g.id, label: g.label, emoji: g.emoji, mayChange: this.mayChangeBoard(g.maker) })),
      sounds: () =>
        (chat?.boardSounds() ?? []).map((b) => ({
          id: CUSTOM + b.id,
          label: b.label,
          emoji: b.emoji,
          group: b.group,
          by: b.maker === chat?.me ? 'you' : chat?.nameOf(b.maker) || shortKey(b.maker),
          mayChange: this.mayChangeBoard(b.maker),
        })),
      play: (id) => {
        void this.play(id).then((seconds) => {
          if (!seconds) toast('Sounds are off. Turn them on in your own Settings to hear them.', 'info', 4000)
        })
      },
      add: (group) => after(this.addSound(group)),
      addGroup: () => after(this.saveGroup(null)),
      edit: (id) => after(this.editSound(id)),
      remove: (id) => after(this.removeSound(id)),
      move: (id, group) => after(this.moveSound(id, group)),
      editGroup: (id) => after(this.saveGroup(id)),
      removeGroup: (id) => after(this.removeGroup(id)),
    }
  }

  /** `group` is the group the sound goes in at first, or '' for none. */
  private async addSound(group = ''): Promise<void> {
    // In a browser the file comes first, from the click itself; the desktop app asks for a file or a link.
    let file: File | null = null
    if (!canUseYouTube()) {
      const pick = h('input', { type: 'file' })
      pick.accept = 'audio/*,video/*'
      file = await new Promise<File | null>((ok) => {
        pick.addEventListener('change', () => ok(pick.files?.[0] ?? null), { once: true })
        pick.addEventListener('cancel', () => ok(null), { once: true })
        pick.click()
      })
      if (!file) return
    }
    const made = await makeSound({ file, groups: this.allGroups(), group })
    if (!made) return
    if (made.file.size > MAX_SOUND_BYTES) {
      toast(`A sound may be at most ${Math.round(MAX_SOUND_BYTES / 1024 / 1024)} MB.`, 'warn')
      return
    }
    try {
      // Checked as every player will open it, before it goes out.
      await decodeClip(await made.file.arrayBuffer())
    } catch {
      toast('That sound could not be opened after the cut.', 'warn')
      return
    }
    try {
      const sent = await filesFor(this.space).send(made.file, () => undefined, new AbortController().signal)
      await this.publish((c) => c.addBoardSound(randomId(), made.name, made.emoji || '🔊', sent, made.group))
    } catch (err) {
      toast(err instanceof Error ? err.message : 'That sound could not be added.', 'bad')
    }
  }

  private async editSound(id: string): Promise<void> {
    const sound = this.findSound(id)
    if (!sound) return
    const answer = await askSound(`Change ${sound.label}`, sound.label, sound.emoji, 'Save')
    if (!answer) return
    const name = answer.name.trim() || sound.label
    if (name === sound.label && answer.emoji === sound.emoji) return
    await this.publish((c) => c.editBoardSound(id.slice(CUSTOM.length), name, answer.emoji))
  }

  /** Makes a soundboard group, or with an id renames that one. */
  private async saveGroup(id: string | null): Promise<void> {
    const had = id ? this.allGroups().find((g) => g.id === id) : null
    if (id && !had) return
    const answer = await askSound(had ? `Change ${had.label}` : 'New group', had?.label ?? '', had?.emoji ?? '📁', had ? 'Save' : 'Create group')
    const name = answer?.name.trim() ?? ''
    if (!answer || !name) return
    if (had && name === had.label && answer.emoji === had.emoji) return
    await this.publish((c) => c.saveBoardGroup(had?.id ?? randomId(), name, answer.emoji || '📁'))
  }

  private sendSpoken(arg: string): void {
    if (!this.chat || !this.mesh) return
    const text = arg.trim().slice(0, TTS_MAX_CHARS)
    if (!text) {
      toast('Say what to speak: /tts hello everybody', 'warn')
      return
    }
    if (Date.now() - this.ttsSentAt < TTS_EVERY_MS) {
      toast('Easy. One spoken line every five seconds.', 'warn')
      return
    }
    this.ttsSentAt = Date.now()
    this.mesh.broadcast(JSON.stringify({ t: 'tts', c: this.channel, x: text }))
    void this.publish((c) => c.say(text, this.channel))
    speak(text)
  }

  private takeSpoken(from: string, raw: string): boolean {
    const note = parseNote<{ x?: unknown; c?: unknown }>(raw, 'tts')
    if (!note) return false
    if (typeof note.x !== 'string') return true
    // Spoken to whoever has its text channel open, as the line also lands there, and only from
    // somebody who may write in it.
    const channel = typeof note.c === 'string' ? cleanChannel(note.c) : ''
    const key = this.keyOf(from)
    const chat = this.chat
    if (!chat || !channel || channel !== this.channel || chat.authority().isKicked(key) || !chat.mayEnter(key, channel)) return true
    if (!allowNow(this.ttsHeard, key, TTS_EVERY_MS)) return true
    speak(note.x.slice(0, TTS_MAX_CHARS))
    return true
  }

  private markRead(channel: string): void {
    // Not while the window is away, in the tray or behind another: it waits until you look.
    if (!nookInView()) return
    const top = this.chat?.highWater(channel) ?? 0
    if (top <= (this.read[channel] ?? 0)) return
    this.read[channel] = top
    void this.remember({ read: this.read })
  }

  private noticeMentions(fresh: LogEvent[]): void {
    const chat = this.chat
    if (!chat) return
    const names = this.everybody()
    for (const e of fresh) {
      if (e.kind !== 'said' || e.author === chat.me || !isNews(e.at)) continue
      const text = String(e.body.text ?? '')
      if (!mentionsMe(text, names, chat.me)) continue
      const who = chat.nameOf(e.author) || shortKey(e.author)
      const where = cleanChannel(String(e.body.channel ?? '')) || DEFAULT_CHANNEL
      // The system notification comes from main.ts, for every space alike.
      if (!chat.mayEnter(chat.me, where) || !chat.mayEnter(e.author, where)) continue
      if (where === this.channel && !this.thread) continue
      if (channelMuted(this.space.room.id, where)) continue
      toast(`${who} mentioned you in #${where}`, 'info', 8000, {
        label: 'Go',
        run: () => this.openChannel(where),
      })
    }
  }

  /** The menu on a text channel: your own mute, and Edit channel for whoever keeps the channels. Its place changes with a drag, or in its settings. */
  private channelActions(channel: ChannelInfo): MenuItem[] {
    const room = this.space.room.id
    const mutedItself = channelMutedItself(room, channel.name)
    const mute: MenuItem = spaceMuted(room)
      ? { label: 'Muted with the space', note: 'Unmute the space to hear from it', run: () => muteSpace(room, false) }
      : {
          label: mutedItself ? 'Unmute' : 'Mute',
          lead: h('span', { class: 'menu-icon' }, [icon(mutedItself ? 'bell' : 'bell-off', 16)]),
          run: () => muteChannel(room, channel.name, !mutedItself),
        }
    if (!this.chat?.can('channels')) return [mute]
    return [mute, this.editItem(channel.name, false)]
  }

  /** The menu on a voice channel, for whoever keeps the channels. Its place changes with a drag, or in its settings. */
  private voiceChannelActions(channel: ChannelInfo): MenuItem[] {
    return [this.editItem(channel.name, true)]
  }

  private editItem(name: string, voice: boolean): MenuItem {
    return {
      label: 'Edit channel',
      lead: h('span', { class: 'menu-icon' }, [icon('settings', 16)]),
      run: () => void this.openChannelSettings(name, voice),
    }
  }

  /** The settings of one channel, on a page of their own: everything about it in one place. */
  private async openChannelSettings(name: string, voice: boolean, start?: string, fromSpace = false): Promise<void> {
    const chat = this.chat
    const channel = chat?.channelInfo(voice).find((c) => c.name === name)
    if (!chat || !channel) return
    if (!chat.can('channels')) {
      toast('Your level cannot change channels.', 'warn')
      return
    }
    const { channelSettingsView } = await import('./channel-settings')
    if (this.stopped) return
    const levels = chat.levels()
    const isDefault = name === (voice ? DEFAULT_VOICE : DEFAULT_CHANNEL)
    // After a change the page draws again, from what the log says now.
    const again = (tab: string): void => {
      if (this.settingsOpen === 'channel') void this.openChannelSettings(name, voice, tab, fromSpace)
    }
    // Opened from the Channels tab of the space's settings: back goes there.
    const back = (): void => (fromSpace ? void this.openSpaceSettings('channels') : this.closeSettings())
    clear(this.root)
    this.settingsOpen = 'channel'
    this.root.append(
      channelSettingsView({
        channel,
        voice,
        isDefault,
        keptTo: channel.levels.map((id) => levels.find((l) => l.id === id)?.name ?? '').filter(Boolean),
        save: async (change) => {
          if (change.label !== undefined) await this.publish((c) => c.labelChannel(name, change.label!, voice))
          if (change.emoji !== undefined) await this.publish((c) => c.setChannelEmoji(name, change.emoji!, voice))
          if (change.topic !== undefined) await this.publish((c) => c.setTopic(name, change.topic!))
          again('overview')
        },
        setNsfw: (on) => this.publish((c) => c.setNsfw(name, on)).then(() => undefined),
        setMediaOnly: (on) => this.publish((c) => c.setMediaOnly(name, on)).then(() => undefined),
        setNoTalking: (on) => this.publish((c) => c.setNoTalking(name, on)).then(() => undefined),
        chooseLevels: async () => {
          const choices = levels.filter((l) => l.id !== OWNER).map((l) => ({ id: l.id, name: l.name, colour: l.colour }))
          const picked = await pickSome(
            voice ? `Who can see and join ${channel.label}` : `Who can see ${channel.label}`,
            'Tick nobody for everybody. The owner, and whoever can change channels, always get in.',
            choices,
            channel.levels,
          )
          if (picked === null) return
          await this.publish((c) => c.setChannelLevels(name, picked, voice))
          again('access')
        },
        remove: async () => {
          const sure = voice
            ? await confirmDanger(`Delete the voice channel ${channel.label}?`, 'Anybody in it now is taken out.', 'Delete')
            : await confirmDanger(
                `Delete ${channel.label}?`,
                'Everything said in it goes with it, on every device that reads the log. It cannot be undone.',
                'Delete',
              )
          if (!sure) return
          if (voice && this.voice?.state.channel === name) this.leaveVoice()
          if (!voice && this.channel === name) this.openChannel(DEFAULT_CHANNEL)
          await this.publish((c) => c.dropChannel(name, voice))
          back()
        },
        start,
        back,
      }),
    )
  }

  private runCommand(line: string): boolean {
    const [word, ...rest] = line.slice(1).split(' ')
    const name = word.toLowerCase()
    const arg = rest.join(' ').trim()
    const chat = this.chat
    if (!chat) return false

    const needsAdmin = (): boolean => {
      if (chat.can('channels')) return false
      toast('Your level cannot change channels.', 'warn')
      return true
    }

    switch (name) {
      case 'me': {
        if (!arg) return true
        void this.publish((c) => c.say(arg, this.channel, null, false, true))
        return true
      }
      case 'poll': {
        void this.newPoll(arg)
        return true
      }
      case 'tts': {
        this.sendSpoken(arg)
        return true
      }
      case 'gif': {
        void this.openGifPicker(arg)
        return true
      }
      case 'sound': {
        if (!arg) {
          this.openBoard(null)
          return true
        }
        const sound = this.findSoundByName(arg)
        if (!sound) {
          const names = this.allSounds().map((s) => (s.id.startsWith(CUSTOM) ? s.label : s.id))
          toast(`No sound called ${arg}. There is: ${names.join(', ')}`, 'warn', 7000)
          return true
        }
        this.sendSound(sound.id)
        return true
      }
      case 'shrug': {
        // Escaped so the markdown formatter keeps the arm and the underscores.
        const text = `${arg} \u00af\\\\\\_(\u30c4)\\_/\u00af`.trim()
        void this.publish((c) => c.say(text, this.channel))
        return true
      }
      case 'nick': {
        const next = cleanName(arg)
        if (!next) {
          toast('Say what to call you: /nick your name', 'warn')
          return true
        }
        saveDisplayName(next)
        this.rename(next)
        return true
      }
      case 'topic': {
        if (needsAdmin()) return true
        void this.publish((c) => c.setTopic(this.channel, arg))
        return true
      }
      case 'rename': {
        if (needsAdmin()) return true
        const label = arg.slice(0, 32)
        if (!label) {
          toast('Say what to call it: /rename the new name', 'warn')
          return true
        }
        void this.publish((c) => c.labelChannel(this.channel, label))
        return true
      }
      case 'dm':
      case 'msg': {
        const found = this.personNamedAtStart(arg)
        if (!found) {
          toast(`Nobody here is called ${arg.split(' ')[0] || 'that'}.`, 'warn')
          return true
        }
        const [key, who] = found
        const text = arg.slice(who.length).trim()
        this.openDirect(key)
        if (text) void this.publish((c) => c.sayDirect(key, text))
        return true
      }
      case 'invite': {
        void this.inviteLink().then(copyText).then((ok) =>
          toast(ok ? 'Invite link copied.' : 'Could not copy it.', ok ? 'info' : 'warn'),
        )
        return true
      }
      case 'leave': {
        void this.leaveSpace()
        return true
      }
      case 'help': {
        toast(COMMANDS.map((c) => `/${c.name}`).join('  '), 'info', 9000)
        return true
      }
      default:
        toast(`There is no /${name}. Try /help.`, 'warn')
        return true
    }
  }

  private personNamedAtStart(line: string): [string, string] | undefined {
    const wanted = line.toLowerCase()
    return [...this.everybody()]
      .filter(([, who]) => {
        const low = who.toLowerCase()
        return low !== '' && (wanted === low || wanted.startsWith(`${low} `))
      })
      .sort((a, b) => b[1].length - a[1].length)[0]
  }

  private openDirect(key: string): void {
    this.onDirectOut(this.space, key)
  }

  private openThread(rootId: string | null): void {
    this.showRail(null)
    this.closePage()
    this.chatPanel.keepDraft()
    this.thread = rootId
    this.chatPanel.useDraft(rootId ? `thread:${rootId}` : this.channel)
    this.chatPanel.setThread(rootId)
    this.closeSearch()
    this.drawNow()
    if (rootId) this.chatPanel.focus()
  }

  private renderSearch(): void {
    const raw = this.searchInput.value.trim()
    clear(this.searchResults)
    const asking = raw.length > 0 || this.searchKind !== 'all'
    const shown = this.searchShown
    this.searchResults.classList.toggle('hidden', !shown)
    if (shown) window.addEventListener('pointerdown', this.searchAway, true)
    else window.removeEventListener('pointerdown', this.searchAway, true)
    const chat = this.chat
    if (!shown || !chat) return

    const q = parseSearch(raw, this.everybody())
    const chips = h('div', { class: 'search-kinds', role: 'radiogroup', ariaLabel: 'Show' })
    for (const [kind, label] of SEARCH_KINDS) {
      const on = this.searchKind === kind
      const chip = h('button', {
        class: `search-kind${on ? ' on' : ''}`,
        text: label,
        role: 'radio',
        // mousedown, so the box keeps the focus and the search stays open.
        on: {
          mousedown: (ev) => ev.preventDefault(),
          click: () => {
            this.searchKind = kind
            this.renderSearch()
          },
        },
      })
      chip.setAttribute('aria-checked', String(on))
      chips.append(chip)
    }
    this.searchResults.append(chips)

    // With nothing asked yet, the newest messages, as the place to start.
    const hits = this.searchHits(chat, q, chat.log.names())
    if (!asking) {
      this.searchResults.append(
        h('div', {
          class: 'search-note tiny faint',
          text: hits.length ? 'Latest messages. Type to search, or narrow it with from:, in: or has:.' : 'Nothing has been said here yet.',
        }),
      )
    } else if (hits.length === 0) {
      this.searchResults.append(
        h('div', { class: 'search-note tiny faint', text: 'Nothing matches that.' }),
        h('div', {
          class: 'search-note tiny faint',
          text: 'Try from:alice, in:general, has:file, has:image, has:link, has:code, has:poll.',
        }),
      )
      return
    }
    if (asking) {
      this.searchResults.append(
        h('div', {
          class: 'search-note tiny faint',
          text: `${hits.length}${hits.length === SEARCH_LIMIT ? '+' : ''} in this space`,
        }),
      )
    }
    const labels = new Map(chat.channelInfo().map((c) => [c.name, c.label]))
    for (const m of hits) {
      const where = `#${labels.get(m.channel) || m.channel}${m.inThread ? ' · thread' : ''}`
      this.searchResults.append(this.chatPanel.searchCard(m, where, q.words, () => this.goTo(m)))
    }
  }

  private searchHits(chat: RoomChat, q: SearchQuery, names: Map<string, string>): Message[] {
    const labels = new Map(chat.channelInfo().map((c) => [c.name, c.label]))
    return chat.log
      .messages()
      .filter((m) => {
        if (q.words && !m.text.toLowerCase().includes(q.words)) return false
        if (q.fromKey) {
          if (m.author !== q.fromKey) return false
        } else if (q.from) {
          const who = (names.get(m.author) ?? '').toLowerCase()
          if (!who.startsWith(q.from) && !m.author.startsWith(q.from)) return false
        }
        if (q.in) {
          const label = (labels.get(m.channel) ?? m.channel).toLowerCase()
          if (!m.channel.startsWith(q.in) && !label.startsWith(q.in)) return false
        }
        if (q.has && HAS_WORDS[q.has] && !isKind(m, HAS_WORDS[q.has])) return false
        return isKind(m, this.searchKind)
      })
      .sort((a, b) => b.lamport - a.lamport)
      .slice(0, SEARCH_LIMIT)
  }

  private goTo(m: Message): void {
    this.closeSearch()
    if (m.inThread && m.replyTo) this.openThread(m.replyTo)
    else if (this.thread) this.openThread(null)
    // From a note too, which sits in place of the channel it came from.
    if (m.channel !== this.channel || this.noteId || this.boardId) this.openChannel(m.channel)
    this.drawNow()
    window.setTimeout(() => this.chatPanel.jump(m.id), 40)
  }

  private closeSearch(): void {
    this.searchInput.value = ''
    this.searchKind = 'all'
    this.searchShown = false
    this.searchResults.classList.add('hidden')
    window.removeEventListener('pointerdown', this.searchAway, true)
    clear(this.searchResults)
    this.closeSearchNames()
    this.searchWrap.classList.remove('open')
  }

  private suggestSearchNames(): void {
    const input = this.searchInput
    const caret = input.selectionStart ?? input.value.length
    // What follows the last from: up to the caret, spaces and all, for a name like Jin Yang.
    const asked = /(?:^|\s)from:([^:]*)$/i.exec(input.value.slice(0, caret))
    if (!asked || this.everybody().size === 0) {
      this.closeSearchNames()
      return
    }

    const wanted = asked[1].toLowerCase()
    const hits = [...this.everybody().values()]
      .filter((who) => who && who.toLowerCase().startsWith(wanted))
      .slice(0, 6)
    if (hits.length === 0) {
      this.closeSearchNames()
      return
    }

    const list = this.searchNames ?? h('div', { class: 'mention-pop' })
    clear(list)
    hits.forEach((who, i) => {
      list.append(
        h('button', {
          class: `mention-option${i === 0 ? ' on' : ''}`,
          text: who,
          // mousedown, because the blur a click causes would close the list first.
          on: { mousedown: (ev) => { ev.preventDefault(); this.takeSearchName(who) } },
        }),
      )
    })
    if (!this.searchNames) {
      this.searchNames = list
      document.body.append(list)
    }
    placeNear(list, input)
  }

  private onSearchKey(ev: KeyboardEvent): boolean {
    const list = this.searchNames
    if (!list) return false
    const options = [...list.querySelectorAll('.mention-option')]
    const at = options.findIndex((el) => el.classList.contains('on'))
    if (ev.key === 'ArrowDown' || ev.key === 'ArrowUp') {
      const next = (at + (ev.key === 'ArrowDown' ? 1 : options.length - 1)) % options.length
      options[at]?.classList.remove('on')
      options[next]?.classList.add('on')
      ev.preventDefault()
      return true
    }
    if (ev.key === 'Enter' || ev.key === 'Tab') {
      const who = options[at === -1 ? 0 : at]?.textContent ?? ''
      if (who) this.takeSearchName(who)
      ev.preventDefault()
      return true
    }
    if (ev.key === 'Escape') {
      this.closeSearchNames()
      ev.preventDefault()
      return true
    }
    return false
  }

  private takeSearchName(who: string): void {
    const input = this.searchInput
    const caret = input.selectionStart ?? input.value.length
    const head = input.value.slice(0, caret)
    // From the from: being typed, which may have spaces in it already.
    const asked = /(?:^|\s)(from:[^:]*)$/i.exec(head)
    const start = asked ? head.length - asked[1].length : head.length - (/\S*$/.exec(head)?.[0].length ?? 0)
    const tail = input.value.slice(caret)
    const insert = `from:${who}${tail.startsWith(' ') ? '' : ' '}`
    input.value = input.value.slice(0, start) + insert + tail
    const at = start + insert.length
    input.setSelectionRange(at, at)
    this.closeSearchNames()
    input.focus()
    this.renderSearch()
  }

  private closeSearchNames(): void {
    this.searchNames?.remove()
    this.searchNames = null
  }

  private async publish(make: (chat: RoomChat) => Promise<unknown>): Promise<void> {
    if (!this.chat) return
    await make(this.chat)
  }

  private draw(): void {
    if (this.stopped || this.drawQueued) return
    this.drawQueued = true
    requestAnimationFrame(() => {
      this.drawQueued = false
      this.drawNow()
    })
  }

  private drawNow(): void {
    const chat = this.chat
    if (this.stopped || !chat) return
    if (!this.loaded) {
      this.loaded = true
      this.shell.classList.remove('loading')
    }
    this.shell.classList.toggle('syncing', this.space.syncing)
    this.showRemoved(chat)
    this.showOwnLink()
    this.chatPanel.canPin = chat.can('pin')
    this.chatPanel.canDelete = chat.can('delete')
    this.chatPanel.canRelocate = chat.can('relocate')
    this.chatPanel.linkFor = (m) => messageLink(this.space.room.id, m.id)
    this.chatPanel.relocateTargets = (m) =>
      chat.channelInfo().filter((c) => c.name !== m.channel && chat.mayEnter(m.author, c.name))
    this.chatPanel.personMenu = (key) => {
      if (key === chat.me || chat.log.hooks().some((hook) => hook.pub === key)) return []
      const role = chat.roles().get(key) ?? 'member'
      const here = this.roster().some((r) => r.key === key && r.here)
      return this.personMenu(key, role, false, here)
    }
    const auth = chat.authority()
    this.chatPanel.colourOf = (key) => auth.levelOf(key).colour
    this.chatPanel.setNames(this.everybody(), chat.log.avatars(), chat.log.bots())
    this.chatPanel.setReadMark(this.thread ? 0 : this.readWhenOpened)

    const thread = this.thread ? chat.threadOf(this.thread) : null
    if (thread?.length === 0) {
      this.openThread(null)
      return
    }
    const info = chat.channelInfo().find((c) => c.name === this.channel)
    this.renderConversation(chat, info, thread)
    const note = this.noteId ? chat.notes().find((n) => n.id === this.noteId) : undefined
    if (this.noteId && !note) {
      toast('That note was deleted.', 'warn')
      this.closePage()
    }
    const board = this.boardId ? chat.whiteboards().find((b) => b.id === this.boardId) : undefined
    if (this.boardId && !board) {
      toast('That whiteboard was deleted.', 'warn')
      this.closePage()
    }
    this.shell.classList.toggle('note-open', !!note || !!board)
    this.shell.classList.toggle('whiteboard-open', !!board)
    if (note) {
      this.noteEditor.show(note)
      this.showNoteCursors()
      this.renderNoteHead(note.title, 'file')
    } else if (board) {
      this.boardView.show(board)
      this.renderNoteHead(board.title, 'whiteboard')
    } else {
      this.renderChannelHead(info)
      this.markRead(this.channel)
    }
    this.showTyping()
    this.renderSpaceName(chat)
    if (chat.isClosed && !this.closing) void this.acceptClose()

    const people = this.roster()
    this.renderChannels()
    this.renderThreads()
    this.renderVoice()
    this.renderNotes()
    this.renderWhiteboards()
    this.renderPeople(people)
    this.renderMe()
    this.renderShareButton()
    this.status()
  }

  private renderConversation(chat: RoomChat, info: ChannelInfo | undefined, thread: Message[] | null): void {
    // A thread is in its channel, so it blurs the same.
    this.chatPanel.setNsfw(!!info?.nsfw)
    this.chatPanel.setMediaOnly(!!info?.mediaOnly, chat.can('channels'))
    if (thread) {
      this.chatPanel.render(thread)
      this.chatPanel.setTitle(`Thread in #${this.channel}`)
      this.showPinsButton(0)
      return
    }
    const label = info?.label ?? this.channel
    const messages = chat.messages(this.channel)
    // Until the history says it is whole, what shows may be only the end of the channel, so its
    // start is not drawn: a spinner when nothing shows yet, and nothing above what does.
    const waiting = !this.space.historyIn
    this.chatPanel.setIntro(
      waiting && messages.length > 0
        ? null
        : {
            title: `Welcome to #${label}`,
            text: info?.topic || (info?.mediaOnly ? `#${label} is for pictures, videos and files.` : `This is the start of #${label}.`),
            loading: waiting,
          },
    )
    this.chatPanel.render(messages)
    this.chatPanel.setTitle('Chat')
    this.showPinsButton(messages.filter((m) => m.pinned).length)
  }

  private showPinsButton(pinned: number): void {
    this.pinsButton.classList.toggle('hidden', pinned === 0)
    if (pinned > 0) {
      this.pinsButton.title = pinned === 1 ? 'One pinned message' : `${pinned} pinned messages`
    }
  }

  private renderNoteHead(title: string, kind: IconName): void {
    const sig = `${kind}\n${title}`
    if (this.channelTitleSig === sig) return
    this.channelTitleSig = sig
    clear(this.channelTitle)
    this.channelTitle.append(
      h('span', { class: 'channel-name' }, [icon(kind, 18), h('span', { class: 'truncate', text: title })]),
    )
  }

  private renderNotes(): void {
    if (this.heldForPress()) return
    const notes = this.chat?.notes() ?? []
    // Drawn again only when the list changes, so focus and hover stay on a row.
    const sig = [this.noteId, ...notes.map((n) => `${n.id}\t${n.title}\t${n.levels.join()}\t${n.maker}`)].join('\n')
    if (this.noteListSig === sig) return
    this.noteListSig = sig
    this.fillPageList('note', this.noteList, notes, this.noteId)
  }

  private renderWhiteboards(): void {
    if (!WHITEBOARDS || this.heldForPress()) return
    const boards = this.chat?.whiteboards() ?? []
    const sig = [this.boardId, ...boards.map((b) => `${b.id}\t${b.title}\t${b.levels.join()}\t${b.maker}`)].join('\n')
    if (this.boardListSig === sig) return
    this.boardListSig = sig
    this.fillPageList('whiteboard', this.boardList, boards, this.boardId)
  }

  private fillPageList(kind: PageKind, list: HTMLElement, pages: WhiteboardInfo[], openId: string | null): void {
    const rows: KeyedRow[] = []
    for (const page of pages) {
      const open = h(
        'button',
        {
          class: `rail-item grow${page.id === openId ? ' on' : ''}`,
          title: `Open ${page.title}`,
          on: { click: () => this.openPage(kind, page.id) },
        },
        [
          icon(kind === 'note' ? 'file' : 'whiteboard', 16),
          h('span', { class: 'truncate grow', text: page.title }),
        ],
      )
      const row = h('div', { class: 'row rail-row' }, [open])
      // The newest copy of the page: the row stays while its contents change.
      onContextMenu(row, () => this.pageActions(kind, this.pagesOf(kind).find((p) => p.id === page.id) ?? page))
      rows.push({ key: page.id, el: row, also: JSON.stringify(page) })
    }
    keyed(list, rows)
  }

  private pagesOf(kind: PageKind): WhiteboardInfo[] {
    return (kind === 'note' ? this.chat?.notes() : this.chat?.whiteboards()) ?? []
  }

  /** The page's own buttons: rename, who can see it, and delete. */
  private pageTools(kind: PageKind, page: WhiteboardInfo): HTMLElement[] {
    const tool = (name: IconName, label: string, run: () => void, danger = false): HTMLElement =>
      h('button', { class: `ghost icon-only tool-${name}${danger ? ' danger' : ''}`, title: label, ariaLabel: label, on: { click: run } }, [
        icon(name, 20),
      ])
    const out = [tool('edit', 'Rename', () => void this.renamePage(kind, page))]
    if (this.mayKeepNote(page)) {
      out.push(tool(page.levels.length ? 'lock' : 'people', this.noteSeenBy(page), () => void this.pickPageLevels(kind, page)))
      out.push(tool('trash', `Delete the ${kind}`, () => void this.deletePage(kind, page), true))
    }
    return out
  }

  private async renamePage(kind: PageKind, page: WhiteboardInfo): Promise<void> {
    const raw = await ask(`What should this ${kind} be called?`, { value: page.title, ok: 'Rename' })
    if (raw === null || !raw.trim() || raw.trim() === page.title) return
    void this.publish((c) => (kind === 'note' ? c.saveNote(page.id, raw.trim()) : c.saveWhiteboard(page.id, raw.trim())))
  }

  private mayKeepNote(page: WhiteboardInfo): boolean {
    return !!this.chat && (page.maker === this.chat.me || this.chat.can('channels'))
  }

  private noteSeenBy(page: WhiteboardInfo): string {
    const levels = this.chat?.levels() ?? []
    const names = page.levels.map((id) => levels.find((l) => l.id === id)?.name).filter(Boolean)
    return names.length ? `Who can see it: only ${names.join(', ')}` : 'Who can see it: everybody'
  }

  private async pickPageLevels(kind: PageKind, page: WhiteboardInfo): Promise<void> {
    const levels = this.chat?.levels() ?? []
    const choices = levels.filter((l) => l.id !== OWNER).map((l) => ({ id: l.id, name: l.name, colour: l.colour }))
    const picked = await pickSome(
      `Who can see ${page.title}`,
      'Tick nobody for everybody. You, the owner, and whoever can change channels always see it.',
      choices,
      page.levels,
    )
    if (picked === null) return
    void this.publish((c) => (kind === 'note' ? c.setNoteLevels(page.id, picked) : c.setWhiteboardLevels(page.id, picked)))
  }

  private copyNote(note: NoteInfo): void {
    navigator.clipboard.writeText(note.text).catch(() => toast('Could not copy that.', 'warn'))
  }

  private async deletePage(kind: PageKind, page: WhiteboardInfo): Promise<void> {
    const sure = await confirmDanger(`Delete ${page.title}?`, 'It goes for everybody in this space, and it cannot be undone.', 'Delete')
    if (!sure) return
    if (this.noteId === page.id || this.boardId === page.id) this.openChannel(this.channel)
    void this.publish((c) => (kind === 'note' ? c.dropNote(page.id) : c.dropWhiteboard(page.id)))
  }

  /** The right click on a note or a whiteboard in the list. */
  private pageActions(kind: PageKind, page: WhiteboardInfo): MenuItem[] {
    const items: MenuItem[] = [
      { label: 'Open', run: () => this.openPage(kind, page.id) },
      { label: 'Rename', run: () => void this.renamePage(kind, page) },
    ]
    if (kind === 'note') items.push({ label: 'Copy the markdown', run: () => this.copyNote(page as NoteInfo) })
    if (this.mayKeepNote(page)) {
      items.push({ label: 'Who can see it', note: this.noteSeenBy(page).replace('Who can see it: ', ''), run: () => void this.pickPageLevels(kind, page) })
      items.push({ label: 'Delete', note: 'For everybody in this space', danger: true, run: () => void this.deletePage(kind, page) })
    }
    return items
  }

  private async newPage(kind: PageKind): Promise<void> {
    const raw = await ask(`What should the ${kind} be called?`, { placeholder: 'Untitled', ok: 'Make' })
    if (raw === null) return
    const bytes = crypto.getRandomValues(new Uint8Array(8))
    const id = [...bytes].map((b) => b.toString(16).padStart(2, '0')).join('')
    const title = raw.trim() || 'Untitled'
    await this.publish((c) => (kind === 'note' ? c.saveNote(id, title, '') : c.saveWhiteboard(id, title)))
    this.openPage(kind, id)
    if (kind === 'note') this.noteEditor.focus()
    else this.boardView.focus()
  }

  /** Puts a note or a whiteboard in place of the chat. */
  private openPage(kind: PageKind, id: string): void {
    this.showRail(null)
    if (this.thread) {
      this.chatPanel.keepDraft()
      this.thread = null
      this.chatPanel.setThread(null)
      this.chatPanel.useDraft(this.channel)
    }
    this.closeSearch()
    if (kind === 'note' ? this.boardId : this.noteId) this.closePage()
    if (kind === 'note') this.noteId = id
    else this.boardId = id
    this.chatPanel.root.classList.add('hidden')
    this.drawNow()
  }

  /** Returns true when a note or a whiteboard was open. */
  private closePage(): boolean {
    if (!this.noteId && !this.boardId) return false
    if (this.noteId) this.noteEditor.hide()
    if (this.boardId) this.boardView.hide()
    this.noteId = null
    this.boardId = null
    this.chatPanel.root.classList.remove('hidden')
    this.channelTitleSig = ''
    return true
  }

  private renderChannelHead(info: ChannelInfo | undefined): void {
    const label = info?.label ?? this.channel
    const topic = info?.topic ?? ''
    const nsfw = !!info?.nsfw
    const media = !!info?.mediaOnly
    const kept = !!info?.levels.length
    const emoji = info?.emoji ?? ''
    const sig = `${label}\n${topic}\n${nsfw}\n${media}\n${kept}\n${emoji}`
    if (this.channelTitleSig === sig) return
    this.channelTitleSig = sig
    clear(this.channelTitle)
    this.channelTitle.append(
      h('span', { class: 'channel-name' }, [
        channelIcon(media ? 'image' : 'hash', 18, kept, emoji),
        h('span', { class: 'truncate', text: label }),
        nsfw ? h('span', { class: 'nsfw-mark', text: 'NSFW', title: 'Pictures are blurred until clicked' }) : null,
      ]),
    )
    if (topic) this.channelTitle.append(h('span', { class: 'channel-topic truncate', title: topic }, formatInline(topic)))
  }

  private renderSpaceName(chat: RoomChat): void {
    const named = chat.spaceName()
    const label = named || 'Unnamed space'
    if (this.spaceTitle.textContent !== label) {
      this.spaceTitle.textContent = label
      if (named) void this.remember({ name: named })
    }
    const picture = chat.spacePicture()
    const faceKey = `${this.room?.id ?? ''}|${named}|${picture.length}|${picture.slice(-24)}`
    if (this.room && this.spaceFace.dataset.key !== faceKey) {
      this.spaceFace.dataset.key = faceKey
      this.spaceFace.replaceChildren(spaceFace(this.room.id, named, 24, picture))
      void this.remember({})
    }
  }

  private renderMe(): void {
    const chat = this.chat
    if (!chat) return
    const name = chat.displayName
    const picture = chat.avatarOf(chat.me) || loadAvatar()
    const status = loadStatus()
    const sig = `${name}|${picture.length}|${picture.slice(-24)}|${status.mode}|${status.text}`
    if (this.meFace.dataset.sig === sig) return
    this.meFace.dataset.sig = sig
    this.meFace.replaceChildren(avatarOf(chat.me, name, picture, 32), myStatusDot())
    this.meName.textContent = name
    this.meName.title = status.text ? `${name}: ${status.text}` : name
  }

  private everybody(): Map<string, string> {
    const names = new Map(this.chat?.log.names() ?? [])
    for (const peer of this.mesh?.peers() ?? []) {
      if (!peer.key || !peer.name) continue
      if (!names.has(peer.key)) names.set(peer.key, peer.name)
    }
    return names
  }

  private remember(patch: Parameters<SpaceRuntime['remember']>[0]): Promise<void> {
    if (this.forgotten) return Promise.resolve()
    return this.space.remember(patch)
  }

  private serverUp(): boolean {
    return this.bus?.healthList.some((r) => r.status === 'open') ?? false
  }

  private status(): void {
    if (!this.chrome) return
    if (!this.loaded) {
      this.chrome.setStatus(['Opening...'])
      return
    }
    const up = this.serverUp()
    // Nobody reads the count, so it is kept out of sight for the tests.
    this.chrome.status.dataset.here = String(this.roster().filter((r) => r.here).length)
    const what = this.capture
      ? 'Sharing your screen'
      : this.watchingAnyone()
        ? 'Watching a shared screen'
        : `#${this.channel}`
    const name = this.capture ? 'Sharing your screen' : `#${this.channel}`
    const named = this.chat?.spaceName() ?? ''
    const picture = this.chat?.spacePicture() ?? ''
    const room = this.space.room.id
    this.chrome.setTitle(`Nook | ${this.mentions ? `(${this.mentions}) ` : ''}${name}`, {
      key: `space|${room}|${named}|${picture.length}|${picture.slice(-24)}`,
      make: () => spaceFace(room, named, 18, picture),
    })
    const serving = serverTag(this.space.channel?.serving ?? this.server)
    this.chrome.setStatus([what, ...(up ? [] : [`cannot reach ${serving}`])])
    this.chrome.status.title = up ? `Connected to ${serving}` : `Cannot reach ${serving}`
  }

  private watchServer(): void {
    if (this.serverUp()) {
      this.serverWarned = false
      this.offline?.classList.add('hidden')
      if (this.serverTimer !== null) {
        window.clearTimeout(this.serverTimer)
        this.serverTimer = null
      }
      return
    }
    if (this.serverWarned || this.serverTimer !== null) return
    this.serverTimer = window.setTimeout(() => {
      this.serverTimer = null
      if (this.stopped || this.serverWarned || this.serverUp()) return
      this.serverWarned = true
      this.showOffline()
    }, SERVER_SILENCE_MS)
  }

  private showRemoved(chat: RoomChat): void {
    if (!this.removed) return
    const auth = chat.authority()
    const out = auth.isKicked(chat.me)
    if (out) {
      this.removed.lastElementChild!.textContent = auth.isBanned(chat.me)
        ? 'You were banned from this space. Nobody else sees what you write here now.'
        : 'You were removed from this space. Nobody else sees what you write here now.'
    }
    this.removed.classList.toggle('hidden', !out)
  }

  /** The address bar holds a link that still lets people in: after a ban, with this person's pass. */
  private showOwnLink(): void {
    const chat = this.chat
    const pass = chat?.log.invitesClosed() ? chat.log.passOf(chat.me) : ''
    setLinkSecret(this.secret, this.locked, this.server, pass)
  }

  private showOffline(): void {
    if (!this.offline) return
    const words = this.offline.lastElementChild
    if (words) {
      words.textContent = `Cannot reach ${serverTag(this.server)} or any server in its cluster. Nothing syncs until one answers. They may be down, or this network may block them.`
    }
    this.offline.classList.toggle('hidden', !this.serverWarned)
  }

  private renderShell(): void {
    clear(this.root)
    this.dock.stop()
    this.dock = voiceDock(this.space)

    this.channelList = h('div', { class: 'rail-list' })
    this.voiceList = h('div', { class: 'rail-list' })
    this.threadList = h('div', { class: 'rail-list rail-threads' })
    this.threadListSig = null
    this.noteList = h('div', { class: 'rail-list' })
    this.noteListSig = null
    this.noteEditor = new NoteEditor({
      save: async (id, base, was, text) => {
        const chat = this.chat
        if (!chat) return undefined
        await chat.editNote(id, base, was, text)
        return chat.notes().find((n) => n.id === id)
      },
      nameOf: (key) => this.chat?.nameOf(key) || shortKey(key),
      tools: (note) => this.pageTools('note', note),
      cursor: (note, start, end) => this.sayNoteCursor(note, start, end),
      face: (key, name) => avatarOf(key, name, this.chat?.avatarOf(key) ?? '', 22),
    })
    this.noteCursorsSig = ''
    this.boardList = h('div', { class: 'rail-list' })
    this.boardListSig = null
    this.boardView = new WhiteboardView({
      draw: async (id, records) => (this.chat ? this.chat.drawOnWhiteboard(id, records) : 0),
      records: (id) => this.chat?.whiteboardRecords(id) ?? [],
      nameOf: (key) => this.chat?.nameOf(key) || shortKey(key),
      tools: (board) => this.pageTools('whiteboard', board),
    })
    this.peopleList = h('div', { class: 'rail-list' })
    this.voiceBar = h('div', { class: 'voice-bar voice-panel hidden' })
    this.stage = h('div', { class: 'stage hidden' })
    this.cameras = h('div', { class: 'camera-strip hidden', role: 'region', ariaLabel: 'Cameras' })
    for (const t of this.cameraTiles.values()) t.video.srcObject = null
    this.cameraTiles.clear()
    this.cameraButton = h('button', { class: 'voice-tool camera-button', on: { click: () => void this.toggleCamera() } })
    this.streamBar = h('div', { class: 'stream-bar hidden' })
    // No server answers: the ghost sleeps until one does.
    const offline = h('div', { class: 'offline-bar hidden', role: 'status' }, [
      ghost({ mood: 'sleeping', size: 24 }),
      h('span', { class: 'grow' }),
    ])
    offline.setAttribute('aria-live', 'polite')
    this.offline = offline
    this.showOffline()
    // Removed or banned: what they write now goes nowhere, so they are told, not left to wonder.
    this.removed = h('div', { class: 'offline-bar hidden', role: 'status' }, [
      ghost({ mood: 'idle', size: 24 }),
      h('span', { class: 'grow' }),
    ])
    this.channelTitle = h('div', { class: 'row channel-head' }, [
      h('span', { class: 'channel-name' }, [icon('hash', 18), h('span', { class: 'truncate', text: this.channel })]),
    ])
    this.channelTitleSig = ''

    this.shareList = h('div', { class: 'rail-list share-list' })
    this.railShareButton = h('button', { class: 'rail-item share-start', on: { click: () => void this.toggleShare() } })
    this.shareStart = h('div', { class: 'rail-list' })
    this.shareButton = h('button', { class: 'voice-tool share-button' }, [icon('monitor', 19)])
    this.shareButton.addEventListener('click', () => void this.toggleShare())
    this.shareButtonSharing = null

    this.chatPanel = this.makeChatPanel()
    const left = this.leftRail()
    const right = h('div', { class: 'rail rail-right', role: 'complementary', ariaLabel: 'Who is here' }, [
      h('div', { class: 'rail-scroll' }, [this.peopleList]),
    ])

    this.pinsButton = h('button', {
      class: 'ghost icon-only pins-button hidden',
      ariaLabel: 'Pinned messages',
      title: 'Pinned in this channel',
      on: { click: () => this.openPins() },
    })
    this.pinsButton.append(icon('pin', 20))

    this.searchWrap = this.searchBar()

    const scrim = h('div', {
      class: 'rail-scrim',
      on: { click: () => this.showRail(null) },
    })
    this.channelsButton = h('button', {
      class: 'ghost icon-only rail-button',
      ariaLabel: 'Channels and settings',
      title: 'Channels, voice, and settings',
      on: { click: () => this.showRail(this.railOpen === 'left' ? null : 'left') },
    })
    this.channelsButton.append(icon('menu', 20))
    this.peopleButton = h('button', {
      class: 'ghost icon-only people-button',
      ariaLabel: 'Who is here',
      title: 'Who is here, and the invite',
      on: { click: () => this.togglePeople() },
    })
    this.peopleButton.append(icon('people', 21))
    this.paintPeopleButton()
    const narrow = window.matchMedia(PHONE)
    const repaint = (): void => this.paintPeopleButton()
    const middle = window.matchMedia(MIDDLE)
    narrow.addEventListener('change', repaint)
    middle.addEventListener('change', repaint)
    this.unlisten.push(() => {
      narrow.removeEventListener('change', repaint)
      middle.removeEventListener('change', repaint)
    })

    this.shell = h('div', { class: 'space-grid loading' }, [
      h('div', { class: 'space-opening' }, [spinner('Opening the space', 'big')]),
      scrim,
      left,
      h('div', { class: 'space-main' }, [
        h('div', { class: 'space-head row' }, [
          this.channelsButton,
          this.channelTitle,
          // Search first, then the actions. A note or a whiteboard has its own in their place.
          this.searchWrap,
          this.pinsButton,
          this.noteEditor.tools,
          this.boardView.tools,
          this.peopleButton,
        ]),
        offline,
        this.removed,
        this.streamBar,
        this.cameras,
        this.stage,
        this.chatPanel.root,
        this.noteEditor.root,
        this.boardView.root,
      ]),
      right,
    ])

    this.root.append(this.spaceMain())
    this.holdRailsWhilePressed()
    this.swipeRails()
  }

  /**
   * On a phone a finger pulls the channels out from the left and the people from the right, as
   * Discord does, and pushes either back the way it came. The bar follows the finger, and a flick
   * or more than half the way decides it.
   */
  private swipeRails(): void {
    const shell = this.shell
    const scrim = shell.querySelector<HTMLElement>(':scope > .rail-scrim')
    let side: 'left' | 'right' = 'left'
    let pane: HTMLElement | null = null
    let opening = false
    let width = 1
    /** How far out the bar is: 0 shut, 1 open. */
    const outBy = (dx: number): number => {
      const along = side === 'left' ? dx : -dx
      return Math.min(1, Math.max(0, opening ? along / width : 1 + along / width))
    }
    const letGo = (): void => {
      shell.classList.remove('rail-dragging')
      if (pane) pane.style.transform = ''
      if (scrim) scrim.style.opacity = ''
      pane = null
    }
    this.unlisten.push(
      onDrag(shell, {
        take: (dx, dy, target) => {
          if (!phone() || Math.abs(dx) < Math.abs(dy) * 1.5) return false
          // What a sideways finger already means: a slider, a video, a box of text, a sheet, a stroke on a whiteboard.
          if (target.closest('input, textarea, [contenteditable="true"], .stage, .camera-strip, .video-player, .menu, .sheet, .whiteboard-host')) return false
          if (scrollsThatWay(target, shell, dx, 0)) return false
          if (this.railOpen) {
            if ((this.railOpen === 'left') !== dx < 0) return false
            side = this.railOpen
            opening = false
          } else {
            side = dx > 0 ? 'left' : 'right'
            opening = true
          }
          pane = shell.querySelector<HTMLElement>(`:scope > .rail-${side}`)
          if (!pane) return false
          width = pane.offsetWidth || 1
          shell.classList.add('rail-dragging')
          return true
        },
        move: ({ dx }) => {
          if (!pane) return
          const out = outBy(dx)
          pane.style.transform = `translateX(${(1 - out) * width * (side === 'left' ? -1 : 1)}px)`
          if (scrim) scrim.style.opacity = String(out)
        },
        end: ({ dx, vx }, cancelled) => {
          if (!pane) return
          const speed = side === 'left' ? vx : -vx
          const open = cancelled ? !opening : speed > 0.3 ? true : speed < -0.3 ? false : outBy(dx) > 0.5
          // The class goes in the same frame as the finger's place, so the bar slides on from there.
          letGo()
          this.showRail(open ? side : null)
        },
      }),
    )
  }

  private holdRailsWhilePressed(): void {
    const release = (): void => {
      if (!this.pressing) return
      window.clearTimeout(this.pressTimer)
      // After the click, which comes just after the release.
      this.pressTimer = window.setTimeout(() => {
        this.pressing = false
        if (!this.missedDraw) return
        this.missedDraw = false
        this.draw()
      }, 0)
    }
    this.shell.addEventListener(
      'pointerdown',
      (ev) => {
        if (!(ev.target as Element).closest('.rail')) return
        this.pressing = true
        window.clearTimeout(this.pressTimer)
        // A release that never comes, as when the pointer leaves the window, lets go on its own.
        this.pressTimer = window.setTimeout(release, 2000)
      },
      true,
    )
    if (this.pressWired) return
    this.pressWired = true
    for (const name of ['pointerup', 'pointercancel', 'dragend'] as const) {
      window.addEventListener(name, release, true)
      this.unlisten.push(() => window.removeEventListener(name, release, true))
    }
  }

  /** True while a side bar is pressed: the list is drawn once the click is in. */
  private heldForPress(): boolean {
    if (!this.pressing) return false
    this.missedDraw = true
    return true
  }

  private makeChatPanel(): ChatPanel {
    const panel = new ChatPanel(loadIdentity().name, 'Chat')
    panel.showNameField(false)
    panel.onTyping = () => this.sayTyping()
    panel.onThread = (rootId) => this.openThread(rootId)
    panel.onDirect = (key) => {
      if (key) this.openDirect(key)
    }
    panel.onCommand = (line) => this.runCommand(line)
    panel.streamLive = (key) => this.sharerByKey(key) !== null
    panel.onWatch = (key) => this.joinStream(key)
    panel.onGif = () => void this.openGifPicker('')
    panel.commands = COMMANDS
    panel.actions = {
      say: (text, replyTo, inThread, files, channel) =>
        void this.publish((c) => c.say(text, channel ?? this.channel, replyTo, inThread, false, files)),
      where: () => this.channel,
      sayDirect: (to, text, files) => void this.publish((c) => c.sayDirect(to, text, files)),
      edit: (id, text) => void this.publish((c) => c.edit(id, text)),
      react: (id, emoji, on) => void this.publish((c) => c.react(id, emoji, on)),
      retract: (id) => void this.publish((c) => c.retract(id)),
      pin: (id, on) => void this.publish((c) => c.pin(id, on)),
      relocate: (id, channel) => {
        void this.publish((c) => c.relocate(id, channel))
      },
      vote: (id, choice) => void this.publish((c) => c.vote(id, choice)),
      rename: (name) => this.rename(name),
    }
    panel.previewFor = (url) => preview(this.server, url)
    panel.onProfile = (key, anchor) => this.openProfile(key, anchor, 'right')
    panel.presences = () =>
      new Map(this.roster().filter((r) => r.here).map((r) => [r.key, presenceLook(r.status, r.away)]))
    // Through the server, as a link card's pictures are, so the reader's address stays with it.
    panel.pictureFor = (url) =>
      this.server ? `${this.server.replace(/\/+$/, '')}/api/v1/preview/image?url=${encodeURIComponent(url)}` : ''
    panel.setEnabled(true)
    return panel
  }

  private leftRail(): HTMLElement {
    this.spaceTitle = h('span', { class: 'space-name truncate', text: '' })
    this.spaceFace = h('span', { class: 'space-face-slot' })
    const spaceMenu = switcherButton({
      active: this.secret,
      face: this.spaceFace,
      name: this.spaceTitle,
      nav: this.chrome?.nav ?? { home: () => this.goHome(), add: () => this.goHome(), open: () => undefined },
      more: () => [
        { label: 'Invite', lead: h('span', { class: 'menu-icon' }, [icon('user-plus', 16)]), run: () => void this.showInvite() },
        ...(this.spaceRights().any
          ? [{ label: 'Space settings', lead: h('span', { class: 'menu-icon' }, [icon('cog', 16)]), run: () => void this.openSpaceSettings() }]
          : []),
        spaceMuted(this.space.room.id)
          ? {
              label: 'Unmute this space',
              lead: h('span', { class: 'menu-icon' }, [icon('bell', 16)]),
              run: () => muteSpace(this.space.room.id, false),
            }
          : {
              label: 'Mute this space',
              lead: h('span', { class: 'menu-icon' }, [icon('bell-off', 16)]),
              run: () => muteSpace(this.space.room.id, true),
            },
        { label: 'Leave', danger: true, lead: h('span', { class: 'menu-icon' }, [icon('leave', 16)]), run: () => void this.leaveSpace() },
      ],
    })

    this.meFace = h('span', { class: 'me-face' })
    this.meName = h('span', { class: 'me-name truncate' })
    const who = h('div', { class: 'me-who', role: 'button', tabIndex: 0, ariaLabel: 'Your status', title: 'Set your status', data: { menu: 'status' } }, [
      this.meFace,
      h('div', { class: 'me-text' }, [this.meName, this.chrome?.status ?? null]),
    ])
    onPress(who, () => openStatusMenu(who))
    who.addEventListener('keydown', (ev) => {
      if (ev.key !== 'Enter' && ev.key !== ' ') return
      ev.preventDefault()
      openStatusMenu(who)
    })
    const me = h('div', { class: 'me-panel' }, [
      who,
      h(
        'button',
        {
          class: 'ghost icon-only',
          title: 'Your name, your ID, and this space',
          ariaLabel: 'Settings',
          on: { click: () => void this.openSettings() },
        },
        [icon('cog', 19)],
      ),
    ])

    this.newTextButton = h(
      'button',
      {
        class: 'ghost icon-only rail-add hidden',
        title: 'Make a text channel',
        ariaLabel: 'Make a text channel',
        on: { click: () => void this.newChannel(false) },
      },
      [icon('plus', 18)],
    )
    this.newVoiceButton = h(
      'button',
      {
        class: 'ghost icon-only rail-add hidden',
        title: 'Make a voice channel',
        ariaLabel: 'Make a voice channel',
        on: { click: () => void this.newChannel(true) },
      },
      [icon('plus', 18)],
    )

    return h('div', { class: 'rail rail-left', role: 'navigation', ariaLabel: 'Channels, threads and conversations' }, [
      h('div', { class: 'space-title' }, [spaceMenu]),
      h('div', { class: 'rail-scroll' }, [
        h('div', { class: 'rail-head' }, [h('span', { class: 'eyebrow', text: 'Text' }), this.newTextButton]),
        this.channelList,
        h('div', { class: 'rail-head' }, [
          h('span', {
            class: 'eyebrow',
            text: 'Voice',
            title: 'Everybody standing in one hears everybody else.',
          }),
          this.newVoiceButton,
        ]),
        this.voiceList,
        h('div', { class: 'rail-head' }, [
          h('span', { class: 'eyebrow', text: 'Screen', title: 'Anybody here can share, in voice or not.' }),
        ]),
        this.shareList,
        this.shareStart,
        h('div', { class: 'rail-head' }, [
          h('span', { class: 'eyebrow', text: 'Notes', title: 'Notes in markdown that everybody here can read and change.' }),
          h(
            'button',
            {
              class: 'ghost icon-only rail-add',
              title: 'Make a note',
              ariaLabel: 'Make a note',
              on: { click: () => void this.newPage('note') },
            },
            [icon('plus', 18)],
          ),
        ]),
        this.noteList,
        ...(WHITEBOARDS
          ? [
              h('div', { class: 'rail-head' }, [
                h('span', { class: 'eyebrow', text: 'Whiteboards', title: 'Whiteboards that everybody here can draw on at once.' }),
                h(
                  'button',
                  {
                    class: 'ghost icon-only rail-add',
                    title: 'Make a whiteboard',
                    ariaLabel: 'Make a whiteboard',
                    on: { click: () => void this.newPage('whiteboard') },
                  },
                  [icon('plus', 18)],
                ),
              ]),
              this.boardList,
            ]
          : []),
        this.threadList,
      ]),
      this.dock.root,
      this.voiceBar,
      me,
    ])
  }

  private searchBar(): HTMLDivElement {
    this.searchInput = h('input', {
      type: 'text',
      class: 'space-search',
      ariaLabel: 'Search this space',
      placeholder: 'Search',
      title: 'Words to look for, and from: in: has: to narrow it down',
      on: {
        input: () => {
          this.searchShown = true
          this.renderSearch()
          this.suggestSearchNames()
        },
        click: () => {
          if (this.searchShown) return
          this.searchShown = true
          this.renderSearch()
        },
        keydown: (ev) => {
          if (this.onSearchKey(ev as KeyboardEvent)) return
          if ((ev as KeyboardEvent).key === 'Escape') this.closeSearch()
        },
        focus: () => {
          // A search that opens starts at All, with the newest messages in it.
          if (!this.searchWrap.classList.contains('open')) this.searchKind = 'all'
          this.searchWrap.classList.add('open')
          this.searchShown = true
          this.renderSearch()
        },
        blur: () => {
          this.closeSearchNames()
          window.setTimeout(() => {
            // A press in the results is not leaving the search: a press outside closes it (searchAway).
            if (Date.now() - this.searchPressAt < 600 || this.searchWrap.contains(document.activeElement)) return
            if (!this.searchInput.value.trim()) this.closeSearch()
          }, 150)
        },
      },
    })
    this.searchResults = h('div', { class: 'search-results hidden' })
    // A from: that names somebody shows their name as a tag, as a mention does in a message.
    const marks = (text: string): FieldMark[] =>
      text.includes(':')
        ? readSearch(text, this.everybody())
            .filters.filter((f) => f.key === 'from' && f.who)
            .map((f) => ({ at: f.valueAt, length: f.value.length, colour: this.chat?.levelOf(f.who).colour ?? '' }))
        : []
    const searchBox = h('label', { class: 'search-box' }, [icon('search', 16), emojiField(this.searchInput, marks)])
    const searchToggle = h(
      'button',
      {
        class: 'ghost icon-only search-toggle',
        ariaLabel: 'Search',
        title: 'Search this space (Ctrl K)',
        on: { click: () => this.openSearchBox() },
      },
      [icon('search', 20)],
    )
    const wrap = h('div', { class: 'search-wrap' }, [searchToggle, searchBox, this.searchResults])
    wrap.addEventListener('pointerdown', () => (this.searchPressAt = Date.now()), true)
    return wrap
  }

  private togglePeople(): void {
    if (window.matchMedia(PHONE).matches) {
      this.showRail(this.railOpen === 'right' ? null : 'right')
      return
    }
    if (window.matchMedia(MIDDLE).matches) {
      this.slidePeople(this.shell.classList.contains('members-shown'))
      this.paintPeopleButton()
      return
    }
    this.membersHidden = !this.membersHidden
    this.slidePeople(this.membersHidden)
    this.paintPeopleButton()
  }

  /**
   * The people pane slides out to the right, and the chat grows into its room, or the other way.
   * The column closes to nothing with the grid's right padding, which is where the class leaves it.
   */
  private slidePeople(hide: boolean): void {
    const grid = this.shell
    const pane = grid.querySelector<HTMLElement>(':scope > .rail-right')
    const still = window.matchMedia('(prefers-reduced-motion: reduce)').matches
    // Between a phone and a wide screen the pane is shut unless asked for, so it has its own class.
    const middle = window.matchMedia(MIDDLE).matches
    const settle = (): void => {
      if (middle) grid.classList.toggle('members-shown', !hide)
      else grid.classList.toggle('members-hidden', hide)
    }
    this.peopleSlide?.cancel()
    if (!pane || still) {
      settle()
      return
    }
    if (middle) grid.classList.add('members-shown')
    else grid.classList.remove('members-hidden')
    // Too narrow for the pane at all: there is nothing to slide.
    if (getComputedStyle(pane).display === 'none') {
      settle()
      return
    }
    const style = getComputedStyle(grid)
    const left = style.gridTemplateColumns.split(' ')[0]
    const open = { gridTemplateColumns: `${left} minmax(0px, 1fr) 248px`, paddingRight: style.paddingLeft }
    const shut = { gridTemplateColumns: `${left} minmax(0px, 1fr) 0px`, paddingRight: '0px' }
    const timing = { duration: 220, easing: 'cubic-bezier(0.2, 0.8, 0.2, 1)' }
    grid.style.overflow = 'hidden'
    pane.style.minWidth = '248px'
    const slide = grid.animate(hide ? [open, shut] : [shut, open], timing)
    pane.animate(
      hide
        ? [{ transform: 'none', opacity: 1 }, { transform: 'translateX(24px)', opacity: 0 }]
        : [{ transform: 'translateX(24px)', opacity: 0 }, { transform: 'none', opacity: 1 }],
      timing,
    )
    this.peopleSlide = slide
    const done = (): void => {
      if (this.peopleSlide !== slide) return
      this.peopleSlide = null
      grid.style.overflow = ''
      pane.style.minWidth = ''
      settle()
    }
    slide.onfinish = done
    slide.oncancel = done
  }

  /** Whether the people are on screen, for a screen reader: the button itself looks the same. */
  private paintPeopleButton(): void {
    const narrow = window.matchMedia(PHONE).matches
    const middle = window.matchMedia(MIDDLE).matches
    const open = narrow
      ? this.railOpen === 'right'
      : middle
        ? Boolean(this.shell?.classList.contains('members-shown'))
        : !this.membersHidden
    this.peopleButton.setAttribute('aria-pressed', String(open))
  }

  /**
   * The space's main, which never scrolls sideways: its overflow is hidden, so nobody can scroll it
   * back. The browser still does when it shows an element that is off to the side, as tldraw's do
   * on a phone, and the side bars come into view.
   */
  private spaceMain(): HTMLElement {
    const main = h('main', {}, [this.shell])
    main.addEventListener('scroll', () => {
      if (main.scrollLeft !== 0) main.scrollLeft = 0
    })
    return main
  }

  private closeSettings(): void {
    this.settingsOpen = null
    clear(this.root)
    this.root.append(this.spaceMain())
    this.drawNow()
  }

  private async openSettings(start?: string): Promise<void> {
    const { settingsView } = await import('./settings-view')
    if (this.stopped) return
    clear(this.root)
    this.settingsOpen = 'user'
    this.root.append(
      settingsView({
        rename: (name, avatar, cover) => this.rename(name, avatar, cover),
        start,
        back: () => this.closeSettings(),
      }),
    )
  }

  /** What your level lets you change in this space's settings. */
  private spaceRights(): { space: boolean; channels: boolean; levels: boolean; remove: boolean; webhooks: boolean; soundboard: boolean; any: boolean } {
    const space = this.chat?.can('space') === true
    const channels = this.chat?.can('channels') === true
    const levels = this.chat?.can('levels') === true
    const remove = this.chat?.can('remove') === true
    const webhooks = this.chat?.can('webhooks') === true
    const soundboard = this.chat?.can('soundboard') === true
    return { space, channels, levels, remove, webhooks, soundboard, any: space || channels || levels || remove || webhooks || soundboard }
  }

  /** Said before somebody is removed, when that stops the space's webhooks. */
  private hooksStopNote(): string {
    const live = this.chat?.hooks().filter((hook) => hook.stoppedAt === null).length ?? 0
    if (live === 0) return ''
    return `This also stops the space's ${live === 1 ? 'webhook' : 'webhooks'}. Make new links in Space settings, under Webhooks.`
  }

  /** The webhooks, for the space settings. */
  private hookActions(): HookActions {
    const server = this.server
    const room = this.room
    const reopen = (): void => {
      if (this.settingsOpen === 'space') void this.openSpaceSettings('webhooks')
    }
    const find = (id: string): HookInfo | undefined => this.chat?.hooks().find((hook) => hook.id === id)
    const labelOf = (name: string): string => this.chat?.channelInfo().find((c) => c.name === name)?.label || name
    const linkOf = (hook: HookInfo): string => (room && server ? hookUrl(server, room.id, room.write, hook) : '')
    return {
      server: room ? server : '',
      channels: this.chat?.channelInfo().map((c) => ({ name: c.name, label: c.label })) ?? [],
      list: () =>
        (this.chat?.hooks() ?? []).map((hook) => ({
          id: hook.id,
          name: hook.name,
          channel: labelOf(hook.channel),
          stopped: hook.stoppedAt !== null,
          url: linkOf(hook),
        })),
      make: async (name, channel) => {
        const chat = this.chat
        if (!chat || !channel) return
        const id = await chat.addHook(name.trim() || 'Webhook', channel)
        const made = find(id)
        if (made) {
          await navigator.clipboard.writeText(linkOf(made)).catch(() => toast('Could not copy the link. Copy it from the list.', 'warn'))
        }
        reopen()
      },
      renew: async (id) => {
        const chat = this.chat
        const old = find(id)
        if (!chat || !old) return
        const fresh = await chat.addHook(old.name, old.channel)
        await chat.dropHook(old.id)
        const made = find(fresh)
        if (made) {
          await navigator.clipboard.writeText(linkOf(made)).catch(() =>
            toast('Could not copy the new link. Copy it from the list, and paste it into every app that used the old one.', 'warn'),
          )
        }
        reopen()
      },
      rename: async (id) => {
        const hook = find(id)
        if (!hook) return
        const name = (await ask('Name the webhook', { value: hook.name, ok: 'Rename' }))?.trim()
        if (!name) return
        await this.publish((c) => c.renameHook(id, name))
        reopen()
      },
      drop: async (id) => {
        const hook = find(id)
        if (!hook) return
        if (!(await confirmDanger(`Delete the webhook ${hook.name}?`, 'Its link stops working at once. What it posted stays.', 'Delete'))) return
        await this.publish((c) => c.dropHook(id))
        reopen()
      },
    }
  }

  private async openSpaceSettings(start?: string): Promise<void> {
    const rights = this.spaceRights()
    if (!rights.any) {
      toast('Your level cannot change this space.', 'warn')
      return
    }
    const { spaceSettingsView } = await import('./space-settings')
    if (this.stopped) return
    clear(this.root)
    this.settingsOpen = 'space'
    this.root.append(
      spaceSettingsView({
        id: this.room?.id ?? '',
        name: this.chat?.spaceName() || 'Unnamed space',
        picture: this.chat?.spacePicture() ?? '',
        can: rights,
        levels: () => this.levelsEditor(),
        hooks: this.hookActions(),
        board: this.boardActions(),
        channels: {
          list: (voice) =>
            (this.chat?.channelInfo(voice) ?? []).map((c) => ({
              name: c.name,
              label: c.label,
              emoji: c.emoji,
              topic: c.topic,
              kept: c.levels.length > 0,
              mediaOnly: c.mediaOnly,
            })),
          order: (names, voice) => this.publish((c) => c.orderChannels(names, voice)).then(() => undefined),
          edit: (name, voice) => void this.openChannelSettings(name, voice, undefined, true),
          create: async (voice) => {
            await this.newChannel(voice, false)
            if (this.settingsOpen === 'space') void this.openSpaceSettings('channels')
          },
        },
        members: () => this.memberRows(),
        setLevel: (key, level) => this.setRole(key, level),
        kick: async (key) => {
          if (!(await confirmDanger(`Remove ${this.chat?.nameOf(key) || shortKey(key)} from this space?`, this.hooksStopNote(), 'Remove'))) return
          await this.setRole(key, 'kicked')
        },
        ban: (key) => this.ban(key),
        invitesClosed: this.chat?.log.invitesClosed() ?? false,
        rename: () => this.renameSpace(),
        setPicture: (file) => this.setSpacePicture(file),
        reset: () => this.resetSpace(),
        remove: () => this.deleteSpace(),
        removed: [...(this.chat?.roles() ?? new Map<string, string>())]
          .filter(([key, role]) => role === 'kicked' && this.chat?.authority().mayRemove(this.chat.me, key))
          .map(([key]) => ({
            key,
            name: this.chat?.nameOf(key) || shortKey(key),
            banned: this.chat?.authority().isBanned(key) ?? false,
            restore: () => void this.setRole(key, 'member'),
          })),
        start,
        back: () => this.closeSettings(),
      }),
    )
  }

  /** Everybody in the space who is not removed, the highest level first, for the Members tab. */
  private memberRows(): MemberRow[] {
    const chat = this.chat
    if (!chat) return []
    const auth = chat.authority()
    const me = chat.me
    const avatars = chat.log.avatars()
    return chat.log
      .keyMembers()
      .map((key) => {
        const level = auth.levelOf(key)
        const choices = auth.mayPlace(me, key) ? auth.list().filter((l) => l.id !== OWNER && auth.mayGive(me, l)) : []
        return {
          key,
          name: key === me ? chat.displayName : chat.nameOf(key) || shortKey(key),
          picture: avatars.get(key) ?? '',
          you: key === me,
          level: { id: level.id, name: level.name, colour: level.colour ? roleInk(level.colour) : '' },
          choices: choices.map((l) => ({ id: l.id, name: l.name })),
          mayRemove: auth.mayRemove(me, key),
          rank: level.rank,
        }
      })
      .sort((a, b) => b.rank - a.rank || a.name.localeCompare(b.name))
      .map(({ rank: _rank, ...row }) => row)
  }

  /** A picture for the space, or null to take it away. */
  private async setSpacePicture(file: File | null): Promise<void> {
    if (!this.chat?.can('space')) {
      toast('Your level cannot change this space.', 'warn')
      return
    }
    let picture = ''
    if (file) {
      try {
        picture = await squareThumb(file, 96, MAX_SPACE_PICTURE)
      } catch (err) {
        toast(err instanceof Error ? err.message : 'That picture would not do.', 'warn')
        return
      }
    }
    await this.publish((c) => c.setSpacePicture(picture))
    await this.remember({})
    if (this.settingsOpen === 'space') void this.openSpaceSettings('overview')
  }

  private async renameSpace(): Promise<void> {
    if (!this.chat?.can('space')) {
      toast('Your level cannot rename this space.', 'warn')
      return
    }
    const raw = (await ask('Name this space', { value: this.chat.spaceName(), ok: 'Rename' })) ?? ''
    const name = raw.trim().slice(0, 32)
    if (!name) return
    await this.publish((c) => c.setSpaceName(name))
    await this.remember({ name })
    if (this.settingsOpen === 'space') void this.openSpaceSettings('overview')
  }

  /** Puts the channels out, on a phone where they are a drawer. */
  showChannels(): void {
    if (window.matchMedia(PHONE).matches) this.showRail('left')
  }

  private showRail(which: 'left' | 'right' | null): void {
    if (which && !this.railBack) this.railBack = closeOnBack(() => {
      this.railBack = null
      this.showRail(null)
    })
    if (!which && this.railBack) {
      this.railBack()
      this.railBack = null
    }
    this.railOpen = which
    this.shell.classList.toggle('rail-left-open', which === 'left')
    this.shell.classList.toggle('rail-right-open', which === 'right')
    this.channelsButton.setAttribute('aria-expanded', String(which === 'left'))
    this.peopleButton.setAttribute('aria-expanded', String(which === 'right'))
    this.paintPeopleButton()
  }

  private openSearchBox(): void {
    if (!this.searchWrap.classList.contains('open')) this.searchKind = 'all'
    this.searchWrap.classList.add('open')
    this.searchInput.focus()
    this.searchInput.select()
  }

  private goHome(): void {
    this.destroy()
    this.onLeave()
  }

  private async leaveSpace(): Promise<void> {
    const name = this.chat?.spaceName() || 'this space'
    const ok = await confirmDanger(
      `Leave ${name}?`,
      this.server
        ? `It comes off your list on every device. Its history stays on ${serverTag(this.server)}, and the link still works if you want back in.`
        : 'Its history goes from this device. Everybody else keeps theirs, and the link still works if you want back in.',
      'Leave',
    )
    if (!ok) return
    await this.forget(false)
  }

  private async deleteSpace(): Promise<void> {
    if (!this.chat?.can('space')) {
      toast('Your level cannot delete this space.', 'warn')
      return
    }
    const name = this.chat.spaceName() || 'this space'
    const ok = await confirmDanger(
      `Delete ${name} for everybody?`,
      'Every device in it now, and every device that syncs later, forgets the space and its history. It cannot be undone, and anybody who exported a copy first still has that copy.',
      'Delete',
    )
    if (!ok) return
    this.closing = true
    await this.publish((c) => c.closeSpace())
    // A moment for the close to reach connected peers before the connections go.
    await new Promise((done) => window.setTimeout(done, 400))
    await this.forget(true)
  }

  private async acceptClose(): Promise<void> {
    if (this.forgotten) return
    await this.forget(true)
    toast('An admin deleted this space.', 'warn', 7000)
  }

  private async forget(closed: boolean): Promise<void> {
    if (this.forgotten) return
    const room = this.room
    if (closed) await this.space.remember({ closed: true })
    this.forgotten = true
    this.destroy()
    if (room) {
      spaces.drop(room.id)
      const book = bookFor(this.server)
      if (!closed) await book.forget(room.id)
      await book.flush()
    }
    this.onLeave()
  }

  /** A removal that also closes the old invites: after it, only a link made since lets a new person in. */
  private async ban(key: string): Promise<void> {
    const name = this.chat?.nameOf(key) || shortKey(key)
    const sure = await confirmDanger(
      `Ban ${name} from this space?`,
      `They are removed, and the old invite links stop letting anybody new in. Send new people a new link from Invite people. Somebody who already has an old link can still read what was written before the ban. ${this.hooksStopNote()}`.trim(),
      'Ban',
    )
    if (!sure) return
    await this.setRole(key, 'kicked', true)
    // The old link in the address bar lets nobody in once the ban's new key is made: put a new one there.
    const until = Date.now() + BAN_LINK_WAIT_MS
    while (!this.stopped && !this.chat?.log.invitesClosed() && Date.now() < until) {
      await new Promise((done) => window.setTimeout(done, 250))
    }
    if (this.stopped || !this.chat?.log.invitesClosed()) return
    await this.inviteLink()
    this.showOwnLink()
  }

  private async setRole(subject: string, role: string, ban = false): Promise<void> {
    const auth = this.chat?.authority()
    const me = this.chat?.me ?? ''
    const allowed =
      auth && (role === 'kicked' || auth.isKicked(subject) ? auth.mayRemove(me, subject) : auth.mayPlace(me, subject))
    if (!allowed) {
      toast('Your level cannot do that.', 'warn')
      return
    }
    await this.publish((c) => c.setRole(subject, role, ban))
  }

  private levelsEditor(): HTMLElement {
    const holder = h('div', { class: 'stack tight' })
    void import('./levels').then(({ levelsEditor }) => {
      const chat = this.chat
      if (!chat) return
      holder.append(
        levelsEditor({
          chat,
          publish: (write) => this.publish(write),
          people: () => this.roster().map((r) => ({ key: r.key, name: r.name || shortKey(r.key) })),
        }),
      )
    })
    return holder
  }

  private rename(name: string, avatar?: string, cover?: string): void {
    this.mesh?.setName(name)
    this.chatPanel.setName(name)
    void this.publish((c) => c.announceName(name, avatar, cover))
  }

  /**
   * The link to send somebody. After a ban the code alone lets nobody new in, so the link
   * carries a pass too: this person's own, made once and kept in the log for the others.
   */
  private async inviteLink(): Promise<string> {
    const chat = this.chat
    let pass = ''
    if (chat?.log.invitesClosed()) {
      pass = chat.log.passOf(chat.me)
      if (!pass) {
        pass = newPass()
        await this.publish((c) => c.addPass(pass))
      }
    }
    return roomLink(this.secret, this.locked, this.server, pass)
  }

  private async showInvite(): Promise<void> {
    const { qrSvg } = await import('./qr')
    const link = await this.inviteLink()
    const close = (): void => {
      scrim.remove()
      window.removeEventListener('keydown', onKey)
    }
    const onKey = (ev: KeyboardEvent): void => {
      if (ev.key === 'Escape') close()
    }
    window.addEventListener('keydown', onKey)
    const frame = h('div', { class: 'qr-frame' })
    try {
      frame.append(qrSvg(link, { pixels: 200 }))
    } catch {
      frame.append(h('div', { class: 'small', text: 'This link is too long for a QR code.' }))
    }
    const copy = h('button', { class: 'primary grow' }, [icon('link', 15), 'Copy link'])
    copy.addEventListener('click', async () => {
      const ok = await copyText(link)
      toast(ok ? 'Invite link copied.' : 'Could not copy it.', ok ? 'info' : 'warn')
    })
    const scrim = h('div', { class: 'scrim', on: { click: (ev) => ev.target === scrim && close() } })
    scrim.append(
      h('div', { class: 'modal invite-modal' }, [
        h('div', { class: 'invite-head' }, [
          h('div', { class: 'invite-words' }, [
            h('div', { class: 'invite-title', text: `Invite people to ${this.chat?.spaceName() || 'this space'}` }),
            h('div', {
              class: 'tiny faint',
              text: this.locked
                ? 'They need the password too. Send it separately.'
                : 'Anyone with the link can join. It holds the key, so send it privately.',
            }),
          ]),
          h('button', { class: 'ghost icon-only', ariaLabel: 'Close', on: { click: close } }, [icon('close', 18)]),
        ]),
        h('div', { class: 'invite-body' }, [
          h('div', {
            class: 'share-code',
            // After a ban the code needs its pass: the two are typed together.
            text: link.includes('~') ? `${formatSecret(this.secret)}~${link.split('~')[1].split('@')[0]}` : formatSecret(this.secret),
            title: 'The code for this space',
            data: { link },
          }),
          copy,
          frame,
          h('div', { class: 'tiny faint invite-scan', text: 'Or scan it with a phone.' }),
        ]),
      ]),
    )
    document.body.append(scrim)
  }

  private renderChannels(): void {
    if (this.channelDrag && !this.channelDrag.voice) return
    if (this.heldForPress()) return
    const chat = this.chat
    const rows: KeyedRow[] = []
    const canEdit = chat?.can('channels') === true
    this.newTextButton.classList.toggle('hidden', !canEdit)
    // Read on another device: read here too.
    for (const [channel, at] of Object.entries(this.space.note?.read ?? {})) {
      if (at > (this.read[channel] ?? 0)) this.read[channel] = at
    }
    const waiting = chat?.unread(this.read) ?? new Map()
    let mentions = 0
    for (const [, count] of waiting) mentions += count.mentions
    const liveChannels = new Set(this.sharers.values())

    // Kept from you now, by a change to the channel or to your level.
    if (chat && !chat.mayEnter(chat.me, this.channel)) queueMicrotask(() => this.openChannel(DEFAULT_CHANNEL))
    const wanted = this.wantChannel
    if (chat && wanted && chat.channels().includes(wanted)) {
      this.wantChannel = null
      queueMicrotask(() => this.openChannel(wanted))
    }

    for (const channel of chat?.channelInfo() ?? [{ name: DEFAULT_CHANNEL, label: DEFAULT_CHANNEL, topic: '', emoji: '', levels: [], nsfw: false, mediaOnly: false, noTalking: false }]) {
      const name = channel.name
      const muted = channelMuted(this.space.room.id, name)
      const news = muted ? undefined : waiting.get(name)
      const open = h(
        'button',
        {
          class: `rail-item grow${name === this.channel && !this.noteId && !this.boardId ? ' on' : ''}${news ? ' unread' : ''}${muted ? ' muted' : ''}`,
          title: channel.topic || `Open ${channel.label}`,
          on: { click: () => this.openChannel(name) },
        },
        [
          channelIcon(channel.mediaOnly ? 'image' : 'hash', 16, channel.levels.length > 0, channel.emoji),
          h('span', { class: 'truncate grow', text: channel.label }),
          channel.nsfw ? h('span', { class: 'nsfw-mark', text: 'NSFW', title: 'Pictures are blurred until clicked' }) : null,
          muted ? h('span', { class: 'kept-mark', title: 'Muted' }, [icon('bell-off', 13)]) : null,
          liveChannels.has(name) ? h('span', { class: 'pill live', text: 'live' }) : null,
          news?.mentions
            ? h('span', { class: 'pill bad', text: `${news.mentions}`, title: 'You were mentioned' })
            : null,
        ],
      )
      const railRow = h('div', { class: 'row rail-row' }, [open])
      onContextMenu(railRow, () => this.channelActions(channel))
      if (canEdit) this.orderByHand(railRow, name, false)
      rows.push({ key: name, el: railRow, also: JSON.stringify(channel) })
    }
    keyed(this.channelList, rows)
    // Share your screen comes with the channels, never before them.
    if (chat && SHARES_SCREEN && !this.railShareButton.isConnected) this.shareStart.append(this.railShareButton)
    this.mentions = mentions
  }

  /** Somebody who may move people drags a person, from voice or from the list of people. */
  private dragPerson(el: HTMLElement, key: string): void {
    el.draggable = true
    el.addEventListener('dragstart', (ev) => {
      ev.stopPropagation()
      this.personDrag = key
      if (ev.dataTransfer) {
        ev.dataTransfer.effectAllowed = 'move'
        ev.dataTransfer.setData('text/plain', key)
      }
      el.classList.add('dragging')
    })
    el.addEventListener('dragend', () => {
      el.classList.remove('dragging')
      this.personDrag = null
      for (const row of this.voiceList.querySelectorAll('.drop-into')) row.classList.remove('drop-into')
      this.draw()
    })
  }

  /** A voice channel that takes a dragged person: their device is asked to join it. You go there yourself. */
  private takePeople(row: HTMLElement, channel: ChannelInfo): void {
    row.addEventListener('dragover', (ev) => {
      if (!this.personDrag) return
      ev.preventDefault()
      if (ev.dataTransfer) ev.dataTransfer.dropEffect = 'move'
      row.classList.add('drop-into')
    })
    row.addEventListener('dragleave', (ev) => {
      if (!(ev.relatedTarget instanceof Node && row.contains(ev.relatedTarget))) row.classList.remove('drop-into')
    })
    row.addEventListener('drop', (ev) => {
      row.classList.remove('drop-into')
      const key = this.personDrag
      if (!key) return
      ev.preventDefault()
      ev.stopPropagation()
      this.personDrag = null
      if (key === this.chat?.me) void this.joinVoice(channel.name)
      else void this.moveTo(key, channel.name)
      this.draw()
    })
  }

  /** Somebody who keeps the channels drags one to a new place in its list, for everybody. */
  private orderByHand(row: HTMLElement, name: string, voice: boolean): void {
    row.draggable = true
    row.dataset.channel = name
    const unmark = (): void => row.classList.remove('drop-before', 'drop-after')
    const after = (ev: DragEvent): boolean => {
      const box = row.getBoundingClientRect()
      return ev.clientY > box.top + box.height / 2
    }
    const mine = (): boolean => !!this.channelDrag && this.channelDrag.voice === voice && this.channelDrag.name !== name
    row.addEventListener('dragstart', (ev) => {
      this.channelDrag = { name, voice }
      if (ev.dataTransfer) {
        ev.dataTransfer.effectAllowed = 'move'
        ev.dataTransfer.setData('text/plain', name)
      }
      row.classList.add('dragging')
    })
    row.addEventListener('dragend', () => {
      row.classList.remove('dragging')
      this.channelDrag = null
      this.draw()
    })
    row.addEventListener('dragover', (ev) => {
      if (!mine()) return
      ev.preventDefault()
      if (ev.dataTransfer) ev.dataTransfer.dropEffect = 'move'
      const below = after(ev)
      row.classList.toggle('drop-after', below)
      row.classList.toggle('drop-before', !below)
    })
    row.addEventListener('dragleave', (ev) => {
      if (!(ev.relatedTarget instanceof Node && row.contains(ev.relatedTarget))) unmark()
    })
    row.addEventListener('drop', (ev) => {
      unmark()
      const dragged = this.channelDrag
      if (!dragged || !mine()) return
      ev.preventDefault()
      this.channelDrag = null
      void this.moveChannel(dragged.name, voice, name, after(ev))
    })
  }

  /** Puts a channel just before or after another one, or up and down one place with no target. */
  private async moveChannel(name: string, voice: boolean, target: string | number, below = false): Promise<void> {
    const chat = this.chat
    if (!chat?.can('channels')) return
    const names = chat.channelInfo(voice).map((c) => c.name)
    const from = names.indexOf(name)
    if (from < 0) return
    names.splice(from, 1)
    let to: number
    if (typeof target === 'number') to = Math.max(0, Math.min(names.length, from + target))
    else {
      const at = names.indexOf(target)
      if (at < 0) return
      to = below ? at + 1 : at
    }
    names.splice(to, 0, name)
    if (to === from) {
      this.draw()
      return
    }
    await this.publish((c) => c.orderChannels(names, voice))
  }

  private renderThreads(): void {
    const threads = (this.chat?.threads() ?? []).slice(0, 6)
    const fresh = (thread: ThreadInfo): boolean =>
      thread.newest > (this.read[thread.root.channel] ?? 0) && thread.root.author !== this.chat?.me
    const sig = [
      this.thread ?? '',
      ...threads.map((t) => `${t.root.id}\t${t.root.name}\t${t.root.text}\t${t.replies}\t${fresh(t)}`),
    ].join('\n')
    if (this.threadListSig === sig) return
    this.threadListSig = sig
    const rows: KeyedRow[] = []
    if (threads.length) rows.push({ key: ':head', el: h('div', { class: 'rail-head' }, [h('span', { class: 'eyebrow', text: 'Threads' })]) })
    for (const thread of threads) {
      rows.push({
        key: thread.root.id,
        el: h(
          'button',
          {
            class: `rail-item${this.thread === thread.root.id ? ' on' : ''}${fresh(thread) ? ' unread' : ''}`,
            title: `${thread.root.name || shortKey(thread.root.author)}: ${thread.root.text}`,
            on: { click: () => this.openThread(thread.root.id) },
          },
          [
            h('span', { class: 'truncate grow', text: thread.root.text || 'a message' }),
            h('span', { class: 'pill', text: `${thread.replies}` }),
          ],
        ),
      })
    }
    keyed(this.threadList, rows)
  }

  private renderVoice(): void {
    if (this.channelDrag?.voice || this.personDrag || this.heldForPress()) {
      this.renderVoiceBar()
      return
    }
    const chat = this.chat
    const rows: KeyedRow[] = []
    const members: KeyedRow[][] = []
    this.newVoiceButton.classList.toggle('hidden', !chat?.can('channels'))
    const here = this.voice?.state.channel ?? null
    const peers = this.peersById()
    const names = chat?.log.names() ?? new Map<string, string>()
    const avatars = chat?.log.avatars() ?? new Map<string, string>()
    // Kept from you now, or deleted, while you were in it.
    if (chat && here && (!chat.mayEnter(chat.me, here, true) || chat.log.wasDropped(here, true))) queueMicrotask(() => this.leaveVoice())
    const canEdit = chat?.can('channels') === true
    for (const channel of chat?.channelInfo(true) ?? [{ name: DEFAULT_VOICE, label: DEFAULT_VOICE, topic: '', emoji: '', levels: [], nsfw: false, mediaOnly: false, noTalking: false }]) {
      const name = channel.name
      const people = this.sessionsByPerson(this.voice?.membersOf(name) ?? [], peers)
      const join = h(
        'button',
        {
          class: 'voice-join',
          // In it, no tip: it covered the head above, and the red button in the panel leaves.
          title: here === name ? '' : 'Join this voice channel. Everybody in it hears everybody else.',
          on: { click: () => this.clickVoice(name) },
        },
        [
          channelIcon('volume', 16, channel.levels.length > 0, channel.emoji),
          h('span', { class: 'truncate grow', text: channel.label }),
          channel.noTalking ? h('span', { class: 'kept-mark', title: 'No talking: only listening' }, [icon('mic-off', 13)]) : null,
        ],
      )
      const since = this.channelSince(name)
      // The time is filled in by tickTimers, so a row drawn a second later still looks the same.
      const timer = since
        ? h('span', { class: 'voice-timer', title: 'How long somebody has been in here', data: { since: String(since) } })
        : null
      const head = h('div', { class: `rail-item voice-head${here === name ? ' on' : ''}` }, [
        join,
        timer,
        people.size ? h('span', { class: 'pill', text: String(people.size) }) : null,
      ])
      head.addEventListener('click', (ev) => {
        if ((ev.target as Element).closest('button')) return
        this.clickVoice(name)
      })
      if (canEdit) onContextMenu(head, () => this.voiceChannelActions(channel))
      const row = h('div', { class: 'voice-channel' })
      if (canEdit) this.orderByHand(row, name, true)
      // Anybody may drag themselves to another channel; only those who may move people drag others.
      this.takePeople(row, channel)
      rows.push({ key: name, el: row, also: JSON.stringify(channel) })
      // Each person in it is a row of their own, so one who starts talking leaves the others be.
      const inside: KeyedRow[] = [{ key: ':head', el: head, also: JSON.stringify([channel, canEdit]) }]
      for (const [key, ids] of people) {
        const member = this.voiceMember(key, ids, peers, names.get(key) ?? '', avatars.get(key) ?? '')
        inside.push({ key, el: member, also: JSON.stringify([ids, this.chat?.can('move') === true]) })
      }
      members.push(inside)
    }
    keyed(this.voiceList, rows).forEach((row, i) => keyed(row, members[i]))
    this.tickTimers()
    this.renderVoiceBar()
    this.renderCameras()
  }

  /** A tile for each camera that is on in your voice channel, yours too. */
  private renderCameras(): void {
    const voice = this.voice
    const here = voice?.state.channel ?? null
    const want = new Map<string, MediaStreamTrack>()
    if (voice && here) {
      for (const id of voice.membersOf(here)) {
        const track = id === this.selfId ? voice.cameraTrack : this.filming.has(id) ? voice.videoOf(id) : null
        if (track) want.set(id, track)
      }
    }
    for (const [id, t] of this.cameraTiles) {
      if (want.has(id)) continue
      t.video.srcObject = null
      t.tile.remove()
      this.cameraTiles.delete(id)
    }
    const peers = this.peersById()
    for (const [id, track] of want) {
      let t = this.cameraTiles.get(id)
      if (!t) {
        const video = document.createElement('video')
        video.autoplay = true
        video.muted = true
        video.playsInline = true
        video.className = 'camera-video'
        const tag = h('div', { class: 'stage-tag camera-tag' })
        const tile = h('div', { class: `camera-tile${id === this.selfId ? ' mine' : ''}` }, [video, tag])
        t = { tile, video, tag, track: null }
        this.cameraTiles.set(id, t)
        this.cameras.append(tile)
      }
      if (t.track !== track) {
        t.track = track
        t.video.srcObject = new MediaStream([track])
        void t.video.play().catch(() => undefined)
      }
      const key = id === this.selfId ? this.chat?.me ?? '' : peers.get(id)?.key ?? ''
      const name = id === this.selfId ? 'You' : (key && this.chat?.nameOf(key)) || peers.get(id)?.name || shortKey(key || id)
      if (t.tag.textContent !== name) t.tag.textContent = name
      t.tile.classList.toggle('talking', !!voice?.isTalking(id))
    }
    this.cameras.classList.toggle('hidden', this.cameraTiles.size === 0)
  }

  private async toggleCamera(): Promise<void> {
    const voice = this.voice
    if (!voice?.state.channel) return
    if (!voice.cameraOn && this.hasCamera === false) return
    try {
      await voice.setCamera(!voice.cameraOn)
    } catch (err) {
      toast(err instanceof Error ? err.message : 'The camera did not start.', 'bad', 8000)
    }
    this.draw()
  }

  private renderCameraButton(): void {
    const on = this.voice?.cameraOn === true
    // No camera to turn on: the button stays, held, and its tip says why.
    const missing = !on && this.hasCamera === false
    const tip = on ? 'Stop sharing camera' : missing ? 'No camera found' : 'Share camera'
    if (this.cameraButton.dataset.tip === tip) return
    clear(this.cameraButton)
    this.cameraButton.setAttribute('aria-label', on ? 'Turn off camera' : 'Turn on camera')
    this.cameraButton.dataset.tip = tip
    if (missing) this.cameraButton.setAttribute('aria-disabled', 'true')
    else this.cameraButton.removeAttribute('aria-disabled')
    this.cameraButton.classList.toggle('on', on)
    this.cameraButton.append(icon(on ? 'video' : 'video-off', 19))
  }

  /** Whether this device has a camera at all, asked again when one is plugged in or out. */
  private readonly findCameras = (): void => {
    navigator.mediaDevices?.enumerateDevices?.().then(
      (all) => {
        const has = all.some((d) => d.kind === 'videoinput')
        if (has === this.hasCamera) return
        this.hasCamera = has
        this.renderCameraButton()
      },
      () => undefined,
    )
  }

  private sessionsByPerson(members: string[], peers: Map<string, MeshPeer>): Map<string, string[]> {
    const people = new Map<string, string[]>()
    for (const id of members) {
      const key = id === this.selfId ? this.chat?.me ?? id : peers.get(id)?.key || id
      people.set(key, [...(people.get(key) ?? []), id])
    }
    return people
  }

  private voiceMember(
    key: string,
    ids: string[],
    peers: Map<string, MeshPeer>,
    logName: string,
    avatar: string,
  ): HTMLElement {
    const mine = ids.includes(this.selfId)
    const sounding = ids.map((id) => this.soundingNow(id)).find(Boolean)
    const talking = !!sounding || ids.some((id) => this.voice?.isTalking(id))
    const peer = mine ? null : [...peers.values()].find((p) => ids.includes(p.id) && p.name)
    const name = mine ? this.chat?.displayName ?? 'You' : peer?.name || logName || shortKey(key)
    const label = mine ? `${name} (you)` : name
    const sharing = mine
      ? (this.capture !== null ? this.selfId : null)
      : (ids.find((id) => this.sharers.has(id)) ?? null)
    const id = sharing ?? ids[0]
    const watching = this.watched.has(id)
    const member = h('div', { class: `voice-member${talking ? ' talking' : ''}${sounding ? ' sounding' : ''}` })
    if (sounding) member.dataset.sound = sounding.label
    // You drag yourself, and not the channel you are in.
    if (mine) {
      this.dragPerson(member, key)
      onContextMenu(member, () => this.myVoiceMenu())
      member.title = 'Drag to another voice channel to go there. Right click to change your voice.'
    } else {
      onContextMenu(member, () => [{ custom: this.volumeBlock(key, name) }])
      member.title = 'Right click for their volume'
      if (this.chat?.can('move')) {
        this.dragPerson(member, key)
        member.title = 'Drag to another voice channel to move them. Right click for their volume'
      }
    }
    const who = h('span', { class: 'truncate grow', text: label })
    const colour = this.chat?.levelOf(key).colour
    if (colour) who.style.color = roleInk(colour)
    member.append(h('i', { class: `dot ${talking ? 'talking' : 'good'}` }), avatarOf(key, name, avatar, 20), who)
    const own = this.voice?.state
    const quiet = mine
      ? own?.deafened
        ? 'deafened'
        : own?.muted
          ? 'muted'
          : null
      : ids.some((i) => this.quiet.get(i) === 'deafened')
        ? 'deafened'
        : (ids.map((i) => this.quiet.get(i)).find(Boolean) ?? null)
    if (quiet) {
      const deaf = quiet === 'deafened'
      member.append(
        h('span', { class: 'voice-quiet', title: deaf ? 'Deafened: hears nobody' : 'Muted' }, [
          icon('mic-off', 14),
          deaf ? icon('headphones-off', 14) : null,
        ]),
      )
    }
    // Local-only: I muted them for myself, which nobody else can see.
    if (!mine && mutedFor(key)) {
      member.append(
        h('span', { class: 'voice-quiet', title: 'Muted by you', ariaLabel: 'Muted by you' }, [icon('mute', 14)]),
      )
    }
    // Local-only: changes how my voice sounds to everyone else, but nobody else can see which.
    if (mine) {
      const changed = VOICES.find((v) => v.id === micSettings().voice && v.id !== 'off')
      if (changed) {
        member.append(
          h('span', { class: 'voice-game voice-changed', title: `Voice changed: ${changed.label}`, ariaLabel: `Voice changed: ${changed.label}` }, [
            icon('voice-fx', 14),
          ]),
        )
      }
    }
    if (mine ? this.voice?.cameraOn : ids.some((i) => this.filming.has(i))) {
      member.append(h('span', { class: 'voice-game voice-camera', title: 'Camera on' }, [icon('video', 14)]))
    }
    const game = mine ? playingNow() : (ids.map((i) => this.playingBy.get(i)).find(Boolean) ?? null)
    if (game) member.append(h('span', { class: 'voice-game', title: `Playing ${game.name}` }, [icon('game', 14)]))
    const song = mine ? listeningNow() : (ids.map((i) => this.listeningBy.get(i)).find(Boolean) ?? null)
    if (song) member.append(h('span', { class: 'voice-game voice-song', title: `Listening to ${song.title} on Spotify` }, [icon('music', 14)]))
    if (sharing !== null) {
      member.append(
        h('button', {
          class: `live-badge${watching ? ' on' : ''}`,
          text: 'Live',
          title: watching ? 'Stop watching' : `Watch ${label}`,
          ariaLabel: watching ? `Stop watching ${label}` : `Watch ${label}`,
          on: { click: () => this.watch(id) },
        }),
      )
    }
    return member
  }

  /** When the first of the people now in a voice channel came in. */
  private channelSince(name: string): number | null {
    let first = Infinity
    for (const id of this.voice?.membersOf(name) ?? []) {
      const at = id === this.selfId ? this.voice?.state.since : this.voiceSince.get(id)
      if (at && at < first) first = at
    }
    return Number.isFinite(first) ? first : null
  }

  private tickTimers(): void {
    const now = Date.now()
    for (const el of this.voiceList?.querySelectorAll<HTMLElement>('.voice-timer[data-since]') ?? []) {
      const text = clockFor(now - Number(el.dataset.since))
      if (el.textContent !== text) el.textContent = text
    }
  }

  private async sampleLink(): Promise<void> {
    if (!this.voice?.state.channel || this.linkBusy || document.hidden) {
      if (!this.voice?.state.channel) this.link = null
      return
    }
    this.linkBusy = true
    try {
      const peers = await this.voice.quality()
      const mean = (values: (number | null)[]): number | null => {
        const known = values.filter((v): v is number => v !== null)
        return known.length ? known.reduce((a, b) => a + b, 0) / known.length : null
      }
      let serverMs: number | null = null
      const base = this.space.channel?.serving ?? this.server
      if (base) {
        const started = performance.now()
        const res = await fetch(`${base}/api/v1/health`, { mode: 'cors', cache: 'no-store', signal: AbortSignal.timeout(4000) }).catch(
          () => null,
        )
        if (res?.ok) serverMs = Math.round(performance.now() - started)
      }
      this.link = {
        peers,
        pingMs: mean(peers.map((p) => p.pingMs)),
        jitterMs: mean(peers.map((p) => p.jitterMs)),
        lossPct: mean(peers.map((p) => p.lossPct)),
        serverMs,
      }
      this.paintLink()
    } finally {
      this.linkBusy = false
    }
  }

  /** good, warn or bad, from the ping and the loss. */
  private linkGrade(): 'good' | 'warn' | 'bad' {
    const link = this.link
    if (!link) return 'good'
    const ping = link.pingMs ?? link.serverMs ?? 0
    const loss = link.lossPct ?? 0
    if (ping > 250 || loss > 5) return 'bad'
    if (ping > 120 || loss > 2) return 'warn'
    return 'good'
  }

  private linkWords(): string {
    const link = this.link
    const ping = link?.pingMs ?? link?.serverMs ?? null
    return ping === null ? 'Connected' : `${Math.round(ping)} ms ping`
  }

  private paintLink(): void {
    const state = this.voiceBar.querySelector('.voice-bar-state')
    if (!state) return
    const grade = this.linkGrade()
    state.classList.remove('good', 'warn', 'bad')
    state.classList.add(grade)
    const signal = this.voiceBar.querySelector('.voice-signal')
    if (signal) {
      signal.classList.remove('good', 'warn', 'bad')
      signal.classList.add(grade)
      signal.setAttribute('title', this.linkWords())
    }
  }

  private linkDetails(): HTMLElement {
    const link = this.link
    const ms = (v: number | null | undefined): string => (v === null || v === undefined ? '...' : `${Math.round(v)} ms`)
    const pct = (v: number | null | undefined): string => (v === null || v === undefined ? '...' : `${v.toFixed(1)}%`)
    const line = (label: string, value: string): HTMLElement =>
      h('div', { class: 'row spread link-line' }, [h('span', { class: 'faint', text: label }), h('span', { text: value })])
    const box = h('div', { class: 'link-box' }, [
      h('div', { class: 'menu-volume-label', text: 'Connection' }),
      line('Average ping', ms(link?.pingMs)),
      line('Server', ms(link?.serverMs)),
      line('Jitter', ms(link?.jitterMs)),
      line('Packet loss', pct(link?.lossPct)),
    ])
    const peers = this.peersById()
    if (link?.peers.length) {
      box.append(h('div', { class: 'menu-line' }), h('div', { class: 'menu-volume-label', text: 'To each person' }))
      for (const p of link.peers) {
        const key = peers.get(p.peerId)?.key ?? ''
        const name = (key && this.chat?.nameOf(key)) || shortKey(key || p.peerId)
        box.append(line(name, `${ms(p.pingMs)}${p.lossPct ? ` · ${pct(p.lossPct)} lost` : ''}`))
      }
    } else if (link) {
      box.append(h('div', { class: 'tiny faint', text: 'Nobody else is in here, so the ping is to the server.' }))
    }
    return box
  }

  private renderVoiceBar(): void {
    const state = this.voice?.state
    const away = state?.channel || !this.chat?.can('soundboard') ? null : this.space.callElsewhere()
    this.voiceBar.classList.toggle('hidden', !state?.channel && !away)
    if (away) {
      // Not in voice here, but in it on another device of yours: this one is its soundboard.
      clear(this.voiceBar)
      const open: HTMLButtonElement = h(
        'button',
        {
          class: 'small primary',
          title: 'Play a sound in the call on your other device',
          on: { click: () => this.openRemoteBoard(open) },
        },
        [icon('music', 16), 'Soundboard'],
      )
      this.voiceBar.append(
        h('div', { class: 'voice-bar-top' }, [
          h('div', { class: 'voice-bar-text' }, [
            h('span', { class: 'voice-bar-state good' }, [h('span', { class: 'truncate', text: 'In a call on another device' })]),
            h('span', { class: 'tiny faint truncate', text: `${away.channel} / ${this.chat?.spaceName() || 'this space'}` }),
          ]),
          open,
        ]),
      )
    } else if (state?.channel) {
      clear(this.voiceBar)
      const call = isCallChannel(state.channel)
      const grade = this.linkGrade()
      const signal = h(
        'button',
        {
          class: `ghost icon-only voice-signal ${grade}`,
          title: this.linkWords(),
          ariaLabel: 'Connection details',
          data: { menu: 'link' },
        },
        [icon('signal', 18)],
      )
      signal.addEventListener('click', () => {
        if (!this.link) void this.sampleLink()
        openMenu(signal, [{ custom: this.linkDetails() }])
      })
      this.renderCameraButton()
      const quiet = !this.voice?.canTalk
      const tools = [
        h(
          'button',
          {
            class: `voice-tool${state.muted ? ' danger on' : ''}${quiet ? ' held' : ''}`,
            ariaLabel: quiet ? NO_TALKING : state.muted ? 'Unmute' : 'Mute',
            data: { tip: quiet ? NO_TALKING : state.muted ? 'Unmute' : 'Mute' },
            on: { click: () => this.toggleMute() },
          },
          [icon(state.muted ? 'mic-off' : 'mic', 19)],
        ),
        h(
          'button',
          {
            class: `voice-tool${state.deafened ? ' danger on' : ''}`,
            ariaLabel: state.deafened ? 'Undeafen' : 'Deafen',
            data: { tip: state.deafened ? 'Undeafen' : 'Deafen' },
            on: { click: () => this.voice?.setDeafened(!state.deafened) },
          },
          [icon(state.deafened ? 'headphones-off' : 'headphones', 19)],
        ),
        this.cameraButton,
        ...(call || !this.chat?.can('soundboard') ? [] : [this.boardButton]),
        ...(SHARES_SCREEN ? [this.shareButton] : []),
      ]
      this.voiceBar.append(
        h('div', { class: 'voice-bar-top' }, [
          // The signal shows how good the link is, in place of a dot, and opens the details.
          signal,
          h('div', { class: 'voice-bar-text' }, [
            h('span', { class: `voice-bar-state ${grade}` }, [h('span', { class: 'truncate', text: 'Connected' })]),
            h('span', {
              class: 'tiny faint truncate',
              text: call
                ? `Call with ${this.chat?.nameOf(this.space.call?.with ?? '') || 'somebody'}`
                : `${state.channel} / ${this.chat?.spaceName() || 'this space'}`,
            }),
          ]),
          h(
            'button',
            {
              class: 'voice-tool voice-leave',
              ariaLabel: 'Leave',
              data: { tip: 'Leave voice' },
              on: { click: () => this.leaveVoice() },
            },
            [icon('phone-off', 24)],
          ),
        ]),
        h('div', { class: `voice-tools${tools.length === 3 ? ' three' : tools.length === 5 ? ' five' : ''}` }, tools),
      )
    }
  }

  /** A click on a voice channel joins it, or leaves it when you are in it already. */
  private clickVoice(name: string): void {
    if (this.voice?.state.channel === name) this.leaveVoice()
    else void this.joinVoice(name)
  }

  private async joinVoice(name: string): Promise<void> {
    if (this.voice?.state.channel === name) return
    try {
      await this.space.joinVoice(name)
    } catch (err) {
      toast(err instanceof Error ? err.message : String(err), 'bad', 9000)
      return
    }
    this.announceMe()
    this.draw()
  }

  private async onMoved(data: Record<string, unknown>): Promise<void> {
    const asked = typeof data.channel === 'string' ? data.channel : ''
    const by = typeof data.by === 'string' ? data.by : ''
    const at = typeof data.at === 'number' ? data.at : 0
    const sig = typeof data.sig === 'string' ? data.sig : ''
    const channel = cleanChannel(asked)
    if (!channel || !by || !sig || !this.room || !this.chat) return

    const me = loadIdentity().pubkey
    if (!(await verifyClaim(['vmove', this.room.id, me, asked, at], sig, by))) return
    if (!this.chat.authority().can(by, 'move')) return
    // Only to a voice channel there is, that this person may go in, and not the one they are in.
    if (!this.chat.channelInfo(true).some((c) => c.name === channel)) return
    if (!this.chat.mayEnter(me, channel, true) || this.voice?.state.channel === channel) return
    // Replay guard: the signed time must climb per admin key. That is kept only while the page is
    // open, so a move must also be recent: one seen before, sent again after a reload, is old by then.
    // Clocks differ, so recent is a wide window.
    if (at <= (this.newestMoveBy.get(by) ?? 0) || Math.abs(Date.now() - at) > MOVE_FRESH_MS) return
    this.newestMoveBy.set(by, at)

    const who = this.chat.nameOf(by) || 'An admin'

    if (this.voice?.state.channel) {
      await this.voice.join(channel).catch(() => undefined)
      toast(`${who} moved you to ${channel}`, 'good', 5000)
      this.announceMe()
      this.draw()
      return
    }

    // A browser opens a microphone only on a user gesture, so this offers instead.
    toast(`${who} asked you to join ${channel}`, 'good', 12_000, {
      label: 'Join',
      run: () => void this.joinVoice(channel),
    })
  }

  private async callPerson(key: string): Promise<void> {
    try {
      await this.space.startCall(key)
      this.openDirect(key)
    } catch (err) {
      toast(err instanceof Error ? err.message : 'The call could not start.', 'warn', 6000)
    }
  }

  private leaveVoice(): void {
    // A screen shared in the call ends with it.
    if (this.capture && this.voice?.state.channel) this.stopSharing()
    this.space.leaveVoice()
    this.announceMe()
    this.draw()
  }

  private async moveTo(key: string, channel: string): Promise<void> {
    if (!this.room || !this.chat?.can('move')) return
    const sessions = (this.mesh?.peers() ?? []).filter((p) => p.key === key)
    // The device of theirs that is in voice, if one is: that is the one to move.
    const peer = sessions.find((p) => this.voice?.whereIs(p.id)) ?? sessions[0]
    if (!peer) {
      toast('They are not here right now.', 'warn', 4000)
      return
    }
    const label = this.chat.channelInfo(true).find((c) => c.name === channel)?.label ?? channel
    if (this.voice?.whereIs(peer.id) === channel) return
    if (!this.chat.mayEnter(key, channel, true)) {
      toast(`Their level may not go in ${label}.`, 'warn', 5000)
      return
    }
    const by = loadIdentity().pubkey
    const at = Date.now()
    const sig = await signClaim(['vmove', this.room.id, key, channel, at])
    void this.bus?.send({ type: 'vmove', to: peer.id, data: { channel, by, at, sig } })
  }

  /** What a right click on somebody offers: only what you can do. What they do now is in their profile. */
  private personMenu(key: string, role: string, you: boolean, here: boolean): MenuEntry[] {
    return this.actionsFor(key, role, you, here)
  }

  /**
   * A person's profile, beside their name: their picture large, their status, their level, and
   * what they do now. From it, a message to them, or the rest of what their right click offers.
   */
  private openProfile(key: string, anchor: HTMLElement, side: 'left' | 'right'): void {
    const chat = this.chat
    if (!chat || chat.log.hooks().some((hook) => hook.pub === key)) return
    const row = this.roster().find((r) => r.key === key)
    const you = key === chat.me
    const level = chat.levelOf(key)
    const role = chat.roles().get(key) ?? MEMBER
    const bot = you ? undefined : chat.log.bots().get(key)
    const yours = !!bot && bot.owner === chat.me
    const picture = chat.log.avatars().get(key) ?? ''
    const card = profileCard({
      key,
      name: you ? chat.displayName : row?.name || chat.nameOf(key),
      picture,
      cover: chat.log.covers().get(key) ?? '',
      you,
      presence: row?.here ? presenceLook(row.status, row.away) : null,
      statusText: row?.statusText ?? '',
      level: level.id === MEMBER ? null : { name: level.name, colour: level.colour },
      owner: key === chat.founder,
      sharing: row?.sharing === true,
      playing: row?.playing ?? null,
      listening: row?.listening ?? null,
      tag: shortKey(key),
      message: you
        ? undefined
        : () => {
            closeMenu()
            this.openDirect(key)
          },
      // The profile closes as the menu opens, and takes the button with it: so the menu opens
      // where the button was, under it.
      more: you
        ? undefined
        : (button) => {
            const at = button.getBoundingClientRect()
            openMenu(anchor, this.personMenu(key, role, false, row?.here === true), { at: { x: at.left, y: at.bottom + 6 } })
          },
      edit: you
        ? () => {
            closeMenu()
            void this.openSettings('profile')
          }
        : undefined,
      bot: bot ? { kind: bot.kind, yours } : null,
      changePicture: yours ? () => this.pickBotPicture(key) : undefined,
      rename: yours ? () => void this.renameBot(key, chat.nameOf(key)) : undefined,
      removePicture: yours && picture ? () => void this.setBotPicture(key, '') : undefined,
    })
    openMenu(anchor, [{ custom: card }], { className: 'profile-pop', beside: side })
  }

  /** A new picture for a bot that says it is yours, from a file on this device. */
  private pickBotPicture(bot: string): void {
    const pick = h('input', { type: 'file', class: 'hidden', ariaLabel: 'Choose a picture for the bot' })
    pick.accept = 'image/*'
    pick.addEventListener('change', async () => {
      const chosen = pick.files?.[0]
      pick.remove()
      if (!chosen) return
      try {
        await this.setBotPicture(bot, await squareThumb(chosen))
      } catch (err) {
        toast(err instanceof Error ? err.message : 'That picture could not be used.', 'bad', 7000)
      }
    })
    document.body.append(pick)
    pick.click()
  }

  /** Gives your bot its picture in every open space where it says it is yours, as your own picture goes everywhere. */
  private async setBotPicture(bot: string, picture: string): Promise<void> {
    closeMenu()
    await Promise.all(this.chatsWithMyBot(bot).map((chat) => chat.setBotPicture(bot, picture)))
  }

  /** A new name for your bot, in every open space where it says it is yours. */
  private async renameBot(bot: string, was: string): Promise<void> {
    closeMenu()
    const answer = await ask('Rename the bot', { value: was, ok: 'Rename', about: 'Everybody sees the new name, on its old messages too.' })
    const name = cleanName(answer ?? '')
    if (!name || name === was) return
    await Promise.all(this.chatsWithMyBot(bot).map((chat) => chat.renameBot(bot, name)))
  }

  private chatsWithMyBot(bot: string): RoomChat[] {
    const chats = spaces
      .all()
      .map((space) => space.chat)
      .filter((chat): chat is RoomChat => !!chat && chat.log.bots().get(bot)?.owner === chat.me)
    if (this.chat && !chats.includes(this.chat)) chats.push(this.chat)
    return chats
  }

  /** Right click on my own row: just the voice changer today, nested so more can join it later. */
  private myVoiceMenu(): MenuEntry[] {
    const chosen = VOICES.find((v) => v.id === micSettings().voice)
    return [
      {
        label: 'Voice changer',
        note: chosen && chosen.id !== 'off' ? chosen.label : 'Off',
        lead: h('span', { class: 'menu-icon' }, [icon('voice-fx', 16)]),
        submenu: this.voiceChangerMenu(),
      },
    ]
  }

  /** What my voice sounds like to everyone else. Local to this device, like the volume for others. */
  private voiceChangerMenu(): MenuEntry[] {
    const chosen = micSettings().voice
    return VOICES.map((v) => ({
      label: v.id === 'off' ? 'None' : v.label,
      note: v.about,
      current: v.id === chosen,
      run: () => changeMic({ voice: cleanVoice(v.id) }),
    }))
  }

  private volumeBlock(key: string, name: string): HTMLElement {
    const value = h('span', { class: 'tiny faint' })
    const range = h('input', {
      type: 'range',
      min: '0',
      max: String(LOUDEST * 100),
      step: '1',
      ariaLabel: `Volume for ${name}`,
      title: 'Double click for 100%',
    })
    range.value = String(Math.round(volumeFor(key) * 100))
    const mute = h('button', { class: 'switch-row menu-switch', role: 'switch' }, [
      h('span', { class: 'switch-words' }, [h('span', { class: 'switch-label', text: 'Mute' })]),
      h('span', { class: 'switch' }, [h('i')]),
    ])
    const paint = (): void => {
      const muted = mutedFor(key)
      value.textContent = muted ? 'Muted' : `${range.value}%`
      mute.setAttribute('aria-checked', String(muted))
      range.classList.toggle('muted', muted)
    }
    const set = (percent: number): void => {
      // Held a little at 100, where the slider is hard to land by hand.
      range.value = String(Math.abs(percent - 100) <= SNAP_PERCENT ? 100 : percent)
      setVolumeFor(key, Number(range.value) / 100)
      if (mutedFor(key)) setMutedFor(key, false)
      paint()
    }
    range.addEventListener('input', () => set(Number(range.value)))
    range.addEventListener('dblclick', () => set(100))
    mute.addEventListener('click', () => {
      setMutedFor(key, !mutedFor(key))
      paint()
    })
    paint()
    // Their equalizer folds away under the volume, so the menu stays short.
    const eqToggle = h('button', { class: 'switch-row menu-switch eq-toggle', type: 'button' }, [
      h('span', { class: 'switch-words' }, [h('span', { class: 'switch-label', text: 'Equalizer' })]),
      h('span', { class: 'tiny faint', text: isFlat(eqFor(key)) ? 'Off' : 'On' }),
    ])
    eqToggle.setAttribute('aria-expanded', 'false')
    const eqHolder = h('div', { class: 'menu-eq' })
    eqHolder.hidden = true
    eqToggle.addEventListener('click', (ev) => {
      ev.stopPropagation()
      if (!eqHolder.firstChild) eqHolder.append(eqEditor(() => eqFor(key), (gains) => setEqFor(key, gains), true))
      eqHolder.hidden = !eqHolder.hidden
      eqToggle.setAttribute('aria-expanded', String(!eqHolder.hidden))
    })
    return h('div', { class: 'menu-volume' }, [
      h('div', { class: 'row spread' }, [h('span', { class: 'menu-volume-label', text: `${name}’s volume` }), value]),
      range,
      mute,
      eqToggle,
      eqHolder,
    ])
  }

  private actionsFor(key: string, role: string, you: boolean, here: boolean): MenuEntry[] {
    const chat = this.chat
    if (!chat || you) return []
    const items: MenuEntry[] = []
    const logName = chat.nameOf(key)
    const name = logName || shortKey(key)

    items.push({
      label: 'Message',
      note: 'Privately, sealed to the two of you',
      run: () => this.openDirect(key),
    })
    if (here) {
      items.push({
        label: 'Call',
        note: 'A voice call, just the two of you',
        run: () => void this.callPerson(key),
      })
    }
    if (logName) {
      items.push({
        label: 'Mention',
        note: 'Puts @' + name + ' in the message you are writing',
        run: () => {
          this.chatPanel.insert(`@${name} `)
          this.chatPanel.focus()
        },
      })
    }
    const auth = chat.authority()
    const me = chat.me
    // A level is changed in the space settings, under Members, not here.
    if (auth.mayRemove(me, key)) {
      items.push('line')
      if (role === 'kicked') {
        items.push({
          label: auth.isBanned(key) ? 'Unban' : 'Let back in',
          run: () => void this.setRole(key, MEMBER),
        })
      } else {
        items.push({
          label: 'Remove',
          note: 'Everything they write after this is ignored by everybody',
          danger: true,
          run: async () => {
            if (!(await confirmDanger(`Remove ${name} from this space?`, this.hooksStopNote(), 'Remove'))) return
            void this.setRole(key, 'kicked')
          },
        })
        items.push({
          label: 'Ban',
          note: 'Remove them, and close the old invite links',
          danger: true,
          run: () => void this.ban(key),
        })
      }
    }
    return items
  }

  private announceMe(): void {
    this.mesh?.announce()
  }

  private roster(): PersonRow[] {
    const chat = this.chat
    const rows = new Map<string, PersonRow>()

    const put = (key: string, patch: Partial<PersonRow>): void => {
      const was = rows.get(key)
      rows.set(key, {
        key,
        name: '',
        here: false,
        talking: false,
        sharing: false,
        voice: null,
        you: false,
        away: false,
        playing: null,
        listening: null,
        status: 'online',
        statusText: '',
        ...was,
        ...patch,
      })
    }

    const seen = chat?.lastSeen() ?? new Map<string, number>()
    const cutoff = Date.now() - RECENT_MS
    for (const [key, name] of chat?.log.names() ?? []) {
      if ((seen.get(key) ?? 0) < cutoff) continue
      put(key, { name })
    }

    put(chat?.me ?? 'you', {
      name: chat?.displayName ?? 'You',
      here: true,
      you: true,
      away: document.hidden,
      playing: playingNow(),
      listening: listeningNow(),
      status: loadStatus().mode,
      statusText: loadStatus().text,
      sharing: this.capture !== null,
      voice: this.voice?.state.channel ?? null,
      talking: this.voice?.isTalking(this.selfId) ?? false,
    })

    for (const peer of this.mesh?.peers() ?? []) {
      const key = peer.key || peer.id
      const was = rows.get(key)
      const status = this.statusBy.get(peer.id)
      // Invisible: here for voice and calls, and listed with the people who are away.
      const hidden = status?.mode === 'invisible'
      if (hidden && was?.here) continue
      put(key, {
        name: peer.name || was?.name || '',
        here: !hidden,
        status: hidden ? 'online' : (status?.mode ?? 'online'),
        statusText: hidden ? '' : (status?.text ?? ''),
        away: this.away.has(peer.id) && !(was?.here && !was.away),
        playing: this.playingBy.get(peer.id) ?? was?.playing ?? null,
        listening: this.listeningBy.get(peer.id) ?? was?.listening ?? null,
        sharing: this.sharers.has(peer.id) || was?.sharing === true,
        voice: this.voice?.whereIs(peer.id) ?? was?.voice ?? null,
        talking: this.voice?.isTalking(peer.id) === true || was?.talking === true,
      })
    }

    dropOtherDeviceRows(rows, chat?.displayName ?? '')

    const auth = chat?.authority()
    const rank = new Map([...rows.keys()].map((key) => [key, auth?.levelOf(key).rank ?? 0]))
    return [...rows.values()].sort((a, b) => {
      if (a.you !== b.you) return a.you ? -1 : 1
      if (a.here !== b.here) return a.here ? -1 : 1
      const byRank = (rank.get(b.key) ?? 0) - (rank.get(a.key) ?? 0)
      if (byRank !== 0) return byRank
      return (a.name || a.key).localeCompare(b.name || b.key)
    })
  }

  private renderPeople(order: PersonRow[]): void {
    if (this.personDrag || this.heldForPress()) return
    const rows: KeyedRow[] = []
    const chat = this.chat
    const roles = chat?.roles() ?? new Map<string, string>()
    const avatars = chat?.log.avatars() ?? new Map<string, string>()

    const visible = order.filter((r) => (roles.get(r.key) ?? 'member') !== 'kicked' || r.you)
    const head = (text: string): HTMLElement => h('div', { class: 'rail-head' }, [h('span', { class: 'eyebrow', text })])
    const draw = (row: PersonRow): void => {
      const role = roles.get(row.key) ?? 'member'
      rows.push({
        key: row.key,
        el: this.personRow(row, role, avatars.get(row.key) ?? ''),
        also: JSON.stringify([role, row.you, row.here, this.chat?.can('move') === true]),
      })
    }

    // As Discord does: whoever is connected is under their level, the highest first, idle or
    // away ones too, and a plain member under Online. Whoever is not connected at all is under
    // Offline, whatever their level.
    // AI agents and other bots are not people: they have a section of their own, at the bottom.
    const bots = chat?.log.bots() ?? new Map()
    const groups = new Map<string, { name: string; rank: number; rows: PersonRow[] }>()
    for (const row of visible) {
      const level = chat?.levelOf(row.key)
      const plain = !level || level.id === MEMBER
      const bot = bots.has(row.key) && !row.you
      const id = bot ? ':bots' : !row.here ? ':offline' : plain ? ':online' : level.id
      const name = bot ? 'Bots' : !row.here ? 'Offline' : plain ? 'Online' : level.name
      // Online under every level, then Offline, and the bots last of all.
      const rank = bot ? -3 : !row.here ? -2 : plain ? -1 : level.rank
      const group = groups.get(id) ?? { name, rank, rows: [] }
      group.rows.push(row)
      groups.set(id, group)
    }
    for (const [id, group] of [...groups].sort(([, a], [, b]) => b.rank - a.rank || a.name.localeCompare(b.name))) {
      rows.push({ key: `:group:${id}`, el: head(`${group.name} · ${group.rows.length}`) })
      for (const row of group.rows) draw(row)
    }
    keyed(this.peopleList, rows)
  }

  private personRow(row: PersonRow, role: string, avatar: string): HTMLElement {
    const label = row.name || shortKey(row.key)
    const level = this.chat?.levelOf(row.key)
    const shown = h('span', { class: 'truncate person-name', text: row.you ? `${label} (you)` : label })
    shown.style.setProperty('--hue', String(spaceHue(row.key)))
    if (level?.colour) shown.style.color = roleInk(level.colour)

    // Who is talking shows in the voice channel on the left, not here.
    const bot = row.you ? undefined : this.chat?.log.bots().get(row.key)
    const rowClass = `rail-person${row.here || bot ? '' : ' away'}${bot ? ' bot' : ''}`
    const person = h('div', { class: rowClass }, [
      h('span', { class: 'person-face' }, [
        avatarOf(row.key, row.name, avatar, 32),
        bot ? botBadge(bot.kind) : row.here ? this.presenceDot(row) : null,
      ]),
      h('div', { class: 'person-text' }, [
        h('div', { class: 'row person-line' }, [
          shown,
          role === OWNER
            ? h('span', { class: 'crown', title: 'Made this space' }, [icon('crown', 12)])
            : null,
          role === 'kicked'
            ? h('span', { class: 'tiny faint', text: this.chat?.authority().isBanned(row.key) ? 'banned' : 'removed' })
            : null,
        ]),
        this.personDoing(row),
      ]),
      this.songArt(row),
    ])
    // A click opens their profile, as on Discord, and a right click what you can do about them.
    person.dataset.menu = `person:${row.key}`
    person.tabIndex = 0
    person.setAttribute('role', 'button')
    person.setAttribute('aria-label', `Profile of ${label}`)
    person.classList.add('has-menu')
    const open = (): void => this.openProfile(row.key, person, 'left')
    person.addEventListener('click', open)
    person.addEventListener('keydown', (ev) => {
      if (ev.key !== 'Enter' && ev.key !== ' ') return
      ev.preventDefault()
      open()
    })
    if (!row.you) onContextMenu(person, () => this.personMenu(row.key, role, row.you, row.here))
    if (!row.you && row.here && this.chat?.can('move')) this.dragPerson(person, row.key)
    return person
  }

  /** The cover of the song they listen to, small, at the end of their row. */
  private songArt(row: PersonRow): HTMLElement | null {
    const art = row.listening?.art
    if (!art) return null
    const img = h('img', { class: 'person-art', title: row.listening!.title })
    img.alt = ''
    img.referrerPolicy = 'no-referrer'
    img.decoding = 'async'
    img.addEventListener('error', () => img.remove())
    img.src = art
    return img
  }

  private presenceDot(row: PersonRow): HTMLElement {
    const look = presenceLook(row.status, row.away)
    return h('i', { class: `dot ${look.dot}`, title: row.you && row.status === 'invisible' ? 'Invisible: you show as offline' : look.words })
  }

  private personDoing(row: PersonRow): HTMLElement | null {
    if (row.sharing) {
      return h('span', { class: 'person-doing live' }, [h('i', { class: 'live-dot' }), 'Sharing their screen'])
    }
    if (row.statusText) {
      return h('span', { class: 'person-doing said', title: row.statusText }, [h('span', { class: 'truncate', text: row.statusText })])
    }
    if (row.playing) {
      const { name, since } = row.playing
      return h('span', { class: 'person-doing game', title: `Playing ${name} ${forHowLong(Date.now() - since)}` }, [
        icon('game', 12),
        marquee(`Playing ${name}`),
      ])
    }
    if (row.listening) {
      const { title, artist } = row.listening
      // The song's own name, sliding along when it is too long to fit, as Discord does.
      return h('span', { class: 'person-doing listening', title: `Listening to ${title}${artist ? ` by ${artist}` : ''} on Spotify` }, [
        icon('music', 12),
        marquee(title),
      ])
    }
    if (!row.voice) return null
    return h('span', { class: 'person-doing' }, [
      icon('volume-low', 11),
      isCallChannel(row.voice) ? 'In a call' : `In ${row.voice}`,
    ])
  }

  private async findGifs(term: string): Promise<{ gifs: Gif[]; from: string }> {
    if (!this.server || !(await serverHasGifs(this.server))) return { gifs: [], from: '' }
    return serverGifs(this.server, term)
  }

  private async openGifPicker(term: string): Promise<void> {
    if (this.gifClose) {
      this.gifClose()
      if (!term) return
    }
    const grid = h('div', { class: 'gif-grid' })
    const status = h('div', { class: 'gif-status tiny faint' })
    const box = h('input', {
      type: 'text',
      class: 'gif-search',
      placeholder: 'Search GIFs',
      ariaLabel: 'Search GIFs',
      value: term.trim(),
    })

    // All is the search; Favourites is what you starred, and needs no server.
    let view: 'all' | 'favourites' = 'all'
    const tab = (which: typeof view, label: string): HTMLButtonElement =>
      h('button', {
        class: 'ghost gif-tab',
        text: label,
        role: 'tab',
        on: {
          click: () => {
            if (view === which) return
            view = which
            paintTabs()
            void run()
          },
        },
      })
    const allTab = tab('all', 'All')
    const favouritesTab = tab('favourites', 'Favourites')
    const paintTabs = (): void => {
      for (const [button, which] of [[allTab, 'all'], [favouritesTab, 'favourites']] as const) {
        button.setAttribute('aria-selected', String(view === which))
        button.classList.toggle('on', view === which)
      }
    }
    paintTabs()

    const pop = h('div', { class: 'gif-pop', role: 'dialog', ariaLabel: 'GIFs' }, [
      h('div', { class: 'row spread' }, [
        h('div', { class: 'row gif-tabs', role: 'tablist', ariaLabel: 'Which GIFs' }, [allTab, favouritesTab]),
        h(
          'button',
          {
            class: 'ghost icon-only pop-close',
            title: 'Close',
            ariaLabel: 'Close the GIF picker',
            on: { click: () => done() },
          },
          [icon('close', 18)],
        ),
      ]),
      box,
      grid,
      status,
    ])

    const onKey = (ev: KeyboardEvent): void => {
      if (ev.key === 'Escape') {
        ev.stopPropagation()
        done()
      }
    }
    const onAway = (ev: PointerEvent): void => {
      const target = ev.target as Node
      if (pop.contains(target) || this.chatPanel.gifAnchor.contains(target)) return
      done()
    }
    let timer: number | null = null
    const done = (): void => {
      if (this.gifClose === done) this.gifClose = null
      if (timer !== null) window.clearTimeout(timer)
      pop.remove()
      window.removeEventListener('keydown', onKey, true)
      window.removeEventListener('pointerdown', onAway, true)
      window.removeEventListener('resize', place)
    }
    const place = (): void => {
      const at = this.chatPanel.gifAnchor.getBoundingClientRect()
      if (at.width === 0) return
      pop.classList.add('placed')
      const width = pop.offsetWidth
      pop.style.left = `${Math.round(Math.max(8, Math.min(at.right - width, window.innerWidth - width - 8)))}px`
      pop.style.bottom = `${Math.round(window.innerHeight - at.top + 8)}px`
      // Never up under the desktop app's title bar.
      pop.style.maxHeight = `${Math.round(at.top - 8 - viewArea().top)}px`
    }
    // On a phone a sheet from the bottom, with no keyboard over the GIFs until the search is tapped.
    const sheet = phone()
    if (sheet) asSheet(pop, () => done())
    window.addEventListener('keydown', onKey, true)
    window.addEventListener('pointerdown', onAway, true)

    const send = (g: Gif): void => {
      done()
      void this.publish((c) => c.say(gifLink(g), this.channel))
    }

    /** A GIF with its star, which keeps it in Favourites. */
    const choice = (g: Gif): HTMLElement => {
      const cell = gifCell(g)
      cell.addEventListener('click', () => send(g))
      const star = h('button', { class: 'gif-star', on: { click: (ev) => {
        ev.stopPropagation()
        toggleFavouriteGif(g)
        paintStar()
        // Taken out while looking at the favourites: it goes from the list at once.
        if (view === 'favourites') void run()
      } } }, [icon('star', 16)])
      const paintStar = (): void => {
        const on = isFavouriteGif(g)
        star.classList.toggle('on', on)
        star.title = on ? 'Take out of favourites' : 'Add to favourites'
        star.setAttribute('aria-label', star.title)
        star.setAttribute('aria-pressed', String(on))
      }
      paintStar()
      return h('div', { class: 'gif-cell' }, [cell, star])
    }

    let asking = 0
    const run = async (): Promise<void> => {
      const mine = ++asking
      if (view === 'favourites') {
        const starred = favouriteGifs()
        clear(grid)
        clear(status)
        grid.append(...starred.map(choice))
        if (starred.length === 0) status.textContent = 'No favourites yet. Press the star on a GIF to keep it here.'
        return
      }
      const wanted = box.value.trim()
      status.textContent = 'Looking...'
      // Grey tiles hold the grid's shape while the answer comes.
      if (grid.childElementCount === 0) {
        for (let i = 0; i < 12; i++) grid.append(h('div', { class: 'gif-choice gif-skeleton' }))
      }
      const { gifs, from } = await this.findGifs(wanted)
      if (mine !== asking || !pop.isConnected) return
      clear(grid)
      grid.append(...gifs.map(choice))
      if (gifs.length > 0) {
        clear(status)
        return
      }
      clear(status)
      status.append(...this.gifTrouble(wanted, from))
    }

    box.addEventListener('input', () => {
      // A search is for all the GIFs there are.
      if (view !== 'all') {
        view = 'all'
        paintTabs()
      }
      if (timer !== null) window.clearTimeout(timer)
      timer = window.setTimeout(() => void run(), 400)
    })
    box.addEventListener('keydown', (ev) => {
      if ((ev as KeyboardEvent).key !== 'Enter') return
      ev.preventDefault()
      if (timer !== null) window.clearTimeout(timer)
      void run()
    })

    document.body.append(pop)
    this.gifClose = done
    if (!sheet) {
      place()
      window.addEventListener('resize', place)
      box.focus()
    }
    await run()
  }

  private gifTrouble(wanted: string, from: string): (string | Node)[] {
    if (from === '') {
      return [
        this.server
          ? `GIF search is off on ${serverTag(this.server)}. Whoever runs it turns it on with a key; see server/README.md.`
          : 'GIF search needs a server, and this space has none.',
      ]
    }
    if (!wanted) return ['Nothing came back. Type what to look for.']
    return [`Nothing for "${wanted}" from ${from}. Try other words.`]
  }

  private openPins(): void {
    const chat = this.chat
    if (!chat) return
    const pinned = chat
      .messages(this.channel)
      .filter((m) => m.pinned)
      .sort((a, b) => b.at - a.at)
    const list = h('div', { class: 'pin-list' })
    for (const m of pinned) {
      list.append(
        this.chatPanel.pinnedCard(m, () => {
          closeMenu()
          this.goTo(m)
        }),
      )
    }
    if (pinned.length === 0) list.append(h('div', { class: 'pin-empty faint', text: 'Nothing is pinned here yet.' }))
    openMenu(this.pinsButton, [{ heading: `Pinned in #${this.channel}` }, { custom: list }], { className: 'pins-menu' })
  }

  /** Opens the channel you were in last time, as soon as the space knows it. */
  resumeChannel(name: string): void {
    if (name === this.channel) return
    this.wantChannel = name
    this.draw()
    // History that never lists it: the channel is gone, and general it is.
    void this.space.ready.then(() => window.setTimeout(() => (this.wantChannel = null), RESUME_GIVE_UP_MS))
  }

  /** For a message link: the message in its channel or thread, lit. Only one in a channel you may see. */
  openMessage(id: string): void {
    const started = Date.now()
    const look = (): void => {
      const chat = this.chat
      const m = chat?.log.messages().find((x) => x.id === id)
      if (chat && m && chat.channels().includes(m.channel)) return this.goTo(m)
      if (this.stopped) return
      // History can come in a little after the space is ready.
      if (Date.now() - started < MESSAGE_LINK_WAIT_MS) return void window.setTimeout(look, 300)
      toast('That message is not here. It may be deleted, or in a channel you cannot see.', 'warn')
    }
    void this.space.ready.then(look)
  }

  /** For a notification's click. Only a channel you may see. */
  openChannelNamed(name: string): void {
    if (this.chat?.channels().includes(name)) this.openChannel(name)
  }

  private openChannel(name: string): void {
    this.showRail(null)
    const hadNote = this.closePage()
    if (name === this.channel && !this.thread) {
      if (hadNote) this.draw()
      return
    }
    this.chatPanel.keepDraft()
    this.channel = name
    this.thread = null
    this.chatPanel.setThread(null)
    this.chatPanel.setDirect(null)
    this.chatPanel.useDraft(name)
    this.readWhenOpened = this.read[name] ?? 0
    saveScreen({ kind: 'space', room: this.space.room.id, channel: name })
    this.stopWatching()
    this.draw()
  }

  /** "/poll Tea or coffee? tea, coffee, neither" in one line, or prompts for what is missing. */
  private async newPoll(line = ''): Promise<void> {
    const mark = line.search(/[?]/)
    let question = mark === -1 ? '' : line.slice(0, mark + 1).trim()
    let raw = mark === -1 ? '' : line.slice(mark + 1).trim()
    if (!question) question = (await ask('What is the question?', { value: line, ok: 'Next' }))?.trim() ?? ''
    if (!question) return
    if (!raw) raw = (await ask('The answers, separated by commas.', { value: 'Yes, No', ok: 'Ask' }))?.trim() ?? ''
    if (!raw) return
    const options = raw
      .split(',')
      .map((o) => o.trim())
      .filter(Boolean)
    if (options.length < 2) {
      toast('A poll needs at least two answers.', 'warn')
      return
    }
    await this.publish((c) => c.askPoll(question, options, this.channel))
  }

  private async resetSpace(): Promise<void> {
    const ok = await confirmDanger(
      'Clear the history in this space for everybody?',
      'Messages, polls and pins go, on every device that is in the space or ' +
        'joins it later. Names, channels and who runs the place stay. ' +
        (this.server
          ? 'The server stops handing the old history to anybody. A copy somebody already saved stays theirs.'
          : 'Anybody who has already saved a copy of the history keeps it. There is ' +
            'no server to take it back from them.'),
      'Clear history',
    )
    if (!ok) return
    await this.publish((c) => c.reset())
    this.draw()
  }

  /** Asks for a name and who can see it, and makes the channel. `open` goes to a new text channel. */
  private async newChannel(voice: boolean, open = true): Promise<void> {
    if (!this.chat?.can('channels')) {
      toast('Your level cannot make channels.', 'warn')
      return
    }
    const levels = this.chat.levels().filter((l) => l.id !== OWNER).map((l) => ({ id: l.id, name: l.name, colour: l.colour }))
    const answer = await askChannel(voice, levels)
    if (answer === null) return
    const name = cleanChannel(answer.name)
    if (!name) {
      toast('A channel name needs a letter or a number in it.', 'warn')
      return
    }
    await this.publish((c) => c.makeChannel(name, voice, answer.levels))
    if (!open) return
    if (!voice) this.openChannel(name)
    else this.draw()
  }

  private renderShareButton(): void {
    const sharing = this.capture !== null
    if (this.shareButtonSharing !== sharing) {
      this.shareButtonSharing = sharing
      clear(this.shareButton)
      this.shareButton.setAttribute('aria-label', sharing ? 'Stop sharing' : 'Share screen')
      this.shareButton.dataset.tip = sharing ? 'Stop sharing screen' : 'Share screen'
      this.shareButton.append(icon(sharing ? 'stop' : 'monitor', sharing ? 16 : 19))
      this.shareButton.classList.toggle('danger', sharing)
      this.shareButton.classList.toggle('on', sharing)
    }
    this.stage.classList.toggle('hidden', this.watched.size === 0)
    this.renderStreams()
  }

  private async toggleShare(): Promise<void> {
    if (this.capture) {
      this.stopSharing()
      this.draw()
      return
    }
    const blocker = hostBlocker(checkSupport())
    if (blocker) {
      toast(blocker, 'bad', 8000)
      return
    }
    try {
      this.capture = await captureScreen({
        maxHeight: this.settings.maxHeight,
        fps: this.settings.fps,
        wantSystemAudio: this.settings.shareSystemAudio,
      })
    } catch (err) {
      if (!(err instanceof CaptureError) || err.kind !== 'denied') {
        toast(err instanceof CaptureError ? err.message : String(err), 'bad', 8000)
      }
      return
    }

    this.mixer = new AudioMixer()
    await this.mixer.resume()
    this.mixer.attachSystem(
      this.capture.systemAudio ? new MediaStream([this.capture.systemAudio]) : null,
    )
    this.outStream = new MediaStream([this.capture.video, this.mixer.track])
    this.capture.video.addEventListener('ended', () => {
      if (this.capture) {
        this.stopSharing()
        this.draw()
      }
    })

    this.sharedAt = Date.now()
    chirpStream()
    this.showOwnPreview()
    this.announceMe()
    this.draw()
  }

  /**
   * A share that has just started, in your voice channel or outside voice, plays a sound. One
   * that was already going when this page first heard of it does not.
   */
  private shareIsNew(where: string, lasted: unknown): boolean {
    if (typeof lasted !== 'number' || !Number.isFinite(lasted) || lasted > SHARE_NEW_MS) return false
    return where === NO_VOICE || where === this.voice?.state.channel
  }

  private stopSharing(): void {
    for (const peer of this.watchers.values()) peer.close()
    this.watchers.clear()
    this.capture?.stream.getTracks().forEach((t) => t.stop())
    this.capture = null
    this.mixer?.close()
    this.mixer = null
    this.outStream = null
    this.dropTile(this.selfId)
    this.announceMe()
  }

  private closeWatcher(id: string): void {
    this.watchers.get(id)?.close()
    this.watchers.delete(id)
  }

  /**
   * Whether this session may watch what is shared here: somebody not removed, who may go in the
   * voice channel it is shared from, and not past the most watchers at once. In a call, only
   * the other person.
   */
  private mayWatch(session: string): boolean {
    const chat = this.chat
    if (!chat || (!this.watchers.has(session) && this.watchers.size >= MAX_WATCHERS)) return false
    const key = this.keyOf(session)
    if (chat.authority().isKicked(key)) return false
    const channel = this.voice?.state.channel
    if (!channel) return true
    if (isCallChannel(channel)) return !!this.space.call && key === this.space.call.with
    return chat.mayEnter(key, channel, true)
  }

  private admitWatcher(peerId: string): void {
    if (!this.outStream) return
    const peer = new HostPeer({
      viewerId: peerId,
      stream: this.outStream,
      mode: this.settings.mode,
      codec: this.settings.codec,
      hardware: this.gpu.hardware,
      send: (type, data) =>
        void this.bus?.send({
          type,
          to: peerId,
          data: type === 'ice' ? { ...(data as Record<string, unknown>), side: 'host' } : data,
        }),
      onChange: () => this.draw(),
      onFailed: (reason) => toast(reason, 'bad', 8000),
    })
    this.watchers.set(peerId, peer)
    void peer.setPlan(this.plan(this.watchers.size))
  }

  private liveHere(peers: Map<string, MeshPeer>): LiveStream[] {
    const out: LiveStream[] = []
    if (this.capture) {
      out.push({ id: this.selfId, name: 'Your screen', you: true, key: this.chat?.me ?? '' })
    }
    for (const id of this.sharers.keys()) {
      if (id === this.selfId) continue
      const peer = peers.get(id)
      out.push({ id, name: peer?.name || shortKey(id), you: false, key: peer?.key ?? '' })
    }
    return out
  }

  private sharerByKey(key: string): string | null {
    const peers = this.peersById()
    for (const id of this.sharers.keys()) {
      if (id !== this.selfId && peers.get(id)?.key === key) return id
    }
    return null
  }

  private joinStream(key: string): void {
    const id = this.sharerByKey(key)
    if (!id) {
      toast('That stream has ended.', 'warn')
      return
    }
    if (!this.watched.has(id)) this.watch(id)
  }

  private watch(peerId: string): void {
    if (this.watched.has(peerId)) {
      this.dropTile(peerId)
      this.announceMe()
      this.draw()
      return
    }
    if (peerId === this.selfId) {
      if (!this.outStream) return
      const entry = this.addTile(peerId)
      entry.surface.setStream(this.outStream)
      entry.tile.append(this.qualityMenu())
      this.draw()
      return
    }
    const entry = this.addTile(peerId)
    entry.peer = new ViewerPeer({
      send: (type, data) =>
        void this.bus?.send({
          type,
          to: peerId,
          data: type === 'ice' ? { ...(data as Record<string, unknown>), side: 'viewer' } : data,
        }),
      onStream: (stream) => {
        entry.surface.setStream(stream)
        void entry.surface.tryUnmute().then((got) => {
          if (!got) entry.surface.setSoundPrompt(() => void entry.surface.tryUnmute())
        })
      },
      onChange: () => this.draw(),
      onFailed: (reason) => toast(reason, 'bad', 8000),
    })
    void this.bus?.send({ type: 'hello', to: peerId })
    this.announceMe()
    this.draw()
  }

  private addTile(id: string): StageTile {
    const mine = id === this.selfId
    const surface = new VideoSurface({
      muted: true,
      showVolume: true,
      close: mine
        ? { label: 'Stop sharing', icon: 'stop', run: () => void this.toggleShare(), danger: true }
        : {
            label: 'Stop watching',
            icon: 'close',
            run: () => {
              this.dropTile(id)
              this.announceMe()
              this.draw()
            },
          },
    })
    // Your own screen's tag says what goes out: the tab above it says who is watching.
    const tag = h('div', { class: 'stage-tag', text: mine ? 'You' : '' })
    const tile = h('div', { class: 'stage-tile' }, [surface.root, tag])
    this.stage.append(tile)
    const entry: StageTile = { peer: null, surface, tile, tag, told: null, toldAt: 0, health: new IssueWatch() }
    this.watched.set(id, entry)
    this.stage.classList.remove('hidden')
    return entry
  }

  private dropTile(id: string): void {
    const entry = this.watched.get(id)
    if (!entry) return
    entry.peer?.close()
    entry.surface.destroy()
    entry.tile.remove()
    this.watched.delete(id)
    if (this.watched.size === 0) this.stage.classList.add('hidden')
  }

  private watcherNames(sharer: string, peers: Map<string, MeshPeer>): string[] {
    const names = new Set<string>()
    const note = (session: string): void => {
      const p = peers.get(session)
      names.add(p ? p.name || shortKey(p.key || session) : shortKey(session))
    }
    for (const [session, targets] of this.watchingBy) {
      if (targets.includes(sharer) && session !== this.selfId) note(session)
    }
    if (sharer === this.selfId) for (const id of this.watchers.keys()) note(id)
    return [...names]
  }

  /** Swaps the stage to one share, as a click in the rail does. */
  private switchTo(id: string): void {
    for (const other of [...this.watched.keys()]) if (other !== id) this.dropTile(other)
    if (this.watched.has(id)) {
      this.announceMe()
      this.draw()
      return
    }
    this.watch(id)
  }

  private renderShareList(live: LiveStream[], peers: Map<string, MeshPeer>): void {
    const sharing = this.capture !== null
    // A row like a channel's: what it does, in words.
    this.railShareButton.title = sharing ? 'Stop sharing your screen' : 'Anybody here can share, in voice or not'
    this.railShareButton.classList.toggle('danger', sharing)
    if (this.railShareButton.dataset.sharing !== String(sharing)) {
      this.railShareButton.dataset.sharing = String(sharing)
      this.railShareButton.replaceChildren(
        icon(sharing ? 'stop' : 'monitor', 16),
        h('span', { class: 'truncate grow', text: sharing ? 'Stop sharing' : 'Share your screen' }),
      )
    }

    const rows: KeyedRow[] = []
    for (const one of live) {
      const eyes = one.you ? this.watchers.size : this.watcherNames(one.id, peers).length
      const channel = this.sharers.get(one.id)
      const where = one.you
        ? this.voice?.state.channel ?? ''
        : channel && channel !== NO_VOICE
          ? channel
          : ''
      const item = h(
        'button',
        {
          class: `rail-item share-item${this.watched.has(one.id) ? ' on' : ''}`,
          title: one.you ? 'Show your own screen' : `Watch ${one.name}`,
          on: { click: () => this.switchTo(one.id) },
        },
        [
          avatarOf(one.key || one.id, one.you ? (this.chat?.displayName ?? '') : one.name, this.chat?.avatarOf(one.key) ?? '', 20),
          h('span', { class: 'share-words' }, [
            h('span', { class: 'truncate', text: one.you ? 'Your screen' : one.name }),
            where || eyes
              ? h('span', {
                  class: 'tiny faint truncate',
                  text: [where ? `in ${where}` : '', eyes ? `${eyes} watching` : ''].filter(Boolean).join(' · '),
                })
              : null,
          ]),
          h('span', { class: 'share-live', text: 'Live' }),
        ],
      )
      item.dataset.share = one.you ? 'self' : 'peer'
      rows.push({ key: one.id, el: item })
    }
    keyed(this.shareList, rows)
  }

  private renderStreams(): void {
    const peers = this.peersById()
    const live = this.liveHere(peers)
    this.renderShareList(live, peers)
    const rows: KeyedRow[] = []
    this.streamBar.classList.toggle('hidden', live.length === 0)

    for (const [id, entry] of this.watched) {
      if (id !== this.selfId) {
        const whose = live.find((l) => l.id === id)?.name ?? 'a shared screen'
        entry.tag.dataset.who = whose
        if (!entry.tag.textContent?.startsWith(whose)) entry.tag.textContent = whose
      }
    }
    if (live.length === 0) {
      keyed(this.streamBar, rows)
      return
    }

    rows.push({ key: ':live', el: h('span', { class: 'eyebrow', text: 'Live' }) })
    for (const one of live) {
      const label = one.you
        ? this.watchers.size > 0
          ? `Your screen · ${this.watchers.size} watching`
          : 'Your screen'
        : one.name
      const eyes = this.watcherNames(one.id, peers)
      const tab = h(
        'button',
        {
          class: `stream-tab${this.watched.has(one.id) ? ' on' : ''}`,
          title: (one.you ? 'Show your own screen' : `Watch ${one.name}`) + (eyes.length ? `. Watching: ${eyes.join(', ')}` : ''),
          on: { click: () => this.watch(one.id) },
        },
        [
          avatarOf(one.key || one.id, one.you ? (this.chat?.displayName ?? '') : one.name, this.chat?.avatarOf(one.key) ?? '', 18),
          h('span', { class: 'truncate', text: label }),
          h('span', { class: 'live-dot', title: 'Live' }),
        ],
      )
      tab.dataset.watch = one.you ? 'self' : 'peer'
      rows.push({ key: one.id, el: tab })
    }

    if (this.watched.size > 0) {
      rows.push({
        key: ':close',
        el: h('button', {
          class: 'stream-tab quiet',
          text: 'Close',
          title: 'Stop watching. Escape does the same.',
          on: {
            click: () => {
              this.stopWatching()
              this.draw()
            },
          },
        }),
      })
    }
    keyed(this.streamBar, rows)
  }

  private stopWatching(): void {
    const was = this.watchingAnyone()
    for (const id of [...this.watched.keys()]) this.dropTile(id)
    if (was) this.announceMe()
  }

  private showOwnPreview(): void {
    const held = this.watched.get(this.selfId)
    if (held) held.surface.setStream(this.outStream)
    else this.watch(this.selfId)
  }

  /** budgetKbps defaults to the upload budget. Number.MAX_SAFE_INTEGER asks what the picture would use with no limit. */
  private plan(
    watchers: number,
    budgetKbps = this.settings.budgetAuto ? this.uplink.estimateKbps : this.settings.budgetKbps,
  ): QualityPlan {
    const s = this.capture?.video.getSettings()
    return planFor({
      mode: this.settings.mode,
      budgetKbps,
      viewerCount: Math.max(1, watchers),
      width: s?.width ?? 1920,
      height: s?.height ?? 1080,
      fps: this.settings.fps,
      bitrateScale: this.settings.bitrateScale,
      mostRows: this.chat?.log.screenRows() ?? 0,
    })
  }

  private async tick(): Promise<void> {
    if (this.tickBusy) return
    this.tickBusy = true
    try {
      await this.sampleStreams()
    } finally {
      this.tickBusy = false
    }
  }

  private async sampleStreams(): Promise<void> {
    const peers = [...this.watchers.values()]
    if (peers.length) {
      await Promise.all(peers.map((p) => p.sample()))
      const live = peers.filter((p) => p.state === 'connected' && p.stats.kbps > 0)
      const ideal = this.plan(1, Number.MAX_SAFE_INTEGER).maxBitrateKbps
      if (live.length) {
        // The viewer who loses least speaks for the upload: a full upload loses on every path,
        // and one viewer on bad wifi must not lower the picture for all the others.
        const least = live.reduce((a, b) => (b.stats.lossPct < a.stats.lossPct ? b : a)).stats
        this.uplink.observe({
          demandKbps: ideal * live.length,
          sendingKbps: live.reduce((n, p) => n + p.stats.kbps + p.stats.audioKbps, 0),
          availableKbps: live.reduce((n, p) => n + p.stats.availableOutKbps, 0),
          lossPct: least.lossPct,
          packets: least.packets,
        })
      }
      const plan = this.plan(peers.length)
      await Promise.all(peers.map((peer) => peer.setPlan(plan)))
      // Made smaller on purpose, as the plan does below this, to fit the budget.
      this.judgeViewers(peers, plan.maxBitrateKbps < ideal * 0.55)
    }
    this.showOwnStats(peers)
    // Each stream's stats at once, not one after the other.
    await Promise.all(
      [...this.watched].map(async ([id, entry]) => {
        if (id === this.selfId || !entry.peer) return
        const s = await entry.peer.sample()
        this.showStreamHealth(entry, entry.peer, s)
        const size = s.height ? ` · ${s.height}p` : ''
        entry.tag.textContent = `${entry.tag.dataset.who ?? ''}${size}`
        entry.tile.title = `${s.width}x${s.height}, ${s.fps} fps, ${fmtKbps(s.kbps)}${s.codec ? `, ${s.codec}` : ''}`
      }),
    )
  }

  /**
   * Why each viewer gets less than the full picture. Each viewer hears its own reason when it
   * changes, and again now and then while there is one, in case a message went missing.
   */
  private judgeViewers(peers: HostPeer[], squeezed: boolean): void {
    const now = Date.now()
    const settled = peers.filter((p) => p.connectedAt > 0 && now - p.connectedAt >= HEALTH_SETTLE_MS)
    const all = settled.map((p) => p.stats)
    for (const peer of settled) {
      const changed = peer.health.push(sentIssue(peer.stats, all, squeezed))
      if (!changed && (peer.health.shown === null || now - peer.toldAt < QUALITY_TELL_MS)) continue
      peer.toldAt = now
      void this.bus?.send({ type: 'squality', to: peer.id, data: { issue: peer.health.shown } })
    }
  }

  /** The note on a stream you watch: what its sharer says, or what this page sees for itself. */
  private showStreamHealth(entry: StageTile, peer: ViewerPeer, s: StatsSnapshot): void {
    const settled = peer.connectedAt > 0 && Date.now() - peer.connectedAt >= HEALTH_SETTLE_MS
    entry.health.push(peer.state === 'disconnected' ? 'stalled' : settled ? receivedIssue(s) : null)
    const own = entry.health.shown
    // The sharer says a reason again while it lasts, so a quiet one has passed, even if the all clear went missing.
    if (entry.told && Date.now() - entry.toldAt > QUALITY_TELL_MS * 2.5) entry.told = null
    // Nothing at all coming is news the sharer cannot give. Otherwise the sharer knows more.
    const issue = own === 'stalled' ? own : (entry.told ?? own)
    entry.surface.setNotice(viewerNotice(issue, entry.tag.dataset.who || 'The sharer'))
  }

  /** Your own screen's tag: what the others get of it, as the encoder sends it, and what was captured. */
  private showOwnStats(peers: HostPeer[]): void {
    const entry = this.watched.get(this.selfId)
    if (!entry) return
    const s = this.capture?.video.getSettings()
    const captured = s?.width && s.height ? `Captured at ${s.width}x${s.height}` : ''
    const live = peers.filter((p) => p.state === 'connected' && p.stats.height > 0)
    const names = this.peersById()
    const viewers = peers
      .filter((p) => p.state === 'connected')
      .map((p) => {
        const who = names.get(p.id)
        return { name: who ? who.name || shortKey(who.key || p.id) : shortKey(p.id), issue: p.health.shown }
      })
    entry.surface.setNotice(sharerNotice(viewers))
    if (live.length === 0) {
      entry.tag.textContent = s?.height ? `You · ${Math.min(s.height, s.width ?? s.height)}p` : 'You'
      entry.tile.title = [captured, 'Nobody is watching yet, so nothing is sent.'].filter(Boolean).join('. ')
      return
    }
    const best = live.reduce((a, b) => (b.stats.height > a.stats.height ? b : a)).stats
    const total = live.reduce((n, p) => n + p.stats.kbps, 0)
    entry.tag.textContent = `You · ${Math.min(best.width, best.height)}p · ${best.fps} fps · ${fmtKbps(total)}`
    const each = live.map((p) => `${p.stats.width}x${p.stats.height}, ${p.stats.fps} fps, ${fmtKbps(p.stats.kbps)}`)
    entry.tile.title = [
      `Sending to ${live.length} ${live.length === 1 ? 'viewer' : 'viewers'}${best.codec ? `, ${best.codec}` : ''}`,
      ...each,
      captured,
    ]
      .filter(Boolean)
      .join('\n')
  }

  private qualityMenu(): HTMLElement {
    const pick = h('select', { class: 'share-quality', ariaLabel: 'Stream quality', title: 'What you are sharing' })
    for (const preset of PRESETS) {
      const option = h('option', { value: preset.id, text: preset.name })
      if (this.settings.presetId === preset.id) option.selected = true
      pick.append(option)
    }
    pick.addEventListener('change', () => void this.applyPreset(pick.value as PresetId))
    return pick
  }

  private async applyPreset(id: PresetId): Promise<void> {
    const preset = presetById(id)
    if (!preset) return
    this.settings = {
      ...this.settings,
      presetId: preset.id,
      mode: preset.mode,
      maxHeight: preset.maxHeight,
      fps: preset.fps,
      bitrateScale: preset.bitrateScale,
    }
    saveSettings(this.settings)
    for (const peer of this.watchers.values()) {
      peer.setMode(preset.mode, this.settings.codec as CodecChoice, this.gpu.hardware)
    }
    await this.applyConstraints()
  }

  private async applyConstraints(): Promise<void> {
    const track = this.capture?.video
    if (!track) return
    // Never past 1080p. The encoder makes it smaller too, if the browser does not here.
    const most = capHeight(this.settings.maxHeight)
    const constraints: MediaTrackConstraints = {
      frameRate: { ideal: this.settings.fps, max: this.settings.fps },
      height: { max: most },
      width: { max: Math.round((most * 16) / 9) },
    }
    await track.applyConstraints(constraints).catch(() => undefined)
  }
}
