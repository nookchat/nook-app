import { spawn, spawnSync } from 'node:child_process'
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { check, finish, HOME, launch, makeSpace, poll, stoppedEarly, wait } from './harness.mjs'
import { startServer } from './pg.mjs'
import { Client } from '../mcp/node_modules/@modelcontextprotocol/sdk/dist/esm/client/index.js'
import { StdioClientTransport } from '../mcp/node_modules/@modelcontextprotocol/sdk/dist/esm/client/stdio.js'

// The Nook MCP server: Claude as a member of a space, with its own key. It joins by an invite,
// reads what people wrote, and what it writes shows for them under its own name.

const PORT = 8871
const PAGE_PORT = 5193
const APP_URL = `http://localhost:${PAGE_PORT}/`
const root = new URL('..', import.meta.url).pathname

const built = spawnSync(process.execPath, [path.join(root, 'mcp/build.mjs')], { encoding: 'utf8' })
if (built.status !== 0) throw new Error(`the MCP server did not build: ${built.stderr}`)

const server = await startServer(PORT)
const vite = spawn('npx', ['vite', '--port', String(PAGE_PORT), '--strictPort'], {
  env: { ...process.env, VITE_NOOK_SERVER: server.url },
  stdio: ['ignore', 'pipe', 'pipe'],
  detached: true,
})
await new Promise((ready, fail) => {
  const late = setTimeout(() => fail(new Error('Vite did not start')), 30_000)
  vite.stdout.on('data', (b) => {
    if (!/ready in/.test(String(b))) return
    clearTimeout(late)
    ready()
  })
})

const home = mkdtempSync(path.join(tmpdir(), 'nook-mcp-'))
const browser = await launch()
const BOX = '[aria-label="Write a message"]'
let bot = null

async function startBot(owner = '') {
  const client = new Client({ name: 'nook-test', version: '1' })
  await client.connect(
    new StdioClientTransport({
      command: process.execPath,
      args: [path.join(root, 'mcp/dist/nook-mcp.mjs')],
      env: { ...process.env, NOOK_MCP_HOME: home, NOOK_SERVER: server.url, NOOK_OWNER: owner },
      stderr: 'inherit',
    }),
  )
  return client
}

/** Calls a tool, and gives its words, or throws its error. */
async function use(name, args = {}) {
  const out = await bot.callTool({ name, arguments: args })
  const text = out.content.map((c) => c.text).join('\n')
  if (out.isError) throw new Error(`${name}: ${text}`)
  return text
}

const lines = (page, text) => page.locator(`.chat-line:has-text("${text}")`).count()

