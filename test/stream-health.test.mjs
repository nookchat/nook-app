import { APP_URL, check, FAKE_MEDIA, finish, HOME, launch, makeSpace, stoppedEarly } from './harness.mjs'

// Why a stream is below full quality: what the sharer works out for each viewer, what a viewer
// sees for itself, and the note each of them gets.
const browser = await launch({ headless: true })
try {
  const page = await (await browser.newContext()).newPage()
  await page.goto(APP_URL, { waitUntil: 'domcontentloaded' })

  const results = await page.evaluate(async () => {
    const { sentIssue, receivedIssue, IssueWatch, viewerNotice, sharerNotice, isIssue } = await import('/src/rtc/health.ts')
    const base = { kbps: 3000, fps: 30, width: 1920, height: 1080, lossPct: 0, packets: 600, availableOutKbps: 4000, codec: 'VP9', audioKbps: 40, limit: 'none' }
    const s = (o) => ({ ...base, ...o })
    const out = []
    const is = (name, got, want) => out.push({ name, ok: got === want, value: String(got) })

    {
      const fine = s({})
      is('a stream at full quality has no reason', sentIssue(fine, [fine], false), null)
      const cpu = s({ limit: 'cpu' })
      is('a busy encoder is the sharer\'s computer', sentIssue(cpu, [cpu], false), 'cpu')
      is('a budget split too thin is the sharer\'s upload', sentIssue(fine, [fine, s({})], true), 'upload')
      const slow = s({ limit: 'bandwidth' })
      is('one viewer held back is the path, either end', sentIssue(slow, [slow], false), 'link')
      const other = s({})
      is('only one of two held back is that viewer\'s download', sentIssue(slow, [slow, other], false), 'download')
      const both = s({ limit: 'bandwidth' })
      is('every viewer held back is the sharer\'s upload', sentIssue(slow, [slow, both], false), 'upload')
      const lossy = s({ lossPct: 9, packets: 500 })
      is('loss on the way to a viewer', sentIssue(lossy, [lossy], false), 'loss')
      const fewLost = s({ lossPct: 20, packets: 10 })
      is('one lost packet of a few is no news', sentIssue(fewLost, [fewLost], false), null)
    }

    {
      is('a viewer that gets nothing at all', receivedIssue(s({ kbps: 0, audioKbps: 0, packets: 0 })), 'stalled')
      is('a still screen that sends a little is fine', receivedIssue(s({ kbps: 20, packets: 4 })), null)
      is('a viewer that loses data', receivedIssue(s({ lossPct: 7, packets: 300 })), 'loss')
    }

    {
      const w = new IssueWatch()
      w.push('cpu')
      is('one sample shows nothing yet', w.shown, null)
      w.push('cpu')
      is('two in a row show it', w.shown, 'cpu')
      w.push(null)
      w.push(null)
      is('two clean samples keep it', w.shown, 'cpu')
      w.push(null)
      is('three clean samples take it away', w.shown, null)
      w.push('loss')
      w.push('cpu')
      is('a reason that changes every sample shows nothing', w.shown, null)
    }

    {
      is('the note names the sharer', viewerNotice('cpu', 'Alice')?.text.includes('Alice'), true)
      is('no reason, no note', viewerNotice(null, 'Alice'), null)
      is('your own download says so', viewerNotice('download', 'Alice')?.text.startsWith('Your connection'), true)
      const many = sharerNotice([
        { name: 'Bob', issue: 'download' },
        { name: 'Carol', issue: null },
      ])
      is('the sharer hears which viewer is slow', many?.text, 'Slow connection to Bob')
      const cpu = sharerNotice([
        { name: 'Bob', issue: 'download' },
        { name: 'Carol', issue: 'cpu' },
      ])
      is('a busy computer comes first', cpu?.text.startsWith('Your computer'), true)
      is('nobody slow, no note', sharerNotice([{ name: 'Bob', issue: null }]), null)
      is('an unknown reason from the wire is refused', isIssue('<b>'), false)
    }
    return out
  })

  for (const r of results) check(r.name, r.ok, r.value)

  // The whole way: Alice's browser says its encoder is too busy. Alice sees it on her own screen,
  // and Bob, who watches, hears it from her and sees it on his.
  const people = await launch({ args: FAKE_MEDIA })
  try {
    const person = async (name, busy) => {
      const context = await people.newContext({ viewport: { width: 1280, height: 820 } })
      await context.addInitScript(
        ([n, cpu]) => {
          localStorage.setItem('nook.name.v1', n)
          if (!cpu) return
          const real = RTCPeerConnection.prototype.getStats
          RTCPeerConnection.prototype.getStats = async function (...args) {
            const report = await real.apply(this, args)
            const out = new Map()
            for (const [id, s] of report) {
              out.set(id, s.type === 'outbound-rtp' && s.kind === 'video' ? { ...s, qualityLimitationReason: 'cpu' } : s)
            }
            return out
          }
        },
        [name, busy],
      )
      return context.newPage()
    }
    const alice = await person('Alice', true)
    await alice.goto(APP_URL)
    await alice.waitForSelector(HOME)
    await makeSpace(alice, 'health')
    await alice.waitForSelector('.space-name')
    const bob = await person('Bob', false)
    await bob.goto(alice.url())
    await bob.waitForSelector('.space-name')
    await alice.waitForTimeout(1500)
    await alice.click('.voice-join')
    await bob.click('.voice-join')
    await alice.click('button[aria-label="Share screen"]')
    await bob.locator('[data-watch="peer"], [data-share="peer"]').first().click({ timeout: 15_000 })

    const noteOf = (page) => page.locator('.surface-notice').first()
    const seen = async (page, text) =>
      page
        .waitForFunction((t) => [...document.querySelectorAll('.surface-notice')].some((e) => e.textContent.includes(t)), text, { timeout: 30_000 })
        .then(() => true, () => false)
    check('the sharer sees that her computer is too busy', await seen(alice, 'Your computer is too busy'))
    check('the viewer hears why from the sharer', await seen(bob, "Alice's computer is too busy"))
    const box = await noteOf(bob).boundingBox()
    const tile = await bob.locator('.stage-tile .surface').first().boundingBox()
    check(
      'the note sits thin at the bottom right of the stream',
      !!box && !!tile && box.height <= 24 && box.x + box.width > tile.x + tile.width - 20 && box.y + box.height > tile.y + tile.height - 70,
      JSON.stringify({ box, tile }),
    )
    check('it says what to do on hover', ((await noteOf(bob).getAttribute('title')) ?? '').includes('Alice can'))
  } finally {
    await people.close()
  }
} catch (err) {
  stoppedEarly(err)
} finally {
  await browser.close()
}

finish()
