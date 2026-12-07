// Bundles the MCP server and the parts of Nook it uses into one file: dist/nook-mcp.mjs.
import { build } from 'esbuild'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const here = path.dirname(fileURLToPath(import.meta.url))

// Nook's verify pool starts page workers. Node has none, so it takes a plain loop in its place.
const nodeOnly = {
  name: 'nook-node',
  setup(b) {
    b.onResolve({ filter: /\/verify-pool$/ }, () => ({ path: path.join(here, 'src/verify-pool.ts') }))
  },
}

await build({
  entryPoints: [path.join(here, 'src/index.ts')],
  outfile: path.join(here, 'dist/nook-mcp.mjs'),
  bundle: true,
  platform: 'node',
  format: 'esm',
  target: 'node20',
  // The web app reads its server from Vite's env. The bot takes it from the invite or NOOK_SERVER.
  define: { 'import.meta.env': '{}' },
  banner: { js: `#!/usr/bin/env node\n${fs.readFileSync(path.join(here, 'src/banner.js'), 'utf8')}` },
  nodePaths: [path.join(here, 'node_modules'), path.join(here, '../node_modules')],
  plugins: [nodeOnly],
  logLevel: 'warning',
  legalComments: 'none',
})
fs.chmodSync(path.join(here, 'dist/nook-mcp.mjs'), 0o755)
console.log('built mcp/dist/nook-mcp.mjs')
