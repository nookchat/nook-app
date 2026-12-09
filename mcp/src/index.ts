import { McpServer } from '@modelcontextprotocol/sdk/server/mcp.js'
import { StdioServerTransport } from '@modelcontextprotocol/sdk/server/stdio.js'
import { z } from 'zod'
import { serverUrl } from '../../src/backend'
import { formatSecret, parseLink } from '../../src/room'
import { cleanName } from '../../src/chat'
import { cleanChannel, cleanFiles, DEFAULT_CHANNEL, MAX_FILES, type Attachment, type LogEvent, type Message, type NoteInfo } from '../../src/store/log'
import { downloadFile, uploadFiles } from './files'
import { BotSpace } from './space'
import { HOME, loadOwner, loadSpaces, saveName, saveSpaces, startIdentity, type SpaceNote } from './state'

const me = startIdentity()
let myName = me.name
const open = new Map<string, Promise<BotSpace>>()

type Reply = { content: { type: 'text'; text: string }[]; isError?: boolean }

const say = (text: string): Reply => ({ content: [{ type: 'text', text }] })
const fail = (text: string): Reply => ({ content: [{ type: 'text', text }], isError: true })

/** Runs a tool, and turns a thrown error into a plain answer Claude can act on. */
function tool<A>(work: (args: A) => Promise<Reply>): (args: A) => Promise<Reply> {
  return async (args) => {
    try {
      return await work(args)
    } catch (err) {
      return fail(err instanceof Error ? err.message : String(err))
    }
  }
}

const SHORT = 12
const short = (id: string): string => id.slice(0, SHORT)

function when(at: number): string {
  return new Date(at).toISOString().slice(0, 16).replace('T', ' ') + 'Z'
}

function spaceFor(note: SpaceNote): Promise<BotSpace> {
  let held = open.get(note.room)
  if (!held) {
    held = BotSpace.open(note)
    open.set(note.room, held)
    held.catch(() => open.delete(note.room))
  }
  return held
}

/**
 * The name a space knows the bot by, when it is not the one the bot keeps: its owner renamed it in
 * Nook. The bot takes that name, so it does not write its old one back.
 */
function adoptName(space: BotSpace): void {
  const known = space.chat.log.nameFromOwner(space.chat.me)
  if (!known || known === myName) return
  myName = known
  saveName(known)
}

/** A space the bot joined, by its name, its room id or its code. With one space, none needs naming. */
async function findSpace(ref?: string): Promise<BotSpace> {
  const notes = loadSpaces()
  if (notes.length === 0) throw new Error('The bot is in no space yet. Use join_space with an invite link first.')
  let note: SpaceNote | undefined
  const want = (ref ?? '').trim().toLowerCase()
  if (!want) {
    if (notes.length > 1) throw new Error(`Name the space: ${notes.map((n) => n.title || n.room).join(', ')}.`)
    note = notes[0]
  } else {
    note =
      notes.find((n) => n.room === want) ??
      notes.find((n) => n.title.toLowerCase() === want) ??
      notes.find((n) => formatSecret(n.secret).toLowerCase() === want || n.secret.toLowerCase() === want) ??
      notes.find((n) => n.title.toLowerCase().includes(want))
  }
  if (!note) throw new Error(`No space called "${ref}". The bot is in: ${notes.map((n) => n.title || n.room).join(', ')}.`)
  const space = await spaceFor(note)
  await space.sync()
  adoptName(space)
  // Keep the name fresh for the next look-up by name.
  const title = space.chat.spaceName()
  if (title && title !== note.title) saveSpaces(loadSpaces().map((n) => (n.room === note.room ? { ...n, title } : n)))
  return space
}

/** Writes, sends, and on a failure drops this copy of the space so the next call reads it fresh. */
async function writeIn<T>(space: BotSpace, work: Parameters<BotSpace['write']>[0]): Promise<T> {
  try {
    return (await space.write(work)) as T
  } catch (err) {
    open.delete(space.room.id)
    throw err
  }
}

function channelFor(space: BotSpace, raw?: string): string {
  const channel = cleanChannel(raw ?? '') || DEFAULT_CHANNEL
  const known = space.chat.channels()
  if (!known.includes(channel)) throw new Error(`No channel "${channel}" here. The channels are: ${known.join(', ')}.`)
  if (!space.chat.mayEnter(space.chat.me, channel)) throw new Error(`The bot may not see #${channel}: it is kept to some levels.`)
  return channel
}

