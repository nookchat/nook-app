import { shareBase } from '../room'
import { loadIdentity } from '../store/identity'
import { newSpaceServer } from '../store/server-spaces'
import { copyText, h } from './dom'
import { icon } from './icons'
import { card, note } from './settings-shell'
import { toast } from './toast'

/** Where the site keeps the MCP server: one file, built with the site (npm run build:mcp). */
export function mcpFileUrl(): string {
  return new URL('nook-mcp.mjs', shareBase()).href
}

/**
 * Gets the newest MCP server, and writes your key as its owner: Claude then shows in Nook as
 * your AI agent, and you can change its picture.
 */
export function mcpUpdateCommand(owner = loadIdentity().pubkey): string {
  return [
    `mkdir -p ~/.nook-mcp && curl -fsSL ${mcpFileUrl()} -o ~/.nook-mcp/nook-mcp.mjs`,
    `printf '%s' ${owner} > ~/.nook-mcp/owner`,
  ].join(' && ')
}

/**
 * The one command that puts the MCP server on this computer and adds it to Claude Code. The
 * server for an invite with no server in it is the one new spaces go to here.
 */
export function mcpCommand(server = newSpaceServer(), owner = loadIdentity().pubkey): string {
  const env = server ? ` --env NOOK_SERVER=${server}` : ''
  return [mcpUpdateCommand(owner), `claude mcp add nook --scope user${env} -- node ~/.nook-mcp/nook-mcp.mjs`].join(' && ')
}

function copyBlock(text: string): HTMLElement {
  const button = h('button', { class: 'small' }, [icon('copy', 13), 'Copy'])
  button.addEventListener('click', async () => {
    if (!(await copyText(text))) toast('Could not copy.', 'warn')
  })
  return h('div', { class: 'stack tight' }, [h('pre', { class: 'code-block', text }), h('div', { class: 'row' }, [button])])
}

const step = (n: number, title: string, ...children: (Node | null)[]): HTMLElement =>
  h('div', { class: 'claude-step' }, [
    h('span', { class: 'claude-step-n', text: String(n) }),
    h('div', { class: 'stack tight grow' }, [h('span', { class: 'claude-step-title', text: title }), ...children]),
  ])

export function claudeSettings(): HTMLElement {
  return h('div', { class: 'stack settings-stack' }, [
    card(
      'Claude in your spaces',
      note(
        'Claude can read your channels, send messages, reply and react. It joins as its own member, named Claude, with a robot beside its name, so everybody sees what it wrote. It only goes in the spaces you invite it to.',
      ),
      step(
        1,
        'Add Nook to Claude',
        note('You need Claude Code and Node.js on your computer. Paste this in a terminal:'),
        copyBlock(mcpCommand()),
      ),
      step(
        2,
        'Invite Claude to a space',
        note('Open a space, choose Invite, and copy the link. Then tell Claude:'),
        copyBlock('Join my Nook space: <paste the invite link>'),
      ),
      step(
        3,
        'Ask it anything',
        note('For example: "Catch me up on #general", "Tell the crew I am 10 minutes late", or "React to Leo\'s last message with 🔥".'),
      ),
    ),
    card(
      'Added Claude before?',
      note('Paste this in a terminal to get the newest version. Then start a new Claude Code session. Claude shows as your AI agent, and you can change its picture from its profile.'),
      copyBlock(mcpUpdateCommand()),
    ),
    card(
      'Good to know',
      note('Claude keeps its own key in ~/.nook-mcp on your computer. Delete that folder to make it a new member.'),
      note('Kick Claude from a space, as you would anybody, to take it out.'),
      note('Its picture is yours to choose: open its profile and choose Change picture.'),
      note('It cannot join voice.'),
    ),
  ])
}
