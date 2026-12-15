import { createDecipheriv, createHash, randomBytes } from 'node:crypto'
import { createServer } from 'node:http'
import { request } from 'node:http'
import { connect } from 'node:net'
import { check, finish, poll, stoppedEarly, wait } from './harness.mjs'
import { startServer } from './pg.mjs'

// The server in Rust (server-rs) takes the place of the one in Node (server), so both must answer
// the same question the same way: status, headers and body. This asks both, side by side.
// It needs NOOK_SERVER_BIN, the Rust server's program.

const BIN = process.env.NOOK_SERVER_BIN
if (!BIN) {
  console.log('NOOK_SERVER_BIN is not set: there is no second server to compare')
  process.exit(0)
}

/** A site for link cards, and a push service. */
const png = Buffer.from('89504e470d0a1a0a', 'hex')
const pushed = []
const site = createServer((req, res) => {
  const url = new URL(req.url, 'http://x')
  if (url.pathname === '/page') {
    res.writeHead(200, { 'content-type': 'text/html; charset=utf-8' })
    res.write('<!doctype html><html><head><title>Plain</title><meta property="og:title" content="Steam &amp;quot;Deck&amp;quot; &#8211; &#x1F600;">')
    res.write(`<meta name='description' content='${'Long words. '.repeat(60)}'><meta property=og:image content=/pic.png>`)
    res.write('<meta property="og:image:width" content="1200"><meta property="og:image:height" content="630">')
    res.write('<meta name="theme-color" content="#1b2838"><link rel="apple-touch-icon" href="/a.png"><link rel="icon" sizes="32x32" href="b.png">')
    res.end('</head><body><meta property="og:site_name" content="too late"></body></html>')
  } else if (url.pathname === '/plain') {
    res.writeHead(200, { 'content-type': 'text/html' })
    res.end('<title>  Only\n a title </title>')
  } else if (url.pathname === '/hop') {
    res.writeHead(302, { location: '/page' })
    res.end()
  } else if (url.pathname === '/round') {
    res.writeHead(302, { location: '/round' })
    res.end()
  } else if (url.pathname.endsWith('.png')) {
    res.writeHead(200, { 'content-type': 'image/PNG; x=1', 'content-length': png.length })
    res.end(png)
  } else if (url.pathname.startsWith('/push')) {
    const parts = []
    req.on('data', (c) => parts.push(c))
    req.on('end', () => {
      pushed.push({ path: url.pathname, headers: req.headers, body: Buffer.concat(parts).toString('hex') })
      res.writeHead(Number(url.pathname.split('/')[2] ?? 201))
      res.end()
    })
  } else {
    res.writeHead(404, { 'content-type': 'text/plain' })
    res.end('no')
  }
})
await new Promise((ok) => site.listen(8909, ok))
const SITE = 'http://localhost:8909'

const SETTINGS = {
  NOOK_PREVIEW_LOCAL: '1',
  NOOK_PUSH_LOCAL: '1',
  NOOK_MAX_FILE_BYTES: String(64 * 1024),
  NOOK_MAX_ROOM_FILE_BYTES: String(150 * 1024),
  NOOK_RATE_BURST: '100000',
  NOOK_TURN_URLS: 'turn:turn.invalid:3478',
  NOOK_TURN_SECRET: 'secret',
}
async function both(port, env) {
  process.env.NOOK_SERVER_BIN = ''
  delete process.env.NOOK_SERVER_BIN
  const node = await startServer(port, env)
  process.env.NOOK_SERVER_BIN = BIN
  const rust = await startServer(port + 1, env)
  return [node, rust]
}

/** One request by hand: fetch hides some headers and will not send others. */
function ask(base, method, path, { headers = {}, body } = {}) {
  const { hostname, port } = new URL(base)
  return new Promise((done, fail) => {
    const req = request({ hostname, port, method, path, headers: { connection: 'close', ...headers } }, (res) => {
      const parts = []
      res.on('data', (c) => parts.push(c))
      res.on('end', () => done({ status: res.statusCode, headers: res.headers, body: Buffer.concat(parts) }))
      res.on('error', fail)
    })
    req.on('error', fail)
    req.end(body)
  })
}

