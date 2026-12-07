// Runs before any of Nook's own code: just enough of a browser for the log and the crypto.
import { createRequire as __nookCreateRequire } from 'node:module'
const require = __nookCreateRequire(import.meta.url)
;(() => {
  const g = globalThis
  const noop = () => {}
  if (!g.window) g.window = g
  if (!g.addEventListener) g.addEventListener = noop
  if (!g.removeEventListener) g.removeEventListener = noop
  if (!g.dispatchEvent) g.dispatchEvent = () => true
  if (!g.document) {
    g.document = { hidden: true, visibilityState: 'hidden', addEventListener: noop, removeEventListener: noop }
  }
  const memoryStorage = () => {
    const m = new Map()
    return {
      getItem: (k) => (m.has(String(k)) ? m.get(String(k)) : null),
      setItem: (k, v) => void m.set(String(k), String(v)),
      removeItem: (k) => void m.delete(String(k)),
      clear: () => m.clear(),
      key: (i) => [...m.keys()][i] ?? null,
      get length() {
        return m.size
      },
    }
  }
  // Node 22 has a localStorage getter that warns and throws without a file: replace it.
  Object.defineProperty(g, 'localStorage', { value: memoryStorage(), configurable: true, writable: true })
  Object.defineProperty(g, 'sessionStorage', { value: memoryStorage(), configurable: true, writable: true })
})()
// stdout carries the MCP protocol: anything Nook's own code logs goes to stderr.
console.log = console.info = console.debug = console.warn = console.error.bind(console)
