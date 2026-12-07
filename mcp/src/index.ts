import { McpServer } from '@modelcontextprotocol/sdk/server/mcp.js'
import { StdioServerTransport } from '@modelcontextprotocol/sdk/server/stdio.js'
import { z } from 'zod'
import { serverUrl } from '../../src/backend'
import { formatSecret, parseLink } from '../../src/room'
import { cleanName } from '../../src/chat'
import { cleanChannel, DEFAULT_CHANNEL, type LogEvent, type Message } from '../../src/store/log'
import { BotSpace } from './space'
import { HOME, loadSpaces, saveName, saveSpaces, startIdentity, type SpaceNote } from './state'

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
  if (m.poll) parts.push(`[poll: ${m.poll.question}]`)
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
    const head = `You are "${myName}" (key ${me.pubkey}). Kept in ${HOME}.`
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
    description: 'Send a message to a channel. Markdown works. Mention somebody with @Name. Give reply_to to answer a message.',
    inputSchema: {
      space: spaceArg,
      channel: z.string().optional().describe('The channel name, without #. Default: general'),
      text: z.string().min(1).describe('What to say'),
      reply_to: z.string().optional().describe('The id of the message this answers'),
      in_thread: z.boolean().optional().describe('With reply_to: put the answer in that message\'s thread'),
    },
  },
  tool(
    async ({ space: ref, channel: raw, text, reply_to, in_thread }: { space?: string; channel?: string; text: string; reply_to?: string; in_thread?: boolean }) => {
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
      if (info?.mediaOnly && !(replyTo && in_thread)) throw new Error(`#${channel} takes only pictures and files. Words go in a thread: use reply_to and in_thread.`)
      const event = await writeIn<LogEvent>(space, (chat) => chat.say(text, channel, replyTo, in_thread === true))
      return say(`Sent to #${channel} as [${short(event.id)}].`)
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
    description: 'Send a direct message to one person in a space. Only they and the bot can read it.',
    inputSchema: { space: spaceArg, to: z.string().describe('Their name, or their key from list_members'), text: z.string().min(1) },
  },
  tool(async ({ space: ref, to, text }: { space?: string; to: string; text: string }) => {
    const space = await findSpace(ref)
    const person = findPerson(space, to)
    const event = await writeIn<LogEvent>(space, (chat) => chat.sayDirect(person.key, text))
    return say(`Sent a direct message to ${person.name || person.key.slice(0, 8)} as [${short(event.id)}].`)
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