const COMPARED = /^(access-control-.*|vary|content-.*|cache-control|x-content-type-options|accept-ranges|cross-origin-.*|location)$/
/** What an answer says, without what may differ: times, and what is made at random. */
function said(answer, loose = []) {
  const headers = Object.fromEntries(Object.entries(answer.headers).filter(([name]) => COMPARED.test(name)).sort())
  // An answer with no content says no length (RFC 9110 8.6); Node sends one all the same.
  if (answer.status === 204) delete headers['content-length']
  let body = answer.body.toString('latin1')
  try {
    body = JSON.parse(answer.body.toString('utf8'), (key, value) => (loose.includes(key) ? `<${typeof value}>` : value))
    if (loose.length) delete headers['content-length']
  } catch {
    /* not JSON */
  }
  // Half of a pair of letters on its own is kept by Node, and written as U+FFFD by Rust.
  return sorted({ status: answer.status, headers, body }).replace(/\\ud[89a-f][0-9a-f]{2}/g, '\ufffd')
}
const sorted = (value) =>
  JSON.stringify(value, (_, v) => (v && typeof v === 'object' && !Array.isArray(v) ? Object.fromEntries(Object.entries(v).sort()) : v))

let servers = await both(8905, SETTINGS)

async function same(name, method, path, options = {}) {
  const answers = []
  for (const server of servers) answers.push(await ask(server.url, method, path, options))
  const [a, b] = answers.map((answer) => said(answer, options.loose))
  check(name, a === b && (!options.status || answers[0].status === options.status), a === b ? `${answers[0].status}` : `\n  node ${a.slice(0, 900)}\n  rust ${b.slice(0, 900)}`)
  return answers
}

const V1 = '/api/v1'
const room = 'a1'.repeat(16)
const json = (value) => ({ body: JSON.stringify(value) })
const token = (name) => ({ 'x-nook-write': name })

