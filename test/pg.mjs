import { execFileSync, spawn } from 'node:child_process'
import { randomBytes } from 'node:crypto'
import { mkdtempSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { setTimeout as wait } from 'node:timers/promises'

const CONTAINER = 'nook-test-db'
const BASE = process.env.NOOK_TEST_PG ?? 'postgres://nook:nook@localhost:55432'

function docker(...args) {
  return execFileSync('docker', args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }).trim()
}

function running() {
  try {
    return docker('inspect', '-f', '{{.State.Running}}', CONTAINER) === 'true'
  } catch {
    return false
  }
}

async function ensure() {
  if (process.env.NOOK_TEST_PG) return
  if (!running()) {
    try {
      docker('rm', '-f', CONTAINER)
    } catch {}
    docker(
      'run', '-d', '--name', CONTAINER,
      '-e', 'POSTGRES_USER=nook', '-e', 'POSTGRES_PASSWORD=nook', '-e', 'POSTGRES_DB=nook',
      '-p', '55432:5432', 'postgres:17-alpine',
    )
  }
  for (let i = 0; i < 60; i++) {
    try {
      // Over TCP: the socket inside the container answers during first-start setup, before the restart.
      docker('exec', CONTAINER, 'pg_isready', '-h', '127.0.0.1', '-U', 'nook')
      return
    } catch {
      await wait(500)
    }
  }
  throw new Error('Postgres did not start')
}

async function connect(connectionString) {
  const { default: pg } = await import('../server/node_modules/pg/lib/index.js')
  const client = new pg.Client({ connectionString })
  await client.connect()
  return client
}

export async function freshDatabase(label = 'test') {
  await ensure()
  const name = `${label}_${randomBytes(4).toString('hex')}`
  const admin = await connect(`${BASE}/nook`)
  await admin.query(`create database ${name}`)
  await admin.end()
  return `${BASE}/${name}`
}

export async function startServer(port, env = {}) {
  const database = env.DATABASE_URL ?? (await freshDatabase(`p${port}`))
  const files = env.NOOK_FILES ?? mkdtempSync(join(tmpdir(), `nook-files-${port}-`))
  // NOOK_SERVER_BIN runs the checks against another build of the server, such as the one in Rust.
  const built = process.env.NOOK_SERVER_BIN
  const child = spawn(built ?? process.execPath, built ? [] : ['server/server.mjs'], {
    env: { ...process.env, PORT: String(port), DATABASE_URL: database, NOOK_DATA: '/nonexistent', NOOK_FILES: files, ...env },
    stdio: ['ignore', 'pipe', 'pipe'],
  })
  child.stdout.on('data', (b) => process.env.LOUD && console.log(`  [${port}]`, String(b).trim()))
  child.stderr.on('data', (b) => console.log(`  [${port} error]`, String(b).trim()))
  for (let i = 0; i < 100; i++) {
    try {
      const res = await fetch(`http://localhost:${port}/api/v1/health`)
      if (res.ok) return { child, database, files, url: `http://localhost:${port}` }
    } catch {}
    await wait(150)
  }
  child.kill()
  throw new Error(`the server on ${port} did not start`)
}

export async function sql(database, text, params = []) {
  const db = await connect(database)
  try {
    return (await db.query(text, params)).rows
  } finally {
    await db.end()
  }
}
