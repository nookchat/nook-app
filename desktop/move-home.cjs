// The desktop app's home moved from cathode.video to www.nookchat.app, and cathode.video goes away.
// Chromium keeps each site's storage apart, so the account this app kept under the old site (in
// localStorage: the key that is you, your name, your servers, your settings) is not there for the
// new one. Once, before the window opens, the shell copies it across.
//
// It never asks the old site. While it copies, the shell answers for the old and the new site itself
// with an empty page, so the copy works with the old domain gone, and with no network. Only what Nook
// keeps (the nook.* keys) is copied, and only into a new home that has no account of its own yet.

const { net, WebContentsView } = require('electron')
const fs = require('node:fs')
const path = require('node:path')

const OLD_HOMES = ['https://cathode.video/', 'https://www.cathode.video/']
const DONE_FILE = 'home-moved.txt'
const BLANK = '<!doctype html><meta charset="utf-8"><title>Nook</title>'
const KEY = 'nook.identity.v1'

/** What Nook kept on the page's site: every nook.* key. */
const READ = `(() => {
  const kept = {}
  for (let i = 0; i < localStorage.length; i++) {
    const name = localStorage.key(i)
    if (name && name.startsWith('nook.')) kept[name] = localStorage.getItem(name)
  }
  return kept
})()`

/** Puts it on the page's site, unless that site has an account already. */
const write = (kept) => `(() => {
  if (/^[0-9a-f]{64}$/.test(localStorage.getItem(${JSON.stringify(KEY)}) || '')) return false
  const kept = ${JSON.stringify(kept)}
  for (const name of Object.keys(kept)) localStorage.setItem(name, kept[name])
  return true
})()`

const hasAccount = (kept) => /^[0-9a-f]{64}$/.test(kept?.[KEY] || '')

/** What went wrong, in userData/update.log, beside the updater's own notes. */
function note(app, what, err) {
  try {
    const line = `${new Date().toISOString()} ${app.getVersion()} ${what}: ${err?.stack || err}\n`
    fs.appendFileSync(path.join(app.getPath('userData'), 'update.log'), line)
  } catch {
    /* nowhere to write it */
  }
}

/**
 * Copies the account from the old home to `home`, once. A copy that fails is tried again on the
 * next start; one that finds nothing to copy, or has copied, is not.
 */
async function moveHome({ app, ses, home }) {
  const done = path.join(app.getPath('userData'), DONE_FILE)
  if (fs.existsSync(done)) return
  const hosts = new Set([...OLD_HOMES, home].map((url) => new URL(url).host))
  // A service worker would answer with the whole app, not the empty page: the old site's goes for
  // good, with the files it kept, and the new home's goes too, which the app puts back as it starts.
  for (const url of [...OLD_HOMES, home]) {
    await ses.clearStorageData({ origin: new URL(url).origin, storages: ['serviceworkers', 'cachestorage'] }).catch(() => undefined)
  }
  ses.protocol.handle('https', (request) => {
    if (hosts.has(new URL(request.url).host)) return new Response(BLANK, { headers: { 'content-type': 'text/html' } })
    return net.fetch(request, { bypassCustomProtocolHandlers: true })
  })
  // A view, not a window: a window that closes before the app's own is open counts as the last
  // window closing, which quits the app on Windows and Linux.
  const view = new WebContentsView({
    webPreferences: { session: ses, sandbox: true, contextIsolation: true, nodeIntegration: false },
  })
  const page = view.webContents
  try {
    let kept = null
    for (const old of OLD_HOMES) {
      await page.loadURL(old)
      const found = await page.executeJavaScript(READ)
      if (hasAccount(found)) {
        kept = found
        break
      }
    }
    let moved = false
    if (kept) {
      await page.loadURL(home)
      moved = await page.executeJavaScript(write(kept))
      await ses.flushStorageData()
    }
    fs.writeFileSync(done, kept ? (moved ? 'moved' : 'kept the account already there') : 'nothing to move')
  } catch (err) {
    note(app, 'move home', err)
  } finally {
    ses.protocol.unhandle('https')
    page.close()
  }
}

module.exports = { moveHome, OLD_HOMES }
