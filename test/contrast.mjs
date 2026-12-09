import { mkdirSync, writeFileSync } from 'node:fs'
import { answer, APP_URL, closeSettings, FAKE_MEDIA, HOME, launch, makeSpace, openSettingsTab, openSpaceSettings, poll } from './harness.mjs'

// Finds text and icons too faint to read against what is behind them, in light and in dark, in
// the places and states people see most: Home and its direct messages, a space with a channel,
// a note and a voice channel open, a shared screen, menus, and the settings. Not a check: it
// lists what it finds, worst first. npm run contrast, with the stack running (npm run stack).
//
// Text needs 4.5:1, or 3:1 when it is large (24 px, or 18.7 px and bold). An icon needs 3:1.
// What is behind a picture, a video or a gradient cannot be told, so it is left out.

const OUT = new URL('../test-output/contrast.json', import.meta.url)
const browser = await launch({ args: FAKE_MEDIA })
const found = new Map()

async function person(name, width = 1280) {
  const page = await (await browser.newContext({ viewport: { width, height: 800 } })).newPage()
  await page.goto(APP_URL)
  await page.evaluate((n) => localStorage.setItem('nook.name.v1', n), name)
  await page.reload()
  await page.waitForSelector(HOME)
  return page
}

/** Runs in the page: every faint piece of text or icon on screen now. */
function audit() {
  const canvas = document.createElement('canvas')
  canvas.width = canvas.height = 1
  const ctx = canvas.getContext('2d', { willReadFrequently: true })
  const memo = new Map()
  const rgba = (css) => {
    if (memo.has(css)) return memo.get(css)
    ctx.clearRect(0, 0, 1, 1)
    ctx.fillStyle = 'rgba(0, 0, 0, 0)'
    ctx.fillStyle = css
    ctx.fillRect(0, 0, 1, 1)
    const [r, g, b, a] = ctx.getImageData(0, 0, 1, 1).data
    const out = { r, g, b, a: a / 255 }
    memo.set(css, out)
    return out
  }
  const over = (top, under) => ({
    r: top.r * top.a + under.r * (1 - top.a),
    g: top.g * top.a + under.g * (1 - top.a),
    b: top.b * top.a + under.b * (1 - top.a),
    a: 1,
  })
  const lum = ({ r, g, b }) => {
    const f = (v) => {
      const c = v / 255
      return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4
    }
    return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b)
  }
  const ratio = (x, y) => {
    const [a, b] = [lum(x), lum(y)].sort((p, q) => q - p)
    return (a + 0.05) / (b + 0.05)
  }
  const hex = ({ r, g, b }) => '#' + [r, g, b].map((v) => Math.round(v).toString(16).padStart(2, '0')).join('')
  const name = (el) => {
    const parts = []
    for (let e = el; e && e !== document.body && parts.length < 3; e = e.parentElement) {
      const cls = [...e.classList].filter((c) => !/^(row|grow|truncate|tiny|faint|hidden)$/.test(c)).slice(0, 2)
      parts.unshift(e.tagName.toLowerCase() + cls.map((c) => '.' + c).join(''))
    }
    return parts.join(' > ')
  }
  /** What is behind el, as one colour, or null when a picture or a gradient is in it. */
  const behind = (el) => {
    const layers = []
    let fade = 1
    for (let e = el; e; e = e.parentElement) {
      const cs = getComputedStyle(e)
      fade *= Number(cs.opacity)
      if (cs.backgroundImage !== 'none' && !/^url\("?data:image\/svg/.test(cs.backgroundImage)) return null
      if (e.tagName === 'VIDEO' || e.tagName === 'IMG' || e.tagName === 'CANVAS') return null
      const bg = rgba(cs.backgroundColor)
      if (bg.a > 0) layers.push(bg)
      if (bg.a >= 0.99) break
    }
    let colour = layers.length && layers[layers.length - 1].a >= 0.99 ? layers.pop() : rgba(getComputedStyle(document.documentElement).backgroundColor || '#fff')
    if (colour.a < 0.99) colour = { r: 255, g: 255, b: 255, a: 1 }
    for (const layer of layers.reverse()) colour = over(layer, colour)
    return { colour, fade }
  }
  const out = []
  const seen = new Set()
  const visible = (el) =>
    el.checkVisibility({ opacityProperty: true, visibilityProperty: true }) &&
    !el.closest('.tl-container, .note-copy, .twemoji, .leaving, [aria-hidden="true"] .sr-only, .sr-only, :disabled, [aria-disabled="true"], .hidden')
  const judge = (el, kind, rect, colourCss) => {
    if (rect.width < 2 || rect.height < 2 || rect.bottom < 0 || rect.top > innerHeight || rect.right < 0 || rect.left > innerWidth) return
    const back = behind(el)
    if (!back) return
    const fg = over({ ...rgba(colourCss), a: rgba(colourCss).a * back.fade }, back.colour)
    const cs = getComputedStyle(el)
    const size = parseFloat(cs.fontSize)
    const large = size >= 24 || (size >= 18.66 && Number(cs.fontWeight) >= 700)
    const need = kind === 'icon' ? 3 : large ? 3 : 4.5
    const r = ratio(fg, back.colour)
    if (r >= need) return
    const where = name(el)
    const key = `${kind}|${where}|${hex(fg)}|${hex(back.colour)}`
    if (seen.has(key)) return
    seen.add(key)
    const text = kind === 'icon' ? (el.closest('[aria-label]')?.getAttribute('aria-label') ?? '(icon)') : el.textContent.trim().slice(0, 40)
    out.push({ kind, where, text, ratio: Math.round(r * 100) / 100, need, fg: hex(fg), bg: hex(back.colour) })
  }
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT)
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    if (!node.data.trim()) continue
    const el = node.parentElement
    if (!el || !visible(el) || /^(SCRIPT|STYLE|TEXTAREA|OPTION)$/.test(el.tagName)) continue
    const range = document.createRange()
    range.selectNodeContents(node)
    judge(el, 'text', range.getBoundingClientRect(), getComputedStyle(el).color)
  }
  for (const svg of document.querySelectorAll('svg.icon')) {
    if (!visible(svg)) continue
    // The colour is on the shapes inside it: their stroke, or their fill when they have none.
    const shape = svg.querySelector('path, circle, rect, line, polyline, polygon, ellipse') ?? svg
    const cs = getComputedStyle(shape)
    const paint = cs.stroke !== 'none' ? cs.stroke : cs.fill !== 'none' ? cs.fill : cs.color
    judge(svg, 'icon', svg.getBoundingClientRect(), paint)
  }
  return out
}

