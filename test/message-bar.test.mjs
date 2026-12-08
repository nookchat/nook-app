import { APP_URL, check, FAKE_MEDIA, finish, launch, makeSpace, stoppedEarly } from './harness.mjs'

// A message's bar starts with the three emoji you used last and the full picker, and ends with
// the pin. A reply shows the styles of what it answers. Search draws each message as the log
// does, and its chips keep it to one kind of message.
const browser = await launch({ args: FAKE_MEDIA })
const BOX = '[aria-label="Write a message"]'
const SEARCH = 'input[aria-label="Search this space"]'

async function say(page, text) {
  await page.click(BOX)
  await page.keyboard.type(text)
  await page.keyboard.press('Enter')
  await page.waitForTimeout(320)
}

const barOf = (page, index) =>
  page.evaluate((i) => {
    const bar = document.querySelectorAll('.chat-row')[i]?.querySelector('.chat-actions')
    return [...(bar?.querySelectorAll('button') ?? [])].map((b) => b.getAttribute('aria-label'))
  }, index)

try {
  const page = await browser.newPage({ viewport: { width: 1400, height: 900 } })
  await page.goto(APP_URL)
  await makeSpace(page, 'Bar')
  await page.waitForSelector(BOX)
  await page.evaluate(() => localStorage.removeItem('nook.emoji.v1'))

  await say(page, 'Some **bold** words and `code`')
  await page.locator('.chat-row').nth(0).hover()
  await page.waitForSelector('.chat-actions-emoji')
  const bar = await barOf(page, 0)
  check(
    'the bar starts with three emoji, then the picker',
    bar.slice(0, 3).every((l) => l?.startsWith('React with')) && bar[3] === 'Add reaction',
    bar.join(' | '),
  )
  const pinAt = bar.indexOf('Pin')
  check('the pin comes after reply, thread and edit', pinAt > bar.indexOf('Edit') && pinAt > bar.indexOf('Reply'), bar.join(' | '))
  check('and only delete is after the pin', bar.slice(pinAt + 1).join() === 'Delete', bar.join(' | '))

  await page.click('.chat-row >> nth=0 >> button[aria-label="React with 🔥"]')
  await page.waitForSelector('.chat-reacts .chat-react:not(.add)')
  const reacted = await page.$$eval('.chat-react:not(.add)', (els) => els.map((e) => e.textContent.trim()))
  check('one click on an emoji in the bar reacts', reacted.join() === '🔥 1', reacted.join())

  // A message after it: its bar puts the emoji used last first.
  await say(page, 'Another one')
  await page.locator('.chat-row').nth(1).hover()
  await page.waitForSelector('.chat-row >> nth=1 >> .chat-actions-emoji')
  const next = await barOf(page, 1)
  check('the emoji used last is first in the bar', next[0] === 'React with 🔥', next.join(' | '))

  // A reply quotes the message with its styles.
  await page.locator('.chat-row').nth(0).hover()
  await page.click('.chat-row >> nth=0 >> button[aria-label="Reply"]')
  const pending = await page.$eval('.chat-replying-quote', (el) => ({
    bold: el.querySelector('strong')?.textContent,
    code: el.querySelector('code')?.textContent,
    text: el.textContent,
  }))
  check('the reply bar shows the message styled', pending.bold === 'bold' && pending.code === 'code', JSON.stringify(pending))
  await page.keyboard.type('An answer')
  await page.keyboard.press('Enter')
  await page.waitForSelector('.chat-reply')
  const quote = await page.$eval('.chat-reply', (el) => ({
    bold: el.querySelector('strong')?.textContent,
    code: el.querySelector('code')?.textContent,
    stars: el.textContent.includes('**'),
  }))
  check('and so does the reply in the log', quote.bold === 'bold' && quote.code === 'code' && !quote.stars, JSON.stringify(quote))

  // Search: a picture link and a plain message, then the chips.
  await say(page, 'look https://example.com/cat.png')
  await page.click('button[aria-label="Search"]')
  await page.waitForSelector('.search-kinds')
  check('the search chips show as soon as the box opens', (await page.$$('.search-kind')).length >= 6)
  const opened = await page.evaluate(() => ({
    on: document.querySelector('.search-kind.on')?.textContent,
    cards: document.querySelectorAll('.search-card').length,
    first: document.querySelector('.search-card .chat-text')?.textContent,
  }))
  check('it opens on All, with the latest messages in it', opened.on === 'All' && opened.cards === 4 && opened.first?.startsWith('look'), JSON.stringify(opened))

  // from: and the start of a name offers the person; picking them puts their whole name in, as a tag.
  const me = await page.evaluate(() => localStorage.getItem('nook.name.v1'))
  await page.fill(SEARCH, '')
  await page.click(SEARCH)
  await page.keyboard.type(`from:${me.slice(0, 4)}`)
  await page.waitForSelector('.mention-pop .mention-option')
  await page.keyboard.press('Enter')
  await page.waitForTimeout(350)
  const tagged = await page.evaluate(() => ({
    value: document.querySelector('input[aria-label="Search this space"]').value,
    tag: document.querySelector('.search-box .field-mark')?.textContent,
    cards: document.querySelectorAll('.search-card').length,
  }))
  check('a picked name goes in whole, spaces and all', tagged.value === `from:${me} `, JSON.stringify(tagged))
  check('and shows as a tag, as a mention does', tagged.tag === me, JSON.stringify(tagged))
  check('and keeps to what they said', tagged.cards === 4, JSON.stringify(tagged))
  await page.fill(SEARCH, 'bold')
  await page.waitForTimeout(350)
  const found = await page.$$eval('.search-card', (els) =>
    els.map((e) => ({ bold: e.querySelector('.chat-text strong')?.textContent, mark: e.querySelector('mark.search-mark')?.textContent })),
  )
  check('a result is drawn as the log draws it, with the words marked', found.length >= 1 && found.some((f) => f.bold && f.mark === 'bold'), JSON.stringify(found))

  await page.fill(SEARCH, '')
  await page.click('.search-kind:text-is("Pictures")')
  await page.waitForTimeout(350)
  const pictures = await page.$$eval('.search-card .chat-text', (els) => els.map((e) => e.textContent))
  check('the Pictures chip keeps to the message with a picture', pictures.length === 1, JSON.stringify(pictures))
  await page.click('.search-kind:text-is("Text")')
  await page.waitForTimeout(350)
  const text = await page.$$eval('.search-card', (els) => els.length)
  check('the Text chip keeps to the messages of words alone', text === 3, String(text))
  await page.click('.search-kind:text-is("Files")')
  await page.waitForTimeout(350)
  const none = await page.$eval('.search-results', (el) => el.textContent)
  check('and the Files chip says when there is nothing', none.includes('Nothing matches'), none)
  await page.click('.search-kind:text-is("Text")')
  await page.waitForTimeout(350)
  await page.click('.search-card:has-text("Another one") .chat-text')
  await page.waitForTimeout(600)
  check('a click on a result goes to it, and closes the search', (await page.$$('.search-results:not(.hidden)')).length === 0)
  await page.click('button[aria-label="Search"]')
  await page.waitForSelector('.search-kind.on')
  check('a search opened again starts at All', (await page.textContent('.search-kind.on')) === 'All')
} catch (err) {
  stoppedEarly(err)
} finally {
  await browser.close()
  finish()
}