try {
  await same('health', 'GET', `${V1}/health`, { status: 200 })
  await same('the description of the API', 'GET', `${V1}/openapi.json`, { status: 200 })
  await same('TURN credentials', 'GET', `${V1}/ice`, { status: 200, loose: ['username', 'credential'] })
  await same('a preflight', 'OPTIONS', `${V1}/spaces/${room}/events`, { status: 204, headers: { origin: 'https://a.test' } })
  for (const path of ['/', '/api', `${V1}`, `${V1}/nothing`, `${V1}/spaces/${room}`, `${V1}/spaces/${room}/other`, `${V1}/links`, '/%zz', '//x/y'])
    await same(`nothing at ${path}`, 'GET', path, { status: 404 })
  await same('a method that is not answered', 'DELETE', `${V1}/spaces/${room}/events`, { status: 404 })

  // Lines.
  const events = `${V1}/spaces/${room}/events`
  await same('a space nobody wrote to', 'GET', events, { status: 200 })
  await same('a space id that is not one', 'GET', `${V1}/spaces/XYZ/events`, { status: 400 })
  await same('a write with no token', 'POST', events, { status: 403, ...json(['x']) })
  await same('a first write', 'POST', events, { status: 200, headers: token('t'), ...json(['one', 'two', 'ünï😀', 'two', '', 5, null, 'x'.repeat(128 * 1024 + 1)]) })
  await same('a write under events', 'POST', events, { status: 200, headers: token('t'), ...json({ events: ['three', 'one'] }) })
  await same('the same write again', 'POST', events, { status: 200, headers: token('t'), ...json(['three']) })
  await same('another token', 'POST', events, { status: 403, headers: token('other'), ...json(['x']) })
  await same('a body that is not JSON', 'POST', events, { status: 400, headers: token('t'), body: '{"a"' })
  await same('a body that is not a list', 'POST', events, { status: 400, headers: token('t'), body: '{"events":5}' })
  await same('no body at all', 'POST', events, { status: 400, headers: token('t') })
  await same('everything in it', 'GET', events, { status: 200 })
  for (const query of ['after=1', 'from=2', 'after=1&limit=1', 'after=-5', 'after=abc', 'after=1.9', 'after=0x1', 'limit=99999', 'after=', 'after=999'])
    await same(`a page with ${query}`, 'GET', `${events}?${query}`, { status: 200 })

  // A room with more than a page of lines, and more than a page of bytes.
  const many = `${V1}/spaces/${'b2'.repeat(16)}/events`
  await same('1200 lines', 'POST', many, { status: 200, headers: token('t'), ...json(Array.from({ length: 1200 }, (_, i) => `line ${i}`)) })
  await same('stop at a page', 'GET', many, { status: 200 })
  const big = `${V1}/spaces/${'c3'.repeat(16)}/events`
  for (let part = 0; part < 3; part++)
    await same('big lines', 'POST', big, { status: 200, headers: token('t'), ...json(Array.from({ length: 20 }, (_, i) => `${part}.${i}.${'y'.repeat(100_000)}`)) })
  for (const after of [0, 1, 1245]) await same(`big lines after ${after} stop at so many bytes`, 'GET', `${big}?after=${after}`, { status: 200 })

  // Files.
  const files = `${V1}/spaces/${room}/files`
  const bytes = createHash('sha256').update('a file').digest()
  const file = Buffer.concat(Array.from({ length: 1000 }, () => bytes))
  const id = createHash('sha256').update(file).digest('hex')
  await same('a file with no token', 'POST', files, { status: 403, body: file })
  await same('a file', 'POST', files, { status: 200, headers: token('t'), body: file })
  await same('the same file again', 'POST', files, { status: 200, headers: token('t'), body: file })
  await same('a file of no known length', 'POST', files, { status: 200, headers: { ...token('t'), 'transfer-encoding': 'chunked' }, body: Buffer.from('chunked') })
  await same('an empty file', 'POST', files, { status: 400, headers: token('t') })
  await same('a file that is too big', 'POST', files, { status: 413, headers: { ...token('t'), 'transfer-encoding': 'chunked' }, body: Buffer.alloc(64 * 1024 + 1) })
  await same('the file back', 'GET', `${files}/${id}`, { status: 200 })
  for (const range of ['bytes=0-9', 'bytes=31990-', 'bytes=-5', 'bytes=0-999999', ' bytes=3-3 ', 'bytes=5-2', 'bytes=32000-', 'bytes=-0', 'bytes=0-1,4-5', 'lines=1-2'])
    await same(`a part of it: ${range}`, 'GET', `${files}/${id}`, { headers: { range } })
  await same('a file that is not there', 'GET', `${files}/${'0'.repeat(64)}`, { status: 404 })
  await same('a file id that is not one', 'GET', `${files}/../secrets`, {})
  await same('another', 'GET', `${files}/ABC`, { status: 400 })
  for (let n = 0; n < 3; n++) await same(`filling the space, ${n + 1}`, 'POST', files, { headers: token('t'), body: Buffer.alloc(50 * 1024, n + 1) })

  // An answer that comes before all of the question has: a browser must still see it.
  // By hand, and without reading until the end: what a browser does with a body it is still sending.
  const slowly = (base, declared) =>
    new Promise((done) => {
      const { hostname, port } = new URL(base)
      const socket = connect(Number(port), hostname)
      let heard = ''
      let sent = 0
      socket.on('data', (chunk) => (heard += chunk.toString('latin1')))
      socket.on('error', (err) => done(`${err.code} after ${sent} bytes`))
      socket.on('close', () => done(`closed after ${sent} bytes`))
      socket.on('connect', async () => {
        socket.write(`POST ${files} HTTP/1.1\r\nhost: x\r\nx-nook-write: t\r\ncontent-length: ${declared}\r\n\r\n`)
        while (sent < declared && !socket.destroyed) {
          const part = Math.min(declared / 20, declared - sent)
          socket.write(Buffer.alloc(part))
          sent += part
          await wait(20)
        }
        // The same connection answers the next question.
        socket.write(`GET ${V1}/health HTTP/1.1\r\nhost: x\r\n\r\n`)
        await poll(() => heard.includes('nook-server'), 3000, 20)
        const codes = [...heard.matchAll(/HTTP\/1\.1 (\d+)/g)].map((m) => m[1])
        done(`${codes.join(' then ')}, all ${sent} bytes taken`)
        socket.destroy()
      })
    })
  for (const [name, declared] of [['too big', 6_000_000], ['more than there is room for', 60_000]]) {
    const heard = [await slowly(servers[0].url, declared), await slowly(servers[1].url, declared)]
    check(`a file that is ${name} is refused without hanging up`, heard.every((h) => /^(413|507) then 200, all/.test(h)), heard.join(' | '))
  }

  // Records, vaults, links.
  const person = `${V1}/people/${'d4'.repeat(32)}`
  await same('a record that is not there', 'GET', person, { status: 200 })
  await same('a record with no token', 'PUT', person, { status: 403, ...json({ blob: 'x' }) })
  await same('a record', 'PUT', person, { status: 200, headers: token('p'), ...json({ blob: 'sealed' }) })
  await same('another token for it', 'POST', person, { status: 403, headers: token('q'), ...json({ blob: 'theft' }) })
  await same('a record that is not a string', 'PUT', person, { status: 413, headers: token('p'), ...json({ blob: 5 }) })
  await same('the record back', 'GET', person, { status: 200, loose: ['updated'] })
  await same('a person id that is not one', 'GET', `${V1}/people/x`, { status: 400 })
  const vault = `${V1}/vaults/${'e5'.repeat(16)}`
  await same('a vault that is not there', 'GET', vault, { status: 404 })
  await same('a vault with no token', 'PUT', vault, { status: 403, ...json({ blob: 'x' }) })
  await same('a vault', 'PUT', vault, { status: 200, headers: token('v'), ...json({ blob: 'sealed' }) })
  await same('a vault too big', 'PUT', vault, { status: 413, headers: token('v'), ...json({ blob: 'x'.repeat(64 * 1024 + 1) }) })
  await same('a vault by another', 'PUT', vault, { status: 403, headers: token('w'), ...json({ blob: 'theft' }) })
  await same('the vault back', 'GET', vault, { status: 200 })
  await same('a vault taken away by another', 'DELETE', vault, { status: 403, headers: token('w') })
  await same('a vault taken away', 'DELETE', vault, { status: 200, headers: token('v') })
  await same('and gone', 'GET', vault, { status: 404 })
  const link = `${V1}/links/${'f6'.repeat(16)}`
  await same('a link that is not there', 'GET', link, { status: 404 })
  await same('its state', 'GET', `${link}/state`, { status: 200 })
  await same('a link', 'PUT', link, { status: 200, loose: ['until'], ...json({ blob: 'sealed' }) })
  await same('a link twice', 'PUT', link, { status: 409, ...json({ blob: 'sealed' }) })
  await same('a link ended before it is opened', 'POST', `${link}/done`, { status: 404, ...json({ linked: true }) })
  await same('a link taken', 'GET', link, { status: 200 })
  await same('its state after', 'GET', `${link}/state?from=waiting`, { status: 200 })
  await same('a link ended', 'POST', `${link}/done`, { status: 200, ...json({ linked: 'yes' }) })
  await same('its state at last', 'GET', `${link}/state`, { status: 200 })
  await same('a link with nothing in it', 'PUT', `${V1}/links/${'07'.repeat(16)}`, { status: 400, ...json({}) })

  // Link cards. The pictures they name go through the server.
  const preview = (path) => `${V1}/preview?url=${encodeURIComponent(SITE + path)}`
  for (const path of ['/page', '/plain', '/hop', '/round', '/missing', '/pic.png']) await same(`a card for ${path}`, 'GET', preview(path), { status: 200 })
  await same('no link', 'GET', `${V1}/preview`, { status: 400 })
  await same('a link that is not one', 'GET', `${V1}/preview?url=ftp%3A%2F%2Fa.test`, { status: 200 })
  const picture = (path) => `${V1}/preview/image?url=${encodeURIComponent(SITE + path)}`
  await same('a picture a card named', 'GET', picture('/pic.png'), { status: 200 })
  await same('and again, from memory', 'GET', picture('/pic.png'), { status: 200 })
  await same('a picture no card named', 'GET', picture('/other.png'), { status: 404 })
  await same('GIFs with no key', 'GET', `${V1}/gifs?q=cat`, { status: 404 })

  // Push.
  const sealed = randomBytes(200).toString('base64url')
  await same('the push key', 'GET', `${V1}/push`, { status: 200, loose: ['key'] })
  const push = (body) => ({ ...json(body), loose: [] })
  for (const [name, body] of Object.entries({
    'to nowhere': {},
    'to a site that is no push service': { endpoint: 'https://a.test/x', body: sealed },
    'with nothing sealed': { endpoint: `${SITE}/push`, body: 'AAAA' },
    'that is taken': { endpoint: `${SITE}/push/201`, body: sealed, ttl: 60.5, topic: 'a_b-c', urgency: 'normal' },
    'with a topic that is not one': { endpoint: `${SITE}/push/200`, body: sealed, ttl: -5, topic: 'a b' },
    'for a device that is gone': { endpoint: `${SITE}/push/410`, body: sealed },
    'that is refused': { endpoint: `${SITE}/push/500`, body: sealed },
    'that is sent elsewhere': { endpoint: `${SITE}/push/302`, body: sealed },
    'through a server that is not one': { via: 'http://10.0.0.1', endpoint: `${SITE}/push`, body: sealed },
    'through no server': { via: 'nonsense', endpoint: `${SITE}/push`, body: sealed },
    'through one that does not answer': { via: 'http://localhost:1', endpoint: `${SITE}/push`, body: sealed },
  }))
    await same(`a push ${name}`, 'POST', `${V1}/push`, push(body))
  const sent = pushed.map((p) => sorted({ path: p.path, body: p.body, ...Object.fromEntries(['ttl', 'topic', 'urgency', 'content-encoding', 'content-type'].map((h) => [h, p.headers[h]])), auth: /^vapid t=[\w-]+\.[\w-]+\.[\w-]{86}, k=[\w-]{87}$/.test(p.headers.authorization) }))
  check('the push service was sent the same', sent.length > 0 && sent.length % 2 === 0 && sent.every((s, i) => s === sent[i ^ 1]), `${sent.length} pushes`)

  // Webhooks.
  for (const [method, path] of [['GET', '/api/webhooks'], ['GET', '/api/webhooks/12345678901234567/abc'], ['POST', `/api/webhooks/12345678901234567/${'A'.repeat(200)}`]])
    await same(`no webhook at ${path.slice(0, 40)}`, method, path, { status: 404 })
  // A real one, made as the app makes it. What it posts is opened, and its signature checked, here.
  const { schnorr } = await import('../server/node_modules/@noble/curves/secp256k1.js')
  const hookRoom = '9c'.repeat(16)
  const key = randomBytes(32)
  const seed = randomBytes(32)
  const pub = Buffer.from(schnorr.getPublicKey(seed)).toString('hex')
  const hookToken = (channel) => Buffer.concat([Buffer.from([1]), Buffer.from(hookRoom, 'hex'), Buffer.alloc(32, 8), key, seed, Buffer.from(channel)]).toString('base64url')
  const hookId = String((createHash('sha256').update(pub).digest().readBigUInt64BE(0) % 900_000_000_000_000_000n) + 100_000_000_000_000_000n)
  const hook = `/api/webhooks/${hookId}/${hookToken('general')}`
  const loose = ['id', 'timestamp', 'edited_timestamp', 'retry_after']
  await same('a webhook for a space that is empty', 'POST', hook, { status: 404, ...json({ content: 'x' }) })
  await same('its space', 'POST', `${V1}/spaces/${hookRoom}/events`, { status: 200, headers: token('08'.repeat(32)), ...json(['a first line']) })
  await same('the webhook', 'GET', hook, { status: 200 })
  await same('its id with another token', 'GET', `/api/webhooks/123456789012345678/${hookToken('general')}`, { status: 401 })
  await same('a channel that is not one', 'GET', `/api/webhooks/${hookId}/${hookToken('NOT A CHANNEL')}`, { status: 404 })
  await same('a method it does not take', 'PUT', hook, { status: 405 })
  const form = (fields, more = '') =>
    `${Object.entries(fields).map(([name, value]) => `--B\r\nContent-Disposition: form-data; name="${name}"\r\n\r\n${value}\r\n`).join('')}${more}--B--\r\n`
  const embed = { title: 'Ünï 😀 "q" \\ \n\t\u0001\u2028', 2: 'two', 1: [1.5, -0, 1e21, 1e-7, 0.1, 12345678901234567890, true, null], image: { url: 'https://a.test/x.png' } }
  const turns = [
    ['words', { body: JSON.stringify({ content: 'hello 😀', username: '  Build\n bot  ', avatar_url: 'https://a.test/a b.png' }) }],
    ['an embed', { body: JSON.stringify({ embeds: [embed, 'odd', 5] }) }],
    ['a number for words', { body: JSON.stringify({ content: 12.5, username: 5, avatar_url: 'ftp://a.test' }) }],
    ['half a pair of letters', { body: '{"content":"a \\ud83d b","username":"\\ud83d\\ude00 ok"}' }],
    ['a form', { body: 'content=a+b%26c&username=Form', headers: { 'content-type': 'application/x-www-form-urlencoded' } }],
    ['a form of parts', { body: form({ content: 'two\r\nlines' }, '--B\r\nContent-Disposition: form-data; name="f"; filename="f.txt"\r\n\r\nzz\r\n'), headers: { 'content-type': 'multipart/form-data; boundary=B' } }],
    ['JSON in a form', { body: form({ payload_json: '{"content":"inside"}' }), headers: { 'content-type': 'multipart/form-data; boundary="B"' } }],
    ['nothing', { body: '' }],
    ['spaces only', { body: '{"content":"  "}' }],
    ['what is not JSON', { body: '{' }],
    ['a list', { body: '[1]' }],
    ['too many words', { body: JSON.stringify({ content: 'x'.repeat(2001) }) }],
  ]
  for (const [name, options] of turns) {
    await wait(450)
    await same(`a webhook posts ${name}`, 'POST', `${hook}?wait=true`, { ...options, loose })
  }
  await wait(2100)
  await same('a post that waits for nothing', 'POST', hook, { status: 204, ...json({ content: 'quiet' }) })
  const target = 'ab'.repeat(32)
  await same('an edit', 'PATCH', `${hook}/messages/${target}`, { status: 200, loose, ...json({ content: 'changed', username: 'no' }) })
  await same('an edit of the embeds only', 'PATCH', `${hook}/messages/${target}`, { status: 200, loose, ...json({ embeds: [] }) })
  await same('a message id that is not one', 'DELETE', `${hook}/messages/5`, { status: 404 })
  await same('a message taken away', 'DELETE', `${hook}/messages/${target}`, { status: 204 })
  await same('a fifth', 'POST', hook, { status: 204, ...json({ content: 'fifth' }) })
  await same('too many too fast', 'POST', hook, { status: 429, loose, ...json({ content: 'sixth' }) })
  await wait(2100)
  await same('the webhook taken away', 'DELETE', hook, { status: 204 })

  const tag = createHash('sha256').update(Buffer.concat([Buffer.from('nook-space-key-1'), key])).digest('hex').slice(0, 32)
  const posts = []
  for (const server of servers) {
    const { events: lines } = JSON.parse((await ask(server.url, 'GET', `${V1}/spaces/${hookRoom}/events`)).body.toString())
    posts.push(
      lines.slice(1).map((line) => {
        const [name, sealed] = line.split('.')
        const bytes = Buffer.from(sealed, 'base64url')
        const opener = createDecipheriv('aes-256-gcm', key, bytes.subarray(0, 12))
        opener.setAuthTag(bytes.subarray(-16))
        const envelope = JSON.parse(Buffer.concat([opener.update(bytes.subarray(12, -16)), opener.final()]).toString('utf8'))
        const e = envelope.data
        const id = createHash('sha256').update(JSON.stringify([e.room, e.author, e.lamport, e.kind, e.at, e.body])).digest('hex')
        const good =
          name === tag && id === e.id && e.author === pub && e.room === hookRoom && envelope.id === e.id && envelope.from === pub &&
          envelope.t === e.at && envelope.v === 1 && envelope.type === 'ping' && Math.abs(Date.now() - e.at) < 60_000 && schnorr.verify(e.sig, e.id, pub)
        return { good, kind: e.kind, body: JSON.stringify(e.body) }
      }),
    )
  }
  for (const [i, name] of ['Node', 'Rust'].entries())
    check(`every post of the ${name} server opens, and its signature holds`, posts[i].length === 13 && posts[i].every((p) => p.good), `${posts[i].filter((p) => p.good).length} of ${posts[i].length}`)
  // The order of the fields is signed, so the text is compared, not only what it says.
  const whole = posts.map((list) => list.map((p) => `${p.kind} ${p.body.replace(/\\ud83d(?!\\ude)/g, '\ufffd')}`).join('\n'))
  check('and both posted the same, to the letter', whole[0] === whole[1], whole[0] === whole[1] ? '' : `\n${whole[0]}\n--\n${whole[1]}`)

  await same('the cluster, asked by a stranger', 'GET', `${V1}/cluster/lines`, { status: 401 })

  // The sockets: the same things said to each, and all that comes back.
  const talk = async (server, path, lines) => {
    const ws = new WebSocket(`${server.url.replace('http', 'ws')}${path}`)
    const heard = []
    ws.onmessage = (ev) => heard.push(sorted({ ...JSON.parse(ev.data), up: undefined }))
    await new Promise((ok, no) => {
      ws.onopen = ok
      ws.onerror = no
    })
    for (const line of lines) {
      ws.send(typeof line === 'string' ? line : JSON.stringify(line))
      await wait(120)
    }
    await wait(200)
    const closed = new Promise((ok) => (ws.onclose = (ev) => ok(ev.code)))
    ws.close()
    return `${heard.join('\n')}\nclosed ${await closed}`
  }
  const said2 = [
    { t: 'hello', room, from: 1 },
    { t: 'hello', room, from: 'abc' },
    { t: 'get', room, from: 2.7 },
    { t: 'put', room, id: 7, w: 't', lines: ['socket one', 'one', 5] },
    { t: 'put', room, id: 'again', w: 't', lines: ['one'] },
    { t: 'put', room, id: 'x'.repeat(80), w: 'wrong', lines: ['no'] },
    { t: 'state', room, id: 'abc123', d: 'here I am' },
    { t: 'state', room, id: 'NOT', d: 'x' },
    { t: 'who', room },
    { t: 'sig', room, d: 'nobody hears' },
    'not json',
    'null',
    '[1,2]',
    { t: 'who', room: 'bad' },
    { t: 'other', room },
    { t: 'leave', room },
    { t: 'who', room },
    { t: 'hello', room, from: 9e15 },
  ]
  for (const [name, path, lines] of [
    ['a socket of many spaces', `${V1}/socket`, said2],
    ['a socket of one space', `${V1}/spaces/${room}/socket`, said2],
  ]) {
    const [a, b] = [await talk(servers[0], path, lines), await talk(servers[1], path, lines)]
    check(`${name} hears the same`, a === b && a.split('\n').length > 8, a === b ? `${a.split('\n').length} messages` : `\n  node ${a}\n  rust ${b}`)
  }
  // What one hears of another.
  const pair = async (server) => {
    const heard = []
    const open = async (path) => {
      const ws = new WebSocket(`${server.url.replace('http', 'ws')}${path}`)
      await new Promise((ok) => (ws.onopen = ok))
      return ws
    }
    const listener = await open(`${V1}/socket`)
    listener.onmessage = (ev) => heard.push(sorted({ ...JSON.parse(ev.data), up: undefined }))
    const tell = async (ws, line) => {
      ws.send(JSON.stringify(line))
      await wait(120)
    }
    await tell(listener, { t: 'hello', room, from: 1300 })
    const speaker = await open(`${V1}/spaces/${room}/socket`)
    await tell(speaker, { t: 'state', id: 'a1', d: 'state one' })
    await tell(speaker, { t: 'state', id: 'a2', d: 'state two' })
    await tell(speaker, { t: 'sig', d: 'a signal 😀 "quoted"' })
    await tell(speaker, { t: 'put', id: '1', w: 't', lines: ['for the other', 'and more'] })
    const late = await open(`${V1}/socket`)
    const lateHeard = []
    late.onmessage = (ev) => lateHeard.push(sorted({ ...JSON.parse(ev.data), up: undefined }))
    await tell(late, { t: 'hello', room, from: 1300 })
    speaker.close()
    await wait(300)
    listener.close()
    late.close()
    return `${heard.join('\n')}\n--\n${lateHeard.join('\n')}`
  }
  const [a, b] = [await pair(servers[0]), await pair(servers[1])]
  check('one hears the other come, speak, write and go', a === b && a.includes('"left"') && a.includes('"ev"'), a === b ? '' : `\n  node ${a}\n  rust ${b}`)

  // A server for one page only.
  for (const { child } of servers) child.kill()
  servers = await both(8907, { NOOK_ORIGINS: 'https://nook.test, https://b.test/', NOOK_PREVIEWS: '0' })
  for (const origin of ['https://nook.test', 'https://b.test', 'https://evil.test', undefined])
    for (const path of ['health', 'ice']) await same(`${path} for a page at ${origin}`, 'GET', `${V1}/${path}`, { headers: origin ? { origin } : {} })
  await same('link cards that are off', 'GET', `${V1}/preview?url=x`, { status: 404 })
} catch (err) {
  stoppedEarly(err)
} finally {
  for (const { child } of servers) child.kill()
  site.close()
}

finish()
