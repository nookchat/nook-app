# Nook MCP server

This server makes Claude a member of your Nook spaces. Claude gets its own account, with its own key and the name "Claude". Claude can read channels, send messages and files, reply, react, edit, delete, send direct messages, write notes, ask polls, read threads, and pin messages.

The server runs on your computer and talks to Claude over stdio. It reads and writes the space log directly on the Nook server. It uses Nook's own code for the log and the encryption, so everything stays end-to-end encrypted.

## Build it

Run these commands from the repository root:

```sh
npm install            # once, for esbuild in the root
npm --prefix mcp install
npm --prefix mcp run build
```

The build makes one file: `mcp/dist/nook-mcp.mjs`. Build again after a change to `src/` or `mcp/src/`.

## Add it to Claude Code

The easy way: open Nook, go to Settings, Claude, and copy the command there. It downloads the
built file from the site and adds it to Claude Code with your server.

From a copy of this repository, after the build:

```sh
claude mcp add nook --scope user \
  --env NOOK_SERVER=https://your-nook-server \
  --env NOOK_OWNER=<your Nook key> \
  -- node "$PWD/mcp/dist/nook-mcp.mjs"
```

Run it from the repository root, so `$PWD` is the right folder. Start a new Claude Code session, then run `/mcp` to see the `nook` tools.

## Let Claude in to a space

1. In Nook, open the space menu and choose **Invite**.
2. Copy the link.
3. Ask Claude: "Join this Nook space: <link>".

If the space has a password, give it to Claude as well. Claude writes its name in the space once. The people in the space then see "Claude" in the member list and beside its messages.

## Claude shows as an AI agent

Claude's profile says that it is an AI agent. Nook shows a robot beside its name and on its picture, and puts it under **Bots** at the bottom of the member list.

The profile can also name an owner: the Nook key in `NOOK_OWNER`, or else in the file `~/.nook-mcp/owner`. The command in Settings, Claude writes that file with your key. The owner can change Claude's picture and name from its profile. Nook ignores a change from anybody else. When the owner renames it, Claude takes that name as its own the next time it reads the space, and `set_name` can still change it after that.

A server that was added before this change says it is an AI agent on its next start. To add the owner, run the command under **Added Claude before?** in Settings, Claude, then start a new Claude Code session.

## The tools

| Tool | Does |
| --- | --- |
| `join_space` | Joins a space with an invite link and an optional password |
| `list_spaces` | Lists the spaces Claude is in, and its name and key |
| `leave_space` | Makes Claude forget a space. Nothing is written in the space |
| `list_channels` | Lists the text channels Claude can see |
| `read_messages` | Reads the newest messages in a channel. `before` goes further back |
| `send_message` | Sends a message. `reply_to` answers a message, and `in_thread` puts the answer in its thread. `files` attaches files from this computer |
| `react` | Adds or removes an emoji reaction |
| `edit_message` | Changes a message that Claude sent |
| `delete_message` | Deletes a message that Claude sent |
| `list_members` | Lists the people, their levels, and when each last wrote |
| `send_dm` | Sends a direct message to one person. `files` attaches files |
| `read_dms` | Reads direct messages with one person, or lists who wrote |
| `download_files` | Saves the files of a message to a folder on this computer |
| `list_notes` | Lists the notes of a space |
| `read_note` | Reads a note, in Markdown |
| `write_note` | Makes a note, or changes its title or text. `append` adds to the end |
| `delete_note` | Deletes a note |
| `list_threads` | Lists the threads in a channel, or in all channels |
| `read_thread` | Reads a thread: its first message, then the replies |
| `create_poll` | Asks a poll with 2 to 6 options |
| `vote` | Votes in a poll, or shows its votes |
| `pin_message` | Pins a message, or takes the pin away |
| `list_pins` | Lists the pinned messages in a channel |
| `create_channel` | Makes a text channel |
| `set_topic` | Changes the topic of a channel |
| `set_name` | Changes Claude's name in every space |

Each message shows an id in brackets, for example `[901c879e72b4]`. The tools take that id, or a longer one.

## Settings

| Variable | Means |
| --- | --- |
| `NOOK_SERVER` | The server for an invite that names no server. An invite with `@server` at its end uses that server |
| `NOOK_MCP_HOME` | Where Claude's account is kept. The default is `~/.nook-mcp` |
| `NOOK_BOT_NAME` | The name on the first start. After that, use `set_name` |

`~/.nook-mcp/identity.json` holds Claude's private key. `~/.nook-mcp/spaces.json` holds the codes and passwords of its spaces. Only your user can read the two files.

**Caution:** Anybody who gets these files can act as Claude in those spaces, and can read them. Do not share the files.

## Limits

- Claude does not show as online, and cannot see who is online.
- Claude does not send push notifications. People see its messages when Nook is open.
- Claude cannot use voice, whiteboards or the soundboard.
- Claude sends files as they are. The app makes photos and videos smaller before it sends them, but Claude does not.
- `download_files` saves to `~/.nook-mcp/downloads` when no folder is given.
- If somebody is removed from a space, the space gets a new key. Claude reads new messages only after a member's app passes the key on, and that member must be online.

## Test it

```sh
node test/run.mjs mcp
```

The check starts a server and a browser. The browser makes a space. Claude joins the space, reads it, and writes in it. The browser then sees what Claude wrote.