/** Looks at the page, then again with the pointer on each picked row, as a hover changes them. */
async function look(page, state) {
  await lookNow(page, state)
  const picked = page.locator('.rail-item.on:visible')
  for (let i = 0; i < Math.min(await picked.count(), 4); i++) {
    if (!(await picked.nth(i).hover({ timeout: 2000 }).then(() => true, () => false))) continue
    await lookNow(page, `${state}, the pointer on a picked row`)
  }
  await page.mouse.move(1, 1)
}

/** Looks at the page in light and in dark, and keeps what is too faint. */
async function lookNow(page, state) {
  for (const theme of ['light', 'dark']) {
    await page.evaluate((t) => {
      document.documentElement.dataset.theme = t
    }, theme)
    // Long enough for what fades in on a hover to be all the way in.
    await page.waitForTimeout(600)
    for (const f of await page.evaluate(audit)) {
      const key = `${theme}|${f.kind}|${f.where}|${f.fg}|${f.bg}`
      if (!found.has(key)) found.set(key, { theme, state, ...f })
    }
  }
}

try {
  const alice = await person('Alice')
  await makeSpace(alice, 'Contrast')
  const box = '[aria-label="Write a message"]'
  await alice.waitForSelector(box)
  const bob = await person('Bob')
  const space = alice.url()
  await bob.goto(space)
  await bob.waitForSelector(box)
  await bob.fill(box, 'hello there @Alice')
  await bob.keyboard.press('Enter')
  await alice.fill(box, 'hi Bob, this is **bold** and a `code` bit, and a link https://example.org')
  await alice.keyboard.press('Enter')
  await alice.waitForTimeout(800)
  await look(alice, 'a channel, with messages')

  // A second channel with news in it, while Alice is somewhere else.
  await bob.fill(box, '/dm Alice are you there?')
  await bob.keyboard.press('Enter')
  await bob.waitForTimeout(800)
  await look(bob, 'a direct message open')

  await alice.click('button.space-title-button')
  await look(alice, 'the space menu')
  await alice.keyboard.press('Escape')

  // A channel with news in it, while Alice reads another.
  await alice.click('button[aria-label="Make a text channel"]')
  await answer(alice, 'dev')
  await alice.waitForTimeout(800)
  await bob.goto(space)
  await bob.waitForSelector(box)
  await bob.click('.rail-item:has-text("general")')
  await bob.fill(box, 'news in general')
  await bob.keyboard.press('Enter')
  await alice.waitForTimeout(1000)
  await look(alice, 'another channel open, news in general')
  await alice.click('.rail-item:has-text("general")')

  await alice.click('button.space-title-button')
  await alice.click('.menu-item:has-text("Invite")')
  await alice.waitForTimeout(600)
  await look(alice, 'the invite window')
  await alice.keyboard.press('Escape')

  for (const tab of ['overview', 'channels', 'levels', 'members', 'soundboard', 'webhooks', 'danger']) {
    await openSpaceSettings(alice, tab).catch(() => undefined)
    await alice.waitForTimeout(400)
    await look(alice, `space settings: ${tab}`)
    await closeSettings(alice).catch(() => alice.keyboard.press('Escape'))
  }

  await alice.click('.chat-row .chat-text >> nth=0', { button: 'right' })
  await look(alice, 'a message menu')
  await alice.keyboard.press('Escape')

  await alice.click('.rail-person:has-text("Bob")', { button: 'right' }).catch(() => undefined)
  await look(alice, 'a person menu')
  await alice.keyboard.press('Escape')

  await alice.click('button[aria-label="Make a note"]')
  await answer(alice, 'Plans')
  await alice.waitForSelector('.note-view:not(.hidden)')
  await alice.fill('.note-source', '# Plans\n\nSome **words** and a [link](https://example.org).\n\n- one\n- two')
  await bob.goto(space)
  await bob.click('.rail-item:has-text("Plans")')
  await bob.waitForSelector('.note-view:not(.hidden)')
  await bob.locator('.note-source').evaluate((el) => (el.focus(), el.setSelectionRange(5, 12)))
  await bob.locator('.note-source').dispatchEvent('select')
  await alice.waitForTimeout(800)
  await look(alice, 'a note open, with somebody else in it')

  await alice.click('.voice-channel .rail-item:has-text("lounge")')
  await alice.waitForSelector('.voice-bar:not(.hidden)', { timeout: 15_000 })
  await alice.click('button[aria-label="Share screen"]')
  await alice.waitForTimeout(1500)
  await look(alice, 'in voice, sharing the screen')
  await bob.click('.rail-item:has-text("general")')
  await poll(async () => (await bob.locator('.live-badge, .pill.live').count()) > 0, 10_000)
  await look(bob, 'somebody else sharing')
  await bob.click('.live-badge').catch(() => undefined)
  await bob.waitForTimeout(1500)
  await look(bob, 'watching a shared screen')

  // Home, with the direct message on and off.
  await alice.click('button[aria-label="Home"]').catch(() => alice.goto(APP_URL))
  await alice.waitForTimeout(800)
  await look(alice, 'Home')
  await alice.click('.home-grid-shell .rail-item, .dm-row >> nth=0').catch(() => undefined)
  await alice.waitForTimeout(800)
  await look(alice, 'Home, a direct message open')

  for (const tab of ['profile', 'voice', 'notifications', 'reactions', 'devices', 'servers']) {
    await openSettingsTab(alice, tab).catch(() => undefined)
    await alice.waitForTimeout(400)
    await look(alice, `settings: ${tab}`)
  }

  const phone = await person('Phil', 420)
  await phone.goto(space)
  await phone.waitForTimeout(2000)
  await look(phone, 'a phone')
  await phone.fill(box, '/dm Alice hi from my phone').catch(() => undefined)
  await phone.keyboard.press('Enter')
  await phone.waitForTimeout(1200)
  await look(phone, 'a phone, a direct message open')
} finally {
  await browser.close()
}

const list = [...found.values()].sort((a, b) => a.ratio / a.need - b.ratio / b.need)
mkdirSync(new URL('../test-output/', import.meta.url), { recursive: true })
writeFileSync(OUT, JSON.stringify(list, null, 2))
for (const f of list) {
  console.log(`${f.ratio.toFixed(2).padStart(5)} / ${f.need}  ${f.theme.padEnd(5)} ${f.kind.padEnd(4)} ${f.where}  "${f.text}"  ${f.fg} on ${f.bg}  [${f.state}]`)
}
console.log(`\n${list.length} too faint. All of it is in test-output/contrast.json.`)
