// Draws the page about Nook (src/ui/landing.ts) at build time, as HTML for index.html. Somebody
// not signed in sees it on the first paint, with no loading screen, and the app puts the live page
// in its place when it starts (public/boot-start.js, src/ui/boot.ts). The page is drawn in
// happy-dom, a DOM in Node, from the same code the browser runs, so the two match.
import { GlobalRegistrator } from '@happy-dom/global-registrator'
import { createServer } from 'vite'

const root = new URL('..', import.meta.url).pathname

/** The page as welcome() shows it: the landing in the welcome card, marked so it shows only when wanted. */
export async function drawLanding() {
  // A browser that names no system: the download button says Download, and the app names the system.
  GlobalRegistrator.register({
    url: 'https://www.nookchat.app/',
    width: 1280,
    height: 860,
    settings: { navigator: { userAgent: 'Mozilla/5.0 (Nook build)' } },
  })
  const server = await createServer({
    root,
    server: { middlewareMode: true, hmr: false, ws: false },
    appType: 'custom',
    logLevel: 'error',
    optimizeDeps: { noDiscovery: true, include: [] },
  })
  try {
    const { landing } = await server.ssrLoadModule('/src/ui/landing.ts')
    const page = landing({ start() {}, signIn() {} })
    return `<main class="welcome on-landing nook-prerender"><div class="welcome-card">${page.outerHTML}</div></main>`
  } finally {
    await server.close()
    await GlobalRegistrator.unregister()
  }
}

if (process.argv[1] === new URL(import.meta.url).pathname) {
  const html = await drawLanding()
  console.log(`${html.length} characters`)
  console.log(html.slice(0, 600))
}