try {
  const alice = await (await browser.newContext({ viewport: { width: 1280, height: 860 } })).newPage()
  await alice.goto(APP_URL)
  await alice.evaluate(() => localStorage.setItem('nook.name.v1', 'Alice'))
  await alice.reload()
  await alice.waitForSelector(HOME)
  await makeSpace(alice, 'Bot test')
  await alice.waitForSelector(BOX)
  await alice.click(BOX)
  await alice.keyboard.type('hello bot, are you there?')
  await alice.keyboard.press('Enter')
  await wait(1200)

  await alice.click('.space-title-button')
  await alice.click('.menu-item:has-text("Invite")')
  const code = alice.locator('.share-code')
  await code.waitFor()
  const invite = await code.getAttribute('data-link')
  await alice.keyboard.press('Escape')

  bot = await startBot()
  const tools = (await bot.listTools()).tools.map((t) => t.name)
  check('the server offers the tools', ['join_space', 'read_messages', 'send_message', 'react', 'send_dm'].every((t) => tools.includes(t)), tools.join(', '))

  const bad = await bot.callTool({ name: 'join_space', arguments: { invite: 'not a link' } })
  check('a bad invite is a plain error', bad.isError === true && /not a Nook invite/.test(bad.content[0].text))
  // A code nobody wrote under: the bot must not write first, or it would make an empty space.
  const empty = await bot.callTool({ name: 'join_space', arguments: { invite: 'ABCD-EFGH-JKMN' } })
  check('an unknown code joins nothing', empty.isError === true && /Found nothing/.test(empty.content[0].text), empty.content[0].text)

  const joined = await use('join_space', { invite })
  check('the bot joins by the invite', /Joined "Bot test" as Claude/.test(joined), joined)

  const channels = await use('list_channels')
  check('it lists the channels', channels.includes('#general'), channels)

  const read = await use('read_messages', { channel: 'general' })
  check('it reads what Alice wrote, under her name', /Alice: hello bot, are you there\?/.test(read), read)

  const sent = await use('send_message', { channel: 'general', text: 'Hi Alice, Claude here 👋' })
  const sentId = sent.match(/\[([0-9a-f]+)\]/)?.[1]
  check('it sends, and gives the message id', !!sentId, sent)
  check(
    'Alice sees the message under the bot\'s name',
    await poll(async () => (await lines(alice, 'Claude here')) === 1, 15_000),
  )
  check('with the name Claude', await poll(async () => (await alice.locator('.chat-name:has-text("Claude")').count()) > 0, 5000))
  check('and a robot beside it, as an AI agent', (await alice.locator('.chat-row:has-text("Claude here") .bot-mark[aria-label="AI agent"]').count()) === 1)
  const botRow = alice.locator('.rail-person:has-text("Claude")')
  check('the people list has it under Bots, with a robot on its face', await poll(async () => (await botRow.locator('.bot-badge').count()) === 1, 10_000))
  const heads = await alice.locator('.rail-head').allTextContents()
  check('and Bots is the last section', heads.at(-1)?.startsWith('Bots'), heads.join(' | '))
  await botRow.click()
  const notYours = await alice.locator('.profile-card').textContent()
  check('its profile says AI agent, and offers no picture to a stranger', notYours.includes('AI agent') && !notYours.includes('Change picture'), notYours)
  await alice.keyboard.press('Escape')

  const aliceId = read.match(/\[([0-9a-f]+)\][^\n]*Alice: hello bot/)?.[1]
  await use('react', { message_id: aliceId, emoji: '👍' })
  check(
    'a reaction from the bot shows on Alice\'s message',
    await poll(async () => (await alice.locator('.chat-row:has-text("hello bot") .chat-react:has-text("👍")').count()) > 0, 15_000),
  )

  await alice.click(BOX)
  await alice.keyboard.type('@Claude what is 2 + 2?')
  await alice.keyboard.press('Enter')
  check(
    'the bot reads a new message that names it',
    await poll(async () => /Alice: @Claude what is 2 \+ 2\?/.test(await use('read_messages', { limit: 5 })), 15_000),
  )

  await use('edit_message', { message_id: sentId, text: 'Hi Alice, Claude here. It is 4.' })
  check('an edit shows for Alice', await poll(async () => (await lines(alice, 'It is 4.')) === 1, 15_000))

  const members = await use('list_members')
  check('it lists the people, the bot among them', members.includes('Alice') && members.includes('Claude (the bot)'), members)

  const dm = await use('send_dm', { to: 'Alice', text: 'a word just for you' })
  check('it sends a direct message', /Sent a direct message to Alice/.test(dm), dm)
  const dms = await use('read_dms', { with: 'Alice' })
  check('and reads it back, opened', dms.includes('a word just for you'), dms)

  const other = await use('send_message', { text: 'this one goes away' })
  const otherId = other.match(/\[([0-9a-f]+)\]/)?.[1]
  await poll(async () => (await lines(alice, 'this one goes away')) === 1, 15_000)
  await use('delete_message', { message_id: otherId })
  check('a message the bot deletes goes for Alice', await poll(async () => (await lines(alice, 'this one goes away')) === 0, 15_000))

  // Files: the bot seals one, Alice sees it, and the bot opens it again from the server.
  const sample = path.join(home, 'notes.txt')
  const sampleText = 'a file from Claude\n'.repeat(20000)
  writeFileSync(sample, sampleText)
  const withFile = await use('send_message', { text: 'here is a file', files: [sample] })
  const fileId = withFile.match(/\[([0-9a-f]+)\]/)?.[1]
  check('it sends a message with a file', /with 1 file/.test(withFile), withFile)
  check('Alice sees the file', await poll(async () => (await alice.locator('.chat-row:has-text("here is a file") :text("notes.txt")').count()) > 0, 15_000))
  const saved = await use('download_files', { message_id: fileId, folder: path.join(home, 'out') })
  const savedPath = saved.match(/- (.+)/)?.[1]
  check('it opens the file again, the same bytes', !!savedPath && readFileSync(savedPath, 'utf8') === sampleText, saved)

  // Notes.
  const made = await use('write_note', { title: 'Plan', text: '# Plan\n\n- one' })
  check('it makes a note', /Made the note "Plan"/.test(made), made)
  await use('write_note', { note: 'Plan', text: '- two', append: true })
  const note = await use('read_note', { note: 'Plan' })
  check('it adds to the note and reads it back', note.includes('- one') && note.includes('- two'), note)
  check('the note is in the list', (await use('list_notes')).includes('Plan'))

  // Polls.
  const pollAsked = await use('create_poll', { question: 'Tea or coffee?', options: ['Tea', 'Coffee'] })
  const pollId = pollAsked.match(/\[([0-9a-f]+)\]/)?.[1]
  const voted = await use('vote', { message_id: pollId, option: 2 })
  check('it asks a poll and votes in it', /2\. Coffee: 1 \(the bot\)/.test(voted), voted)

  // Markdown in chat: a heading and a named link.
  await use('send_message', { text: '## Big words\nsee [the site](https://example.com) **with _both_**' })
  check('a heading shows as a heading', await poll(async () => (await alice.locator('.chat-heading.h2:has-text("Big words")').count()) === 1, 15_000))
  check('a named link shows its words', (await alice.locator('a[href^="https://example.com"]:has-text("the site")').count()) === 1)
  check('styles go inside styles', (await alice.locator('strong em:has-text("both")').count()) === 1)

  const notMine = await bot.callTool({ name: 'edit_message', arguments: { message_id: aliceId, text: 'changed' } })
  check('it cannot edit what somebody else wrote', notMine.isError === true)

  // A new start keeps the key, the name and the space. This one knows its owner: Alice.
  const aliceKey = await alice.evaluate(async () => (await import('/src/store/identity.ts')).loadIdentity().pubkey)
  await bot.close()
  bot = await startBot(aliceKey)
  const spaces = await use('list_spaces')
  check('after a restart it is still in the space', spaces.includes('Bot test'), spaces)
  const again = await use('read_messages', { limit: 10 })
  check('and still reads it, its own messages too', again.includes('Claude: Hi Alice, Claude here. It is 4. (edited)'), again)
  await use('send_message', { text: 'back after a restart' })
  check('and still writes as the same member', await poll(async () => (await lines(alice, 'back after a restart')) === 1, 15_000))
  const names = await alice.locator('.rail-list .person-name, .rail-list .truncate').allTextContents().catch(() => [])
  check('the people list has one Claude, not two', names.filter((n) => n.trim().startsWith('Claude')).length <= 1, names.join(', '))

  // A space with a password: the link says so, and the bot asks for it.
  const bea = await (await browser.newContext({ viewport: { width: 1280, height: 860 } })).newPage()
  await bea.goto(APP_URL)
  await bea.waitForSelector(HOME)
  await makeSpace(bea, 'Locked room', { password: 'hunter22' })
  await bea.waitForSelector(BOX)
  await wait(1000)
  await bea.click('.space-title-button')
  await bea.click('.menu-item:has-text("Invite")')
  await bea.locator('.share-code').waitFor()
  const lockedInvite = await bea.locator('.share-code').getAttribute('data-link')
  await bea.keyboard.press('Escape')
  const asked = await bot.callTool({ name: 'join_space', arguments: { invite: lockedInvite } })
  check('a space with a password asks for it', asked.isError === true && /password/.test(asked.content[0].text), asked.content[0].text)
  const wrong = await bot.callTool({ name: 'join_space', arguments: { invite: lockedInvite, password: 'nope' } })
  check('a wrong password joins nothing', wrong.isError === true && /Found nothing/.test(wrong.content[0].text))
  const right = await use('join_space', { invite: lockedInvite, password: 'hunter22' })
  check('the right one joins', /Joined "Locked room"/.test(right), right)
  const two = await use('list_spaces')
  check('the bot is in both spaces now', two.includes('Bot test') && two.includes('Locked room'), two)
  const unnamed = await bot.callTool({ name: 'read_messages', arguments: {} })
  check('with two spaces, a call must name one', unnamed.isError === true && /Name the space/.test(unnamed.content[0].text))
  await use('send_message', { space: 'Locked room', text: 'inside the locked room' })
  check('it writes in the one it names', await poll(async () => (await lines(bea, 'inside the locked room')) === 1, 15_000))

  // The restart told the space whose bot it is: Alice may give it a picture.
  const yours = await poll(async () => {
    await botRow.click()
    const text = await alice.locator('.profile-card').textContent().catch(() => '')
    if (text.includes('Your AI agent')) return true
    await alice.keyboard.press('Escape')
    return false
  }, 15_000)
  check('after a start with its owner, Alice sees it is hers', yours)
  const chooser = alice.waitForEvent('filechooser')
  await alice.click('.profile-card button:has-text("Change picture")')
  const red = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==', 'base64')
  await (await chooser).setFiles({ name: 'face.png', mimeType: 'image/png', buffer: red })
  check('the picture shows on its row', await poll(async () => (await botRow.locator('.avatar img').count()) === 1, 10_000))
  await use('set_name', { name: 'Claudia' })
  const renamed = alice.locator('.rail-person:has-text("Claudia")')
  check('a new name from the bot keeps the picture Alice chose', await poll(async () => (await renamed.locator('.avatar img').count()) === 1, 15_000))
  await renamed.click()
  await wait(300)
  await alice.screenshot({ path: new URL('../test-output/mcp-bot.png', import.meta.url).pathname })
  await alice.keyboard.press('Escape')
  // Alice renames her bot in Nook: everybody sees the new name, and the bot takes it as its own.
  await renamed.click()
  await alice.click('.profile-card button:has-text("Rename")')
  await alice.fill('.ask-input', 'Jarvis')
  await alice.click('.modal button:text-is("Rename")')
  check('Alice renames her bot from its profile', await poll(async () => (await alice.locator('.rail-person:has-text("Jarvis")').count()) === 1, 10_000))
  check('and its old messages take the new name', await poll(async () => (await alice.locator('.chat-name:text-is("Jarvis")').count()) > 0, 10_000))
  const known = await poll(async () => (await use('list_spaces', {})).includes('You are "Jarvis"') || (await use('read_messages', { space: 'Bot test', limit: 1 }), false), 15_000)
  check('the bot takes the name its owner gave it', known)
  await use('send_message', { space: 'Bot test', text: 'still Jarvis' })
  await wait(1500)
  check('and does not write its old name back', (await alice.locator('.rail-person:has-text("Jarvis")').count()) === 1)

  // In Bea's space the bot says it is Alice's: a picture from Bea counts for nothing.
  const stranger = await bea.evaluate(async (png) => {
    const { spaces } = await import('/src/space/registry.ts')
    const chat = spaces.all()[0].chat
    const bot = [...chat.log.bots().keys()][0]
    if (!bot) return 'no bot'
    await chat.setBotPicture(bot, `data:image/png;base64,${png}`)
    return chat.log.avatars().has(bot) ? 'taken' : 'ignored'
  }, red.toString('base64'))
  check('somebody it does not belong to cannot change its picture', stranger === 'ignored', stranger)
} catch (err) {
  stoppedEarly(err)
} finally {
  await bot?.close().catch(() => null)
  await browser.close()
  try {
    process.kill(-vite.pid, 'SIGTERM')
  } catch {
    vite.kill()
  }
  server.child.kill()
  rmSync(home, { recursive: true, force: true })
}

finish()
