import { randomBytes } from 'node:crypto'
import { connect } from 'node:net'
import { check, finish, poll, stoppedEarly, wait } from './harness.mjs'
import { freshDatabase, sql, startServer } from './pg.mjs'

// The server in Rust in place of the one in Node, and back, on the same database and files; the
// two of them in one cluster; and a database that goes away for a moment.
// It needs NOOK_SERVER_BIN, the Rust server's program.

const BIN = process.env.NOOK_SERVER_BIN
if (!BIN) {
  console.log('NOOK_SERVER_BIN is not set: there is no second server to swap in')
  process.exit(0)
}

async function start(kind, port, env) {
  if (kind === 'rust') process.env.NOOK_SERVER_BIN = BIN
  else delete process.env.NOOK_SERVER_BIN
  return startServer(port, env)
}
const stop = (server) =>
  new Promise((done) => {
    server.child.on('exit', done)
    server.child.kill()
  })

const room = randomBytes(16).toString('hex')
const person = randomBytes(32).toString('hex')
const vault = randomBytes(16).toString('hex')
const headers = { 'content-type': 'application/json', 'x-nook-write': 'mine' }
const api = async (url, path, options) => {
  const res = await fetch(`${url}/api/v1/${path}`, options)
  return { status: res.status, body: res.headers.get('content-type')?.includes('json') ? await res.json() : Buffer.from(await res.arrayBuffer()) }
}
const write = (url, lines, token = 'mine') =>
  api(url, `spaces/${room}/events`, { method: 'POST', headers: { ...headers, 'x-nook-write': token }, body: JSON.stringify(lines) })
const lines = async (url) => (await api(url, `spaces/${room}/events`)).body.events