/** A message or direct message, by its id or the start of its id. */
function findEvent(space: BotSpace, ref: string): LogEvent {
  const want = ref.trim().toLowerCase().replace(/^\[|\]$/g, '')
  if (want.length < 6) throw new Error('Give at least the first 6 characters of the message id.')
  const hits = space.chat.log.all().filter((e) => (e.kind === 'said' || e.kind === 'dm' || e.kind === 'poll') && e.id.startsWith(want))
  if (hits.length === 0) throw new Error(`No message with id ${ref}.`)
  if (hits.length > 1) throw new Error(`More than one message starts with ${ref}: give more of the id.`)
  return hits[0]
}

/** A person in the space, by name or key. */
function findPerson(space: BotSpace, ref: string): { key: string; name: string } {
  const want = ref.trim().replace(/^@/, '').toLowerCase()
  const names = space.chat.log.names()
  if (/^[0-9a-f]{64}$/.test(want)) return { key: want, name: names.get(want) ?? '' }
  const hits = [...names].filter(([key, name]) => key !== space.chat.me && name.toLowerCase() === want)
  if (hits.length === 1) return { key: hits[0][0], name: hits[0][1] }
  if (hits.length > 1) throw new Error(`More than one person is called ${ref}: use their key from list_members.`)
  throw new Error(`Nobody called ${ref} in this space.`)
}

function line(m: Message, names: Map<string, string>): string {
  const who = m.hook ? `${m.name || 'Webhook'} (webhook)` : names.get(m.author) || m.name || m.author.slice(0, 8)
  const parts = [`[${short(m.id)}] ${when(m.at)} ${who}:`]
  if (m.replyTo) parts.push(`(${m.inThread ? 'in thread of' : 'reply to'} [${short(m.replyTo)}])`)
  parts.push(m.emote ? `*${m.text}*` : m.text)
  if (m.poll) parts.push(`[poll: ${m.poll.question} | ${m.poll.options.map((o, i) => `${i + 1}. ${o} (${m.poll!.votes.get(i)?.size ?? 0})`).join(" | ")}]`)
  if (m.files?.length) parts.push(`[${m.files.length} file${m.files.length > 1 ? 's' : ''}: ${m.files.map((f) => f.name).join(', ')}]`)
  if (m.embeds?.length) parts.push(`[${m.embeds.length} embed${m.embeds.length > 1 ? 's' : ''}]`)
  if (m.edited) parts.push('(edited)')
  if (m.pinned) parts.push('(pinned)')
  if (m.replies) parts.push(`(${m.replies} in thread)`)
  const reactions = [...m.reactions].filter(([, who]) => who.size > 0)
  if (reactions.length) parts.push(`{${reactions.map(([emoji, who]) => `${emoji}×${who.size}`).join(' ')}}`)
  return parts.join(' ')
}

const server = new McpServer(
  { name: 'nook', version: '0.1.0' },
  {
    instructions:
      'Nook is a group chat app with spaces, channels and direct messages. This server makes Claude a member of ' +
      'Nook spaces with its own account. Join a space with an invite link, then read and write in its channels. ' +
      'Message ids are short hex strings shown in [brackets]. Mention somebody by writing @ and their name.',
  },
)

