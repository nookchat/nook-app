import { answer, APP_URL, check, FAKE_MEDIA, finish, HOME, launch, makeSpace, poll, stoppedEarly } from './harness.mjs'

// A note's own bar has its buttons: rename, who can see it, and delete, in Nook's own dialog. The list has no
// buttons, only a right click. A note kept to some levels is out of sight for everybody else.
const browser = await launch({ args: FAKE_MEDIA })
const BOX = '[aria-label="Write a message"]'

async function person(name) {
  const page = await (await browser.newContext({ viewport: { width: 1280, height: 820 } })).newPage()
  await page.goto(APP_URL)
  await page.evaluate((n) => localStorage.setItem('nook.name.v1', n), name)
  await page.reload()
  await page.waitForSelector(HOME)
  return page
}

const noteTitles = (page) => page.evaluate(async () => {
  const { spaces } = await import('/src/space/registry.ts')
  return spaces.all()[0].chat.notes().map((n) => n.title)
})

try {
  const alice = await person('Alice')
  await makeSpace(alice, 'notes')
  await alice.waitForSelector(BOX)
  const bob = await person('Bob')
  await bob.goto(alice.url())
  await bob.waitForSelector(BOX)

  check('no channel in the list has a button of its own', (await alice.locator('.rail-row .person-more').count()) === 0)

  await alice.click('button[aria-label="Make a note"]')
  await answer(alice, 'Plans')
  await alice.waitForSelector('.note-view:not(.hidden)')
  const lit = () => alice.locator('.rail-left .rail-item.on').allTextContents()
  // The list is drawn once the click that opened the note is in: a moment after.
  await alice
    .waitForFunction(() => [...document.querySelectorAll('.rail-left .rail-item.on')].map((e) => e.textContent.trim()).join('|') === 'Plans', null, { timeout: 3000 })
    .catch(() => undefined)
  check('only the note is lit in the list, not the channel as well', (await lit()).map((t) => t.trim()).join('|') === 'Plans', (await lit()).join('|'))
  check('the note shows the markdown and how it reads, with no toggle', (await alice.locator('.note-modes').count()) === 0 && (await alice.locator('.note-reader').isVisible()))
  check('Bob sees a note open to everybody', await poll(async () => (await noteTitles(bob)).includes('Plans'), 10_000))
  check('the note in the list has no button of its own', (await alice.locator('.rail-row .person-more').count()) === 0)

  // Two people write in the note at once: both keep what they wrote, and the cursor stays put.
  const source = '.note-source'
  const textOf = (page) => page.locator(source).inputValue()
  await bob.click('.rail-item:has-text("Plans")')
  await bob.waitForSelector('.note-view:not(.hidden)')
  await alice.fill(source, 'one\ntwo\nthree')
  await alice.locator(source).blur()
  check('Bob sees what Alice wrote', await poll(async () => (await textOf(bob)) === 'one\ntwo\nthree', 10_000), await textOf(bob))
  await alice.locator(source).evaluate((el) => (el.focus(), el.setSelectionRange(3, 3)))
  await bob.locator(source).evaluate((el) => (el.focus(), el.setSelectionRange(13, 13)))
  await Promise.all([alice.keyboard.type(' alpha', { delay: 40 }), bob.keyboard.type(' omega', { delay: 40 })])
  const both = 'one alpha\ntwo\nthree omega'
  check('both keep what they wrote, at once', await poll(async () => (await textOf(alice)) === both && (await textOf(bob)) === both, 10_000), `${JSON.stringify(await textOf(alice))} / ${JSON.stringify(await textOf(bob))}`)
  check('the note in the log has both', await poll(async () => (await alice.evaluate(async () => {
    const { spaces } = await import('/src/space/registry.ts')
    return spaces.all()[0].chat.notes()[0].text
  })) === both, 10_000))
  await alice.keyboard.type('!')
  check("Alice's cursor stayed in her own words", await poll(async () => (await textOf(bob)).startsWith('one alpha!\n'), 10_000), await textOf(bob))

  // Each sees the other in the note: a face in the bar, and a cursor with a name in the text.
  check('Bob sees Alice in the bar', await poll(async () => (await bob.locator('.note-people .avatar').count()) === 1, 10_000))
  check('Alice sees Bob in the bar', await poll(async () => (await alice.locator('.note-people .avatar').count()) === 1, 10_000))
  const caretLine = (page) =>
    page.evaluate(() => {
      const caret = document.querySelector('.note-caret')
      const box = document.querySelector('.note-source')
      if (!caret || !box) return -1
      const style = getComputedStyle(box)
      const top = new DOMMatrix(getComputedStyle(caret).transform).m42 - parseFloat(style.paddingTop)
      return Math.round(top / parseFloat(style.lineHeight))
    })
  check("Bob sees Alice's cursor on her line, the first", await poll(async () => (await caretLine(bob)) === 0, 10_000), String(await caretLine(bob)))
  check("Alice sees Bob's cursor on his line, the third", await poll(async () => (await caretLine(alice)) === 2, 10_000), String(await caretLine(alice)))
  check("the cursor has the writer's name", await poll(async () => (await bob.locator('.note-caret .note-flag').textContent().catch(() => '')) === 'Alice', 5000))
  await alice.locator(source).evaluate((el) => el.setSelectionRange(4, 9))
  await alice.locator(source).dispatchEvent('select')
  check("Bob sees what Alice selected", await poll(async () => (await bob.locator('.note-pick').count()) >= 1, 10_000))
  await alice.click('.rail-item:has-text("general")')
  check('Alice leaves the note, and Bob no longer sees her in it', await poll(async () => (await bob.locator('.note-people .avatar').count()) === 0 && (await bob.locator('.note-caret').count()) === 0, 10_000))
  await alice.click('.rail-item:has-text("Plans")')
  await alice.waitForSelector('.note-view:not(.hidden)')

  const tools = await alice.locator('.note-tools button').evaluateAll((b) => b.map((x) => x.getAttribute('aria-label')))
  check('the note bar has rename, who can see it, and delete', tools.length === 3 && tools[0] === 'Rename' && tools.at(-1) === 'Delete the note', tools.join(' | '))
  check('the name is shown once, at the top', (await alice.locator('.note-bar input').count()) === 0 && (await alice.locator('.channel-name').textContent()).includes('Plans'))

  await alice.click('.note-tools button[aria-label="Rename"]')
  await answer(alice, 'Secret plans')
  check('rename, in a dialog, changes the name at the top', await poll(async () => (await alice.locator('.channel-name').textContent()).includes('Secret plans'), 5000))
  check('the new name reaches Bob', await poll(async () => (await noteTitles(bob)).includes('Secret plans'), 10_000))

  await alice.click('.note-tools button[aria-label^="Who can see it"]')
  await alice.click('.pick-row:has-text("Moderator")')
  await alice.click('.ask-modal button:has-text("Save")')
  check('kept to Moderators, Bob no longer sees it', await poll(async () => !(await noteTitles(bob)).includes('Secret plans'), 10_000))
  check('its maker still does', (await noteTitles(alice)).includes('Secret plans'))
  check('the list shows no lock beside its name', (await alice.locator('.rail-row:has-text("Secret plans") .icon').count()) === 1)

  await alice.click('.note-tools button[aria-label="Delete the note"]')
  await alice.waitForSelector('.confirm-modal')
  check('delete asks in Nook\'s own dialog, with Cancel focused', await alice.evaluate(() => document.activeElement?.textContent === 'Cancel'))
  await alice.keyboard.press('Escape')
  check('escape keeps the note', (await noteTitles(alice)).includes('Secret plans'))
  await alice.click('.note-tools button[aria-label="Delete the note"]')
  await alice.click('.confirm-modal button:has-text("Delete")')
  check('delete, in the note, takes it away', await poll(async () => (await noteTitles(alice)).length === 0, 10_000))
  check('back in the channel, only the channel is lit', await poll(async () => (await lit()).map((t) => t.trim()).join('|') === '#general' || (await lit()).map((t) => t.trim()).join('|') === 'general', 5000), (await lit()).join('|'))
} catch (err) {
  stoppedEarly(err)
} finally {
  await browser.close()
}
finish()