const running = []
try {
  // 1. One database, one server after the other.
  const database = await freshDatabase('swap')
  let server = await start('node', 8911, { DATABASE_URL: database })
  running.push(server)
  const env = { DATABASE_URL: database, NOOK_FILES: server.files }
  await write(server.url, ['from node'])
  const file = randomBytes(300_000)
  const { body: kept } = await api(server.url, `spaces/${room}/files`, { method: 'POST', headers, body: file })
  await api(server.url, `people/${person}`, { method: 'PUT', headers, body: JSON.stringify({ blob: 'a record' }) })
  await api(server.url, `vaults/${vault}`, { method: 'PUT', headers, body: JSON.stringify({ blob: 'an account' }) })
  const { key } = (await api(server.url, 'push')).body
  await stop(server)

  server = await start('rust', 8911, env)
  running.push(server)
  check('the Rust server opens the Node server’s database', (await lines(server.url)).join() === 'from node')
  check('and its files', (await api(server.url, `spaces/${room}/files/${kept.id}`)).body.equals(file))
  check('and its records and accounts', (await api(server.url, `people/${person}`)).body.blob === 'a record' && (await api(server.url, `vaults/${vault}`)).body.blob === 'an account')
  check('with the same push key, so every device still gets its pushes', (await api(server.url, 'push')).body.key === key)
  check('and the same token writes', (await write(server.url, ['from rust'])).body.fresh === 1 && (await write(server.url, ['x'], 'other')).status === 403)
  const { body: second } = await api(server.url, `spaces/${room}/files`, { method: 'POST', headers, body: Buffer.from('from rust') })

  // 2. The database drops every connection, as when it starts again.
  const ws = new WebSocket(`${server.url.replace('http', 'ws')}/api/v1/spaces/${room}/socket`)
  let heard = 0
  await new Promise((ok) => (ws.onopen = ok))
  ws.onmessage = (ev) => (heard += JSON.parse(ev.data).t === 'ev' ? 1 : 0)
  ws.send(JSON.stringify({ t: 'hello', from: 0 }))
  await wait(300)
  await sql(database, 'select pg_terminate_backend(pid) from pg_stat_activity where datname = current_database() and pid <> pg_backend_pid()')
  await wait(300)
  const after = await poll(async () => (await write(server.url, ['after the drop'])).status === 200, 5000, 200)
  check('a database that dropped every connection is used again', after && server.child.exitCode === null)
  check('and the sockets stayed', (await poll(() => heard > 0, 2000, 50)) && ws.readyState === 1, `${heard} heard`)
  ws.close()

  // A write or a history that fails has to end the socket: a client asks again only on a new one.
  const failing = async (message) => {
    const socket = new WebSocket(`${server.url.replace('http', 'ws')}/api/v1/spaces/${room}/socket`)
    const got = []
    socket.onmessage = (ev) => got.push(JSON.parse(ev.data))
    await new Promise((ok) => (socket.onopen = ok))
    socket.send(JSON.stringify(message))
    const ended = await poll(() => socket.readyState === 3, 4000, 50)
    socket.close()
    return ended && !got.some((m) => m.t === 'ack' || m.t === 'live')
  }
  await sql(database, 'alter table lines rename to lines_away')
  const putEnds = await failing({ t: 'put', id: '1', lines: ['never kept'], w: 'mine' })
  const helloEnds = await failing({ t: 'hello', from: 0 })
  await sql(database, 'alter table lines_away rename to lines')
  check('a line the database could not take ends the socket, so the client sends it again', putEnds)
  check('and so does a history that could not be read', helloEnds)

  // A caller that sends its request and hangs up still has it done.
  const said = JSON.stringify(['said and gone'])
  const { port } = new URL(server.url)
  await new Promise((done) => {
    const caller = connect(Number(port), '127.0.0.1', () => {
      caller.write(`POST /api/v1/spaces/${room}/events HTTP/1.1\r\nhost: x\r\ncontent-type: application/json\r\nx-nook-write: mine\r\ncontent-length: ${said.length}\r\n\r\n${said}`)
      caller.end()
      caller.on('close', done)
      caller.on('error', done)
      caller.resume()
    })
  })
  check('a caller that hangs up at once still has its line kept', await poll(async () => (await lines(server.url)).includes('said and gone'), 3000, 50))
  await stop(server)

  server = await start('node', 8911, env)
  running.push(server)
  check('the Node server takes it back', (await lines(server.url)).join() === 'from node,from rust,after the drop,said and gone')
  check('with the file the Rust server kept', (await api(server.url, `spaces/${room}/files/${second.id}`)).body.toString() === 'from rust')
  const versions = await sql(database, 'select version from schema_version order by version')
  check('and the schema is as it was', versions.map((r) => r.version).join() === '1,2,3,4,5')
  await stop(server)

  // 3. A database the Rust server made has the schema the Node server makes.
  const shape = async (url) =>
    JSON.stringify([
      await sql(url, `select table_name, column_name, data_type, is_nullable, column_default from information_schema.columns where table_schema = 'public' order by 1, 2`),
      await sql(url, `select indexdef from pg_indexes where schemaname = 'public' order by 1`),
    ])
  const fresh = await start('rust', 8911)
  running.push(fresh)
  check('both make the same schema', (await shape(fresh.database)) === (await shape(database)))
  await stop(fresh)

  // 4. One of each in a cluster.
  const SECRET = 'a-cluster-secret-for-two-kinds'
  const A = 'http://localhost:8912'
  const B = 'http://localhost:8913'
  const cluster = (self, peer) => ({ NOOK_PUBLIC_URL: self, NOOK_PEERS: peer, NOOK_CLUSTER_SECRET: SECRET })
  const node = await start('node', 8912, cluster(A, B))
  running.push(node)
  const rust = await start('rust', 8913, cluster(B, A))
  running.push(rust)
  const up = async (url) => (await api(url, 'health')).body.peers.every((p) => p.up)
  // A quiet peer is known to be up once the first long poll, of 20 seconds, has ended.
  check('each sees the other is up', await poll(async () => (await up(A)) && (await up(B)), 30_000))
  check('both have one push key', (await api(A, 'push')).body.key === (await api(B, 'push')).body.key)

  const listen = async (url) => {
    const socket = new WebSocket(`${url.replace('http', 'ws')}/api/v1/spaces/${room}/socket`)
    const got = []
    await new Promise((ok) => (socket.onopen = ok))
    socket.onmessage = (ev) => got.push(JSON.parse(ev.data))
    socket.send(JSON.stringify({ t: 'hello', from: 0 }))
    return { socket, got }
  }
  const atNode = await listen(A)
  const atRust = await listen(B)
  atNode.socket.send(JSON.stringify({ t: 'state', id: 'aa', d: 'on node' }))
  atRust.socket.send(JSON.stringify({ t: 'state', id: 'bb', d: 'on rust' }))
  const got = (side, t, has) => poll(() => side.got.some((m) => m.t === t && has(m)), 8000, 50)
  check('who is on Node is seen on Rust', await got(atRust, 'sig', (m) => m.d === 'on node'))
  check('and the other way', await got(atNode, 'sig', (m) => m.d === 'on rust'))
  await write(A, ['written on node'])
  check('a line written on Node reaches Rust', await got(atRust, 'ev', (m) => m.lines.includes('written on node')))
  await write(B, ['written on rust'])
  check('and the other way', await got(atNode, 'ev', (m) => m.lines.includes('written on rust')))
  check('the space is claimed on both', (await write(A, ['x'], 'other')).status === 403 && (await write(B, ['x'], 'other')).status === 403)

  const onNode = (await api(A, `spaces/${room}/files`, { method: 'POST', headers, body: Buffer.from('file on node') })).body.id
  const onRust = (await api(B, `spaces/${room}/files`, { method: 'POST', headers, body: Buffer.from('file on rust') })).body.id
  check('a file on Node is had from Rust', (await api(B, `spaces/${room}/files/${onNode}`)).body.toString() === 'file on node')
  check('and the other way', (await api(A, `spaces/${room}/files/${onRust}`)).body.toString() === 'file on rust')
  await api(A, `people/${person}`, { method: 'PUT', headers, body: JSON.stringify({ blob: 'kept on node' }) })
  check('a record crosses', await poll(async () => (await api(B, `people/${person}`)).body.blob === 'kept on node', 10_000))
  await api(B, `people/${person}`, { method: 'PUT', headers, body: JSON.stringify({ blob: 'then on rust' }) })
  check('and the newer one wins on both', await poll(async () => (await api(A, `people/${person}`)).body.blob === 'then on rust', 10_000))

  atNode.socket.close()
  check('somebody who leaves Node has left on Rust', await got(atRust, 'left', (m) => m.id === 'aa'))
  const again = await listen(A)
  check('whoever is on Rust is told to a newcomer on Node', await got(again, 'here', (m) => m.ids.includes('bb')))
  await stop(rust)
  check('and is gone when the Rust server is', await got(again, 'left', (m) => m.id === 'bb'))
  again.socket.close()
} catch (err) {
  stoppedEarly(err)
} finally {
  for (const { child } of running) child.kill()
}

finish()
