// Makes native/crates/nook-desktop/src/emoji_data.rs from the web app's emoji list
// (src/ui/emoji.ts), so both apps offer the same emoji with the same words to find them.
// Run from the repo: node native/tools/emoji-data.mjs
import { readFileSync, writeFileSync } from 'node:fs'

const src = readFileSync('src/ui/emoji.ts', 'utf8')
const start = src.indexOf('const GROUPS: EmojiGroup[] = [')
let depth = 0
let end = -1
for (let i = src.indexOf('[', start + 'const GROUPS: EmojiGroup[] = '.length - 1); i < src.length; i++) {
  if (src[i] === '[') depth++
  else if (src[i] === ']' && --depth === 0) {
    end = i + 1
    break
  }
}
const groups = Function(`return ${src.slice(src.indexOf('[', start + 20), end)}`)()
const q = (s) => JSON.stringify(s)
let out = '//! Made by native/tools/emoji-data.mjs from src/ui/emoji.ts: change it there and run that.\n\n'
out += '/// Each group: its id, its name, the emoji on its tab, and its items, each "<emoji> <words>".\n'
out += 'pub const GROUPS: &[(&str, &str, &str, &[&str])] = &[\n'
for (const g of groups) {
  out += `    (${q(g.id)}, ${q(g.label)}, ${q(g.tab)}, &[\n`
  for (const item of g.items) out += `        ${q(item)},\n`
  out += '    ]),\n'
}
out += '];\n'
writeFileSync('native/crates/nook-desktop/src/emoji_data.rs', out)
console.log(groups.length, 'groups,', groups.reduce((n, g) => n + g.items.length, 0), 'emoji')