server.registerTool(
  'join_space',
  {
    description:
      'Join a Nook space with an invite link (https://nookchat.app/#XXXX-XXXX-XXXX@server) or its code. The bot says its name there once. Give the password if the space has one.',
    inputSchema: {
      invite: z.string().describe('The invite link, or the 12 character code'),
      password: z.string().optional().describe('The space password, only for a space that has one'),
    },
  },
  tool(async ({ invite, password }: { invite: string; password?: string }) => {
    const hash = invite.includes('#') ? invite.slice(invite.indexOf('#') + 1) : invite
    const info = parseLink(hash)
    if (!info) throw new Error('That is not a Nook invite link or code.')
    if (info.locked && !password) throw new Error('This space has a password. Ask for it, and call join_space again with it.')
    const server = info.server || serverUrl(process.env.NOOK_SERVER ?? '')
    if (!server) throw new Error('The invite names no server, and NOOK_SERVER is not set. Use a link with @server at its end.')
    const notes = loadSpaces()
    const note: SpaceNote = {
      secret: info.secret,
      password: password ?? '',
      pass: '',
      server,
      room: '',
      title: '',
      joinedAt: Date.now(),
    }
    const space = await BotSpace.open(note)
    note.room = space.room.id
    if (!(await space.exists())) {
      throw new Error(
        password
          ? 'Found nothing in that space. The password may be wrong, or the space is on another server.'
          : 'Found nothing in that space on that server. Check the link, and that it names the right server.',
      )
    }
    open.set(note.room, Promise.resolve(space))
    await space.sync()
    if (space.chat.log.authority().isKicked(space.chat.me)) throw new Error('The bot was removed from this space.')
    await space.introduce(myName)
    note.title = space.chat.spaceName()
    saveSpaces([...notes.filter((n) => n.room !== note.room), note])
    const channels = space.chat.channels().filter((c) => space.chat.mayEnter(space.chat.me, c))
    const waiting = space.waitingForKey()
      ? '\nThe space has a newer key than the bot holds. New messages show once a member is online and their app passes it on.'
      : ''
    return say(`Joined "${space.name}" as ${myName}. Channels: ${channels.map((c) => `#${c}`).join(', ')}.${waiting}`)
  }),
)

server.registerTool(
  'list_spaces',
  { description: 'List the Nook spaces the bot is in, and who the bot is.' },
  tool(async () => {
    const notes = loadSpaces()
    const owner = loadOwner()
    const head = `You are "${myName}" (key ${me.pubkey}), an AI agent${owner ? ` that belongs to ${owner.slice(0, 8)}` : ''}. Kept in ${HOME}.`
    if (notes.length === 0) return say(`${head}\nNo spaces yet. Use join_space with an invite link.`)
    const rows = notes.map((n) => `- ${n.title || '(no name yet)'}  room ${n.room}  on ${n.server}`)
    return say(`${head}\nSpaces:\n${rows.join('\n')}`)
  }),
)

server.registerTool(
  'leave_space',
  {
    description: 'Stop using a space: the bot forgets it. Nothing is written in the space.',
    inputSchema: { space: z.string().describe('The space name or room id') },
  },
  tool(async ({ space: ref }: { space: string }) => {
    const space = await findSpace(ref)
    saveSpaces(loadSpaces().filter((n) => n.room !== space.room.id))
    open.delete(space.room.id)
    return say(`The bot forgot "${space.name}".`)
  }),
)

const filesArg = z
  .array(z.string())
  .max(MAX_FILES)
  .optional()
  .describe(`Paths of files on this computer to attach, at most ${MAX_FILES}. Sealed end to end, as the app does.`)

/** Puts the files up, if any. Words or files: a message needs one of the two. */
async function attach(space: BotSpace, text: string | undefined, paths: string[] | undefined) {
  if (!text?.trim() && !paths?.length) throw new Error('Give text, files, or both.')
  return paths?.length ? uploadFiles(space.server, space.room.id, space.room.write, paths) : []
}

const filesNote = (n: number): string => (n ? ` with ${n} file${n > 1 ? 's' : ''}` : '')

const spaceArg = z.string().optional().describe('The space name or room id. Not needed when the bot is in one space.')

server.registerTool(
  'list_channels',
  { description: 'List the text channels of a space the bot can see, with their topics.', inputSchema: { space: spaceArg } },
  tool(async ({ space: ref }: { space?: string }) => {
    const space = await findSpace(ref)
    const rows = space.chat
      .channelInfo(false)
      .filter((c) => space.chat.mayEnter(space.chat.me, c.name))
      .map((c) => {
        const last = space.chat.highWater(c.name)
        const bits = [`#${c.name}`]
        if (c.label && c.label !== c.name) bits.push(`"${c.label}"`)
        if (c.topic) bits.push(`: ${c.topic}`)
        if (c.mediaOnly) bits.push('(pictures and files only)')
        if (last) bits.push(`(last message ${when(last)})`)
        return `- ${bits.join(' ')}`
      })
    return say(`Channels in "${space.name}":\n${rows.join('\n')}`)
  }),
)

server.registerTool(
  'read_messages',
  {
    description:
      'Read the newest messages in a channel, oldest first. Each line starts with the message id in [brackets], then the time (UTC), the author and the words.',
    inputSchema: {
      space: spaceArg,
      channel: z.string().optional().describe('The channel name, without #. Default: general'),
      limit: z.number().int().min(1).max(200).optional().describe('How many messages. Default 30'),
      before: z.string().optional().describe('A message id: read the messages before it, to go further back'),
    },
  },
  tool(async ({ space: ref, channel: raw, limit, before }: { space?: string; channel?: string; limit?: number; before?: string }) => {
    const space = await findSpace(ref)
    const channel = channelFor(space, raw)
    let list = space.chat.messages(channel).filter((m) => !m.retracted)
    if (before) {
      const target = findEvent(space, before)
      list = list.filter((m) => m.lamport < target.lamport || (m.lamport === target.lamport && m.id < target.id))
    }
    const shown = list.slice(-(limit ?? 30))
    const names = space.chat.log.names()
    if (shown.length === 0) return say(`No messages in #${channel}${before ? ' before that one' : ''}.`)
    const more = list.length > shown.length ? `\n(${list.length - shown.length} older; pass before=${short(shown[0].id)} to see them)` : ''
    const waiting = space.waitingForKey() ? '\n(The bot is waiting for the space\'s newest key: some new messages may be missing.)' : ''
    return say(`#${channel} in "${space.name}":\n${shown.map((m) => line(m, names)).join('\n')}${more}${waiting}`)
  }),
)

server.registerTool(
  'send_message',
  {
    description:
      'Send a message to a channel. Markdown works. Mention somebody with @Name. Give reply_to to answer a message. Give files to attach files from this computer.',
    inputSchema: {
      space: spaceArg,
      channel: z.string().optional().describe('The channel name, without #. Default: general'),
      text: z.string().optional().describe('What to say. May be left out when files are given'),
      files: filesArg,
      reply_to: z.string().optional().describe('The id of the message this answers'),
      in_thread: z.boolean().optional().describe('With reply_to: put the answer in that message\'s thread'),
    },
  },
  tool(
    async ({
      space: ref,
      channel: raw,
      text,
      files,
      reply_to,
      in_thread,
    }: { space?: string; channel?: string; text?: string; files?: string[]; reply_to?: string; in_thread?: boolean }) => {
      const space = await findSpace(ref)
      let channel = channelFor(space, raw)
      let replyTo: string | null = null
      if (reply_to) {
        const target = findEvent(space, reply_to)
        replyTo = target.id
        // An answer goes where the message is, whatever channel was named.
        channel = cleanChannel(String(target.body.channel ?? channel)) || channel
      }
      const info = space.chat.channelInfo(false).find((c) => c.name === channel)
      if (info?.mediaOnly && !(replyTo && in_thread) && !files?.length) {
        throw new Error(`#${channel} takes only pictures and files. Attach files, or put words in a thread with reply_to and in_thread.`)
      }
      const attached = await attach(space, text, files)
      const event = await writeIn<LogEvent>(space, (chat) => chat.say(text ?? '', channel, replyTo, in_thread === true, false, attached))
      return say(`Sent to #${channel}${filesNote(attached.length)} as [${short(event.id)}].`)
    },
  ),
)

server.registerTool(
  'react',
  {
    description: 'Add an emoji reaction to a message, or take the bot\'s reaction away.',
    inputSchema: {
      space: spaceArg,
      message_id: z.string().describe('The message id'),
      emoji: z.string().describe('One emoji, such as 👍'),
      on: z.boolean().optional().describe('false takes the reaction away. Default true'),
    },
  },
  tool(async ({ space: ref, message_id, emoji, on }: { space?: string; message_id: string; emoji: string; on?: boolean }) => {
    const space = await findSpace(ref)
    const target = findEvent(space, message_id)
    await writeIn(space, (chat) => chat.react(target.id, emoji, on !== false))
    return say(`${on === false ? 'Took away' : 'Reacted'} ${emoji} on [${short(target.id)}].`)
  }),
)

server.registerTool(
  'edit_message',
  {
    description: 'Change the words of a message the bot sent.',
    inputSchema: { space: spaceArg, message_id: z.string(), text: z.string().min(1) },
  },
  tool(async ({ space: ref, message_id, text }: { space?: string; message_id: string; text: string }) => {
    const space = await findSpace(ref)
    const target = findEvent(space, message_id)
    if (target.author !== space.chat.me || target.kind !== 'said') throw new Error('The bot can edit only its own messages.')
    await writeIn(space, (chat) => chat.edit(target.id, text))
    return say(`Edited [${short(target.id)}].`)
  }),
)

server.registerTool(
  'delete_message',
  {
    description: 'Delete a message the bot sent. Somebody else\'s only when the bot\'s level may delete messages.',
    inputSchema: { space: spaceArg, message_id: z.string() },
  },
  tool(async ({ space: ref, message_id }: { space?: string; message_id: string }) => {
    const space = await findSpace(ref)
    const target = findEvent(space, message_id)
    if (target.author !== space.chat.me && !space.chat.can('delete')) throw new Error('The bot may delete only its own messages here.')
    await writeIn(space, (chat) => chat.retract(target.id))
    return say(`Deleted [${short(target.id)}].`)
  }),
)

server.registerTool(
  'list_members',
  {
    description: 'List the people in a space with their level and when each last wrote anything. The bot cannot see who is online now.',
    inputSchema: { space: spaceArg },
  },
  tool(async ({ space: ref }: { space?: string }) => {
    const space = await findSpace(ref)
    const chat = space.chat
    const seen = chat.lastSeen()
    const auth = chat.authority()
    const rows = [...chat.log.names()]
      .filter(([key]) => !auth.isKicked(key))
      .sort((a, b) => (seen.get(b[0]) ?? 0) - (seen.get(a[0]) ?? 0))
      .map(([key, name]) => {
        const level = chat.levelOf(key)
        const bits = [`- ${name}${key === chat.me ? ' (the bot)' : ''}`, `level ${level.name}`]
        if (key === chat.founder) bits.push('owner')
        const last = seen.get(key)
        if (last) bits.push(`last wrote ${when(last)}`)
        bits.push(`key ${key}`)
        return bits.join(', ')
      })
    return say(`People in "${space.name}":\n${rows.join('\n')}`)
  }),
)

server.registerTool(
  'send_dm',
  {
    description: 'Send a direct message to one person in a space. Only they and the bot can read it. Markdown works. Give files to attach files from this computer.',
    inputSchema: {
      space: spaceArg,
      to: z.string().describe('Their name, or their key from list_members'),
      text: z.string().optional().describe('What to say. May be left out when files are given'),
      files: filesArg,
    },
  },
  tool(async ({ space: ref, to, text, files }: { space?: string; to: string; text?: string; files?: string[] }) => {
    const space = await findSpace(ref)
    const person = findPerson(space, to)
    const attached = await attach(space, text, files)
    const event = await writeIn<LogEvent>(space, (chat) => chat.sayDirect(person.key, text ?? '', attached))
    return say(`Sent a direct message to ${person.name || person.key.slice(0, 8)}${filesNote(attached.length)} as [${short(event.id)}].`)
  }),
)

server.registerTool(
  'read_dms',
  {
    description: 'Read direct messages with one person, or with no person given, list who has written to the bot directly.',
    inputSchema: {
      space: spaceArg,
      with: z.string().optional().describe('Their name or key'),
      limit: z.number().int().min(1).max(200).optional(),
    },
  },
  tool(async ({ space: ref, with: other, limit }: { space?: string; with?: string; limit?: number }) => {
    const space = await findSpace(ref)
    await space.chat.readDirect()
    if (!other) {
      const list = space.chat.directs()
      if (list.length === 0) return say('No direct messages yet.')
      return say(list.map((d) => `- ${d.name || d.key.slice(0, 8)}: last ${when(d.last)}`).join('\n'))
    }
    const person = findPerson(space, other)
    const list = space.chat.directWith(person.key).slice(-(limit ?? 30))
    if (list.length === 0) return say(`No direct messages with ${person.name || other}.`)
    const names = space.chat.log.names()
    return say(list.map((m) => line(m, names)).join('\n'))
  }),
)

/** A note the bot may see, by its id, the start of its id, or its title. */
function findNote(space: BotSpace, ref: string): NoteInfo {
  const want = ref.trim().toLowerCase()
  const notes = space.chat.notes()
  const hit =
    notes.find((n) => n.id === want) ??
    notes.find((n) => n.title.toLowerCase() === want) ??
    (want.length >= 4 ? notes.find((n) => n.id.startsWith(want)) : undefined) ??
    notes.find((n) => n.title.toLowerCase().includes(want))
  if (!hit) throw new Error(`No note "${ref}". The notes are: ${notes.map((n) => `${n.title} [${n.id}]`).join(', ') || 'none'}.`)
  return hit
}

/** The files a message or direct message carries. */
async function filesOf(space: BotSpace, event: LogEvent): Promise<Attachment[]> {
  if (event.kind === 'dm') {
    await space.chat.readDirect()
    return space.chat.directFiles(event.id)
  }
  return cleanFiles(event.body.files)
}

server.registerTool(
  'list_notes',
  {
    description: 'List the notes of a space the bot can see: shared pages written in Markdown.',
    inputSchema: { space: spaceArg },
  },
  tool(async ({ space: ref }: { space?: string }) => {
    const space = await findSpace(ref)
    const notes = space.chat.notes()
    if (notes.length === 0) return say(`No notes in "${space.name}".`)
    const names = space.chat.log.names()
    const rows = notes.map((n) => `- [${n.id}] ${n.title}  (last by ${names.get(n.by) || n.by.slice(0, 8)} ${when(n.at)}, ${n.text.length} characters)`)
    return say(`Notes in "${space.name}":\n${rows.join('\n')}`)
  }),
)

server.registerTool(
  'read_note',
  {
    description: 'Read a note, by its title or its id from list_notes. The text is Markdown.',
    inputSchema: { space: spaceArg, note: z.string().describe('The note title or id') },
  },
  tool(async ({ space: ref, note: which }: { space?: string; note: string }) => {
    const space = await findSpace(ref)
    const note = findNote(space, which)
    return say(`# ${note.title}  [${note.id}]\n\n${note.text || '(empty)'}`)
  }),
)

server.registerTool(
  'write_note',
  {
    description:
      'Make a new note, or change one. Without note, makes a new one. With note, changes its title or text: what is left out stays. The text is Markdown and replaces the whole note.',
    inputSchema: {
      space: spaceArg,
      note: z.string().optional().describe('The title or id of a note to change. Leave out to make a new note'),
      title: z.string().optional().describe('The title'),
      text: z.string().optional().describe('The whole text, in Markdown'),
      append: z.boolean().optional().describe('true adds text to the end of the note in place of replacing it'),
    },
  },
  tool(
    async ({ space: ref, note: which, title, text, append }: { space?: string; note?: string; title?: string; text?: string; append?: boolean }) => {
      const space = await findSpace(ref)
      if (!which) {
        const id = [...crypto.getRandomValues(new Uint8Array(8))].map((b) => b.toString(16).padStart(2, '0')).join('')
        await writeIn(space, (chat) => chat.saveNote(id, title?.trim() || 'Untitled', text ?? ''))
        return say(`Made the note "${title?.trim() || 'Untitled'}" [${id}].`)
      }
      const note = findNote(space, which)
      if (title === undefined && text === undefined) throw new Error('Give a title, text, or both.')
      const body = text !== undefined && append ? `${note.text.replace(/\s+$/, '')}${note.text.trim() ? '\n\n' : ''}${text}` : text
      // Written from this version: what somebody changes meanwhile is kept.
      await writeIn(space, (chat) => chat.saveNote(note.id, title, body, note.version))
      return say(`Saved the note "${title?.trim() || note.title}" [${note.id}].`)
    },
  ),
)

server.registerTool(
  'delete_note',
  {
    description: 'Delete a note.',
    inputSchema: { space: spaceArg, note: z.string().describe('The note title or id') },
  },
  tool(async ({ space: ref, note: which }: { space?: string; note: string }) => {
    const space = await findSpace(ref)
    const note = findNote(space, which)
    await writeIn(space, (chat) => chat.dropNote(note.id))
    return say(`Deleted the note "${note.title}".`)
  }),
)

server.registerTool(
  'list_threads',
  {
    description: 'List the threads in a channel, newest first. Read one with read_thread.',
    inputSchema: { space: spaceArg, channel: z.string().optional().describe('The channel name, without #. Default: every channel the bot can see') },
  },
  tool(async ({ space: ref, channel: raw }: { space?: string; channel?: string }) => {
    const space = await findSpace(ref)
    const channel = raw ? channelFor(space, raw) : null
    const list = space.chat
      .threads()
      .filter((t) => (channel ? t.root.channel === channel : space.chat.mayEnter(space.chat.me, t.root.channel)))
      .sort((a, b) => b.last - a.last)
      .slice(0, 50)
    if (list.length === 0) return say(`No threads${channel ? ` in #${channel}` : ''}.`)
    const names = space.chat.log.names()
    return say(list.map((t) => `#${t.root.channel} ${line(t.root, names)}, ${t.replies} replies, last ${when(t.last)}`).join('\n'))
  }),
)

server.registerTool(
  'read_thread',
  {
    description: 'Read a thread: the message it started from, then its replies, oldest first.',
    inputSchema: {
      space: spaceArg,
      message_id: z.string().describe('The id of the message the thread hangs from'),
      limit: z.number().int().min(1).max(200).optional().describe('How many replies, the newest. Default 50'),
    },
  },
  tool(async ({ space: ref, message_id, limit }: { space?: string; message_id: string; limit?: number }) => {
    const space = await findSpace(ref)
    const root = findEvent(space, message_id)
    const thread = space.chat.threadOf(root.id).filter((m) => !m.retracted)
    if (thread.length === 0) return say('That thread is empty.')
    const names = space.chat.log.names()
    const [first, ...replies] = thread[0]?.id === root.id ? thread : [null, ...thread]
    const shown = replies.slice(-(limit ?? 50))
    const head = first ? `${line(first, names)}\n---\n` : ''
    return say(`${head}${shown.map((m) => line(m!, names)).join('\n') || '(no replies yet)'}`)
  }),
)

server.registerTool(
  'create_poll',
  {
    description: 'Ask a poll in a channel, with 2 to 6 options.',
    inputSchema: {
      space: spaceArg,
      channel: z.string().optional().describe('The channel name, without #. Default: general'),
      question: z.string().min(1).max(200),
      options: z.array(z.string().min(1).max(80)).min(2).max(6),
    },
  },
  tool(async ({ space: ref, channel: raw, question, options }: { space?: string; channel?: string; question: string; options: string[] }) => {
    const space = await findSpace(ref)
    const channel = channelFor(space, raw)
    const event = await writeIn<LogEvent>(space, (chat) => chat.askPoll(question, options, channel))
    return say(`Asked the poll in #${channel} as [${short(event.id)}].`)
  }),
)

server.registerTool(
  'vote',
  {
    description: 'Vote in a poll, or see its votes. Options count from 1.',
    inputSchema: {
      space: spaceArg,
      message_id: z.string().describe('The poll id'),
      option: z.number().int().min(1).max(6).optional().describe('The option to vote for, from 1. Leave out to only see the votes'),
    },
  },
  tool(async ({ space: ref, message_id, option }: { space?: string; message_id: string; option?: number }) => {
    let space = await findSpace(ref)
    const target = findEvent(space, message_id)
    if (target.kind !== 'poll') throw new Error('That message is not a poll.')
    if (option !== undefined) {
      await writeIn(space, (chat) => chat.vote(target.id, option - 1))
      space = await findSpace(space.room.id)
    }
    const poll = space.chat.messages(String(target.body.channel ?? DEFAULT_CHANNEL)).find((m) => m.id === target.id)?.poll
    if (!poll) return say(option ? `Voted for option ${option}.` : 'Could not read that poll.')
    const rows = poll.options.map((o, i) => `${i + 1}. ${o}: ${poll.votes.get(i)?.size ?? 0}${poll.mine === i ? ' (the bot)' : ''}`)
    return say(`${option ? `Voted for option ${option}.\n` : ''}${poll.question}\n${rows.join('\n')}`)
  }),
)

server.registerTool(
  'pin_message',
  {
    description: 'Pin a message in its channel, or take the pin away. Needs a level that may pin.',
    inputSchema: { space: spaceArg, message_id: z.string(), on: z.boolean().optional().describe('false takes the pin away. Default true') },
  },
  tool(async ({ space: ref, message_id, on }: { space?: string; message_id: string; on?: boolean }) => {
    const space = await findSpace(ref)
    if (!space.chat.can('pin')) throw new Error('The bot\'s level may not pin messages here.')
    const target = findEvent(space, message_id)
    await writeIn(space, (chat) => chat.pin(target.id, on !== false))
    return say(`${on === false ? 'Took the pin from' : 'Pinned'} [${short(target.id)}].`)
  }),
)

server.registerTool(
  'list_pins',
  {
    description: 'List the pinned messages in a channel.',
    inputSchema: { space: spaceArg, channel: z.string().optional().describe('The channel name, without #. Default: general') },
  },
  tool(async ({ space: ref, channel: raw }: { space?: string; channel?: string }) => {
    const space = await findSpace(ref)
    const channel = channelFor(space, raw)
    const pinned = space.chat.messages(channel).filter((m) => m.pinned && !m.retracted)
    if (pinned.length === 0) return say(`Nothing is pinned in #${channel}.`)
    const names = space.chat.log.names()
    return say(pinned.map((m) => line(m, names)).join('\n'))
  }),
)

server.registerTool(
  'create_channel',
  {
    description: 'Make a text channel. Needs a level that may change channels.',
    inputSchema: { space: spaceArg, name: z.string().min(1).describe('The channel name'), topic: z.string().max(140).optional() },
  },
  tool(async ({ space: ref, name, topic }: { space?: string; name: string; topic?: string }) => {
    const space = await findSpace(ref)
    if (!space.chat.can('channels')) throw new Error('The bot\'s level may not make channels here.')
    const clean = cleanChannel(name)
    if (!clean) throw new Error('That channel name is empty.')
    if (space.chat.channels().includes(clean)) throw new Error(`#${clean} is there already.`)
    await writeIn(space, async (chat) => {
      await chat.makeChannel(clean)
      if (topic) await chat.setTopic(clean, topic)
    })
    return say(`Made #${clean}.`)
  }),
)

server.registerTool(
  'set_topic',
  {
    description: 'Change what a channel is for: the line under its name. Markdown works. Needs a level that may change channels.',
    inputSchema: { space: spaceArg, channel: z.string().describe('The channel name, without #'), topic: z.string().max(140) },
  },
  tool(async ({ space: ref, channel: raw, topic }: { space?: string; channel: string; topic: string }) => {
    const space = await findSpace(ref)
    if (!space.chat.can('channels')) throw new Error('The bot\'s level may not change channels here.')
    const channel = channelFor(space, raw)
    await writeIn(space, (chat) => chat.setTopic(channel, topic))
    return say(topic.trim() ? `Set the topic of #${channel}.` : `Took the topic from #${channel}.`)
  }),
)

server.registerTool(
  'download_files',
  {
    description: 'Save the files of a message or a direct message to a folder on this computer, and give their paths, to open them.',
    inputSchema: {
      space: spaceArg,
      message_id: z.string(),
      folder: z.string().optional().describe(`The folder to save in. Default: ${HOME}/downloads`),
    },
  },
  tool(async ({ space: ref, message_id, folder }: { space?: string; message_id: string; folder?: string }) => {
    const space = await findSpace(ref)
    const target = findEvent(space, message_id)
    const files = await filesOf(space, target)
    if (files.length === 0) throw new Error('That message has no files.')
    const saved: string[] = []
    for (const file of files) saved.push(await downloadFile(space.server, space.room.id, file, folder ?? `${HOME}/downloads`))
    return say(`Saved:\n${saved.map((p) => `- ${p}`).join('\n')}`)
  }),
)

server.registerTool(
  'set_name',
  {
    description: 'Change the name the bot shows in every space it is in.',
    inputSchema: { name: z.string().min(1).max(24) },
  },
  tool(async ({ name }: { name: string }) => {
    const clean = cleanName(name)
    if (!clean) throw new Error('That name is empty.')
    saveName(clean)
    myName = clean
    const done: string[] = []
    for (const note of loadSpaces()) {
      const space = await findSpace(note.room)
      await writeIn(space, (chat) => chat.announceName(clean))
      done.push(space.name)
    }
    return say(`The bot is now "${clean}"${done.length ? ` in ${done.join(', ')}` : ''}.`)
  }),
)

await server.connect(new StdioServerTransport())

// A bot set up before profiles said what it is says so now, once, in each space it is in.
void (async () => {
  for (const note of loadSpaces()) {
    try {
      const space = await findSpace(note.room)
      if (!space.chat.log.authority().isKicked(space.chat.me)) await writeIn(space, (chat) => chat.announceName(myName))
    } catch {
      // A space out of reach now is told on the next start.
    }
  }
})()
