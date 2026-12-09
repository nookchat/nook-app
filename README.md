# Nook

**[nookchat.app](https://www.nookchat.app)**

Chat, voice and screen share, in spaces that live on Nook servers. Anybody
can run a server from the Docker image in `server/`, and a few people can join
theirs into a cluster, so a space keeps going when one of them is down.
Everything is encrypted on the device that wrote it: a server keeps and passes
on what it cannot read.

## A space

A **space** is a code. Inside it are text channels, voice channels, and the
people in it. A screen is shared from a voice channel, the way every chat app
with voice does it.

```
┌─────────────────┬──────────────────────────────┬──────────┐
│ NS Space name ▾ │ # general          ⌕   ☺☺    │ Here · 3 │
│ # general       │ ┌──────────────────────────┐ │ ● Ada    │
│ # dev           │ │ a shared screen, if any  │ │ ● Grace  │
│ 🔈 lounge       │ └──────────────────────────┘ │ ● Linus  │
│   Ada  LIVE     │ chat                         │          │
│ [mic][⧉][✕]     │                              │          │
│ You      ⚙      │ [say something]              │          │
└─────────────────┴──────────────────────────────┴──────────┘
```

- **The switcher** is the space name at the top left. Press it for Home,
  every space you are in, and making or joining one, with this space's own
  actions under them: Invite people, Space settings, Leave space. A dot on it
  says there is news in another space, and a red count says somebody
  mentioned you or sent you a direct message.
- **New space** takes steps, as making an account does: a starting point,
  then the space's name, a picture if you want one, and a password if you
  want one. A starting point is from scratch (general and lounge) or a
  template: Friends, Gaming group, Study group, Club or community, Work or
  project team, Creator community or Family. Each template makes its text and
  voice channels in order, with a topic each, a Media only channel for
  photos or clips, a No talking stage where it fits, and a starter note for
  some (`src/space/templates.ts`). The owner changes all of it later.
  `node test/templates.test.mjs` makes a Study group and a space from scratch.
- **Copy a Discord server**, the last starting point in New space, makes a
  space from a Discord server template link (in Discord: Server Settings,
  Server Template). A link pasted in Join does the same. The space takes the
  server's name, its roles as levels, with their colours and what they may
  do, and its channels in Discord's order, with their names, topics, NSFW,
  and who may see each. A stage channel, or a voice channel where @everyone
  may not speak, is No talking, and a media channel is Media only. Nook has
  no categories, so their channels follow each other in the same order. Nook's
  own general and lounge are open to all, so the welcome channel, or the
  first open one, takes their place. Messages and people do not come over:
  a template has neither. Discord sends a template to any page, so the page
  asks it straight, and the owner's device writes it all into the log, as if
  they had set it up by hand (`src/space/discord.ts`).
  `node test/discord.test.mjs` copies a made up server.
- **The first visit** asks for the name people will see, and a picture if you
  want one, before anything else, on the home page or on an invite. You can
  change both in Settings.
- **The tour**: I’m new first shows four slides, each with a picture drawn
  from the brand: what Nook is, what a space has, how what you write is
  sealed, and the three steps to a first conversation (`src/ui/tour.ts`).
  Next, Back, the dots, the arrow keys and a swipe go through it, and Skip
  goes straight to the name. On an invite, the last slide says you join.
  I have an account skips it.
- **Home** has your direct messages from every space, the way Discord does it.
  A direct message is still kept in the log of the space where you met, sealed
  so only the two of you can read it.
- **The space menu**, behind the space name, has Invite people, Settings, and
  Leave space.
- **Search** is an icon beside the people icon, and opens into a box. It
  comes before the actions in the channel head, such as the pinned messages.
- **Calls**: the phone in a direct conversation, or Call in somebody's menu,
  rings them wherever they are in the app. Only the two of you can be in it.
- **Voice keeps going** while you read another space, Home or Settings; the
  foot of the channels says where you are talking, with mute and leave. You
  are in one call at a time. Somebody joining makes a sound, and so does
  your own leave, but not somebody else's.
- **Voice**: click a voice channel to join it. The voice bar has the
  microphone, the camera, Share screen, and Leave. Somebody who is sharing has a LIVE badge
  in the voice channel, and a click on it watches them. A share that starts
  makes a sound, for whoever shares and for the others in their voice channel.
- **Channel order**: somebody whose level has Channels drags a text or voice
  channel to a new place, or uses Move up and Move down in its menu, and
  everybody sees that order. A channel made later goes at the end. Every
  device ignores an order from somebody without Channels.
- **NSFW channels**: somebody whose level has Channels picks Mark as NSFW in a
  text channel's menu. The channel has an NSFW tag, and every picture, video,
  GIF and link card picture in it is blurred until you click it. The click
  shows that message's pictures, for you only, and opens nothing else. Blur
  again, in the message's right click menu, hides them again. A notification
  from it never carries the picture.
- **Media only channels**: Media only, in the same menu, lets a message into
  the channel only with a picture, a video, a GIF, a drawing or a file. The
  channel has a picture in place of the #, and the box says what to share.
  Replies in a thread take words, and so does whoever has Channels. Every
  device keeps words alone out of sight, so a client that skips the box's
  check gets nowhere. What was said before the mark stays.
- **No talking**: in a voice channel's menu, No talking makes it a channel to
  listen in. Everybody's mic goes off by itself and stays off, and the mic
  button says why. The owner and whoever has Channels still talk. Every
  device plays the others at no volume, so a client that turns its own mic
  on is still not heard. The channel has a crossed out mic beside its name,
  and Let everybody talk takes it off.
- **Moving people**: somebody whose level has Move people (Admin and
  Moderator to start with) drags a person, from a voice channel or from the
  list of people, onto a voice channel, or picks one under Move to in their
  menu. Somebody in voice goes there; somebody who is not is asked to join,
  since a browser opens the microphone only on a click. Their own device
  checks the mover's level and that they may go in that channel.
- **Camera**: the camera button in the voice bar turns yours on, for the
  people in your voice channel and in a call. Each camera that is on in your
  channel is a tile in a row above the conversation, yours too, as a mirror.
  A call has a line for the camera from the start, so turning it on or off
  sets nothing up again. Leaving voice turns it off.
- **Menus and pickers stay in view**: one that would go off the window, or
  under the desktop app's title bar, is pushed back in, and one taller than
  the window scrolls (`src/ui/place.ts`).
- **Video controls** show while the pointer moves over a playing video or a
  stream, and go when it rests.
- **Files**: the clip in the box, a file dropped on the conversation, or one
  pasted in. Each is encrypted on your device with a key of its own before it
  goes up. Pictures show in the message and open full screen; videos show
  their first frame and play in place; anything else is a card with Save.
- **Markdown files** (.md, up to 2 MB) show the top of the file in the
  message, drawn as notes draw markdown, and a click opens the whole file in
  a reader with Save. The renderer makes elements, never HTML, so a file
  cannot run a script, style the page or load a picture from elsewhere.
  `node test/markdown-file.test.mjs` sends one with a script in it.
- **A mention** in a message is a click away from the person's profile.
- **Voice messages**: the microphone in the message box, where the send button is
  while the box is empty, records a message of five minutes at most. The bin throws it
  away and send sends it. It is a file like any other, so it is sealed on your device,
  and it shows as a play button with the time, not as a file.
- **Watching** is a choice. A share is offered in the strip above the
  conversation, and nothing is on your screen until you pick it. Pick two, and
  the stage splits. Close, or `Esc`, takes them all off.
- **Levels** say who runs a space. It starts with Owner (who made it), Admin,
  Moderator and Member, and Settings, Levels, makes more. Each level has a
  colour, and the names of its people are in that colour everywhere in the
  space; and each has what its people may do: channels, pins, deleting
  messages, removing and moving people, levels, and the space itself. Put
  somebody on a level in Space settings, Members, which lists everybody in
  the space with their level, for whoever may change levels or remove people. You change only
  the levels below yours, and you give nobody a power you do not have. Every
  device checks each change in the log, so a button is never the rule.
- **The list of people** on the right: a click, or a right click, on somebody
  opens what you can do about them. As Discord groups people by role,
  whoever is connected is under their level, the highest first, idle or
  away ones too, with a yellow dot. A plain member is under Online. Whoever
  is not connected at all, or is invisible, is under Offline, last.
- **Removing somebody** changes the key of the space, with no click. The
  code in the old invite still lets a person in, but what is written after
  the removal is sealed with a new key that only the people still in the
  space have. Somebody who joins later gets the new key from whoever is
  online, in a few seconds. See
  [Encryption in server/README.md](server/README.md#encryption).
- **Banning somebody** removes them, and closes the old invites. After a
  ban, the code alone lets nobody new in: nobody gives a newcomer the key,
  every device ignores what they write, and a signal under a key older than
  the ban's is not heard, so they are not seen as here and cannot join voice.
  Invite people then makes a link with a pass after the code
  (`K7M2-9QPT-VB2W~DES9NQ6YG1QSWNYN@...`). The pass is written to the log
  under the new key, so only the people in the space read it. A newcomer
  shows a hash of the pass and their own key, and the first device online
  that checks it gives them the key. Unban, in Space settings, Removed
  people, lets somebody back in with no new link.
- **Your status**: a press on your face and name at the foot of the channels
  picks Online, Idle, Do not disturb or Invisible, and a few words of your
  own. The others see the dot and the words in the list of people. Do not
  disturb stops notifications, pushes and the sounds for messages; a call
  still rings. Invisible puts you under Offline, but you
  still show in a voice channel you are in, and the other devices still
  hear from yours. The status follows you to every device.
- **Notes**: the bar of a note has Rename, Who can see it, Copy, and Delete.
  A note kept to some levels is out of sight for everybody else, and what
  they write to it is ignored. Its maker, the owner, and whoever can change
  channels always see it. It is hidden, not sealed apart: it is sealed with
  the space's key, as a channel kept to some levels is, so a changed app in
  the hands of anybody in the space could read it. The list of channels and
  notes has no buttons; a right click opens the actions.
  Several people can write in a note at once. A pause in the typing, or a
  second and a half of it, sends only what changed, as hunks against the
  version it was written from (`src/store/text-merge.ts`). When somebody
  else's change came in between, the fold merges the two
  (`src/store/note-text.ts`): changes in different places both stay, and
  where they meet, what either took out stays out and what either wrote
  goes in, so nobody's typing is lost. Every device folds the log in the
  same order, so every device ends on the same text. The box takes in what
  others write around what you are writing, and the cursor stays put. A
  whole text with no version, as older apps send, still takes the place
  of what was there.
  The faces of the others in a note are in its bar, and each one's cursor
  and selection are drawn in the text in their colour, with their name for
  a moment after it moves (`src/ui/note-cursors.ts`). A textarea draws only
  its own cursor, so an unseen copy of its text, laid out the same way,
  says where each place is. Where the cursor is goes as a mesh line, as
  typing does, at most every 60 ms while it moves and every 5 s while it
  does not, so it is never in the log. Somebody not heard from for 15 s
  has left the note.
- **Whiteboards**, under the notes, open [tldraw](https://tldraw.dev) in
  place of the chat, and everybody in the space can draw on one at once.
  Each change to a shape is a line in the log, sealed like a note, and the
  last write to a shape, in the order of the log, wins on every device. A
  whiteboard has a note's Rename, Who can see it and Delete. It takes no
  pictures, videos, bookmarks or web pages, which would load from elsewhere
  on every device that opens it, and tldraw's fonts and icons come from
  Nook, not a CDN. tldraw and React load the first time a board opens.
  tldraw needs a license key on a real domain: build with
  `VITE_TLDRAW_LICENSE_KEY` set. Without one, the whiteboards are not shown
  at all, except on localhost, where tldraw works without a key.
- **A test notification**: Settings, Notifications, Send a test notification
  shows one at once on this device, and says why when it cannot: the browser
  blocks them, the status is Do not disturb, or the browser has none.
- **Notifications while Nook is closed**: with notifications on, a browser
  also gets them when no Nook page is open, through the browser's own push
  service. The device that sends a message seals the notification for your
  browser, so neither the server nor the push service can read it. Somebody
  with Nook open gets no push: the open page shows its own. On an iPhone this
  works once Nook is on the home screen. The desktop app has no push service,
  so it notifies only while it runs.
- **Emoji on their own**, in a message or a reply, are drawn large.
- **Emoji look the same on every device**: Nook draws each one with
  [Twemoji](https://github.com/jdecked/twemoji), the set Discord uses, in
  place of the device's own. The emoji stays in the page as text under the
  picture, so copy and find see it. The message box draws them too: a copy
  of its text sits behind it, with each picture over an emoji of the same
  width. Code keeps the device's own.
- **What’s new** shows, once, on the first start after an update: what came
  with it, from `src/changelog.ts`. Somebody who signs up now sees none of it.
  Settings, About has every update. Add an entry at the top of that file for
  each update people would notice, with the day it goes out as its id.
- **A new version** of the site downloads by itself, and a popup offers it,
  with Update now and I’ll do it later. A reload is a leave: in a call,
  Update now takes you out of it, and the new version starts out of voice.
  Nothing joins a channel or shares a screen again by itself.
- **Leaving the page** leaves the space. When a tab closes or reloads, the
  page closes its sockets, and the server tells the others at once, so
  nobody stays in a voice channel after they have gone.
- **The soundboard** is in the voice bar. A sound plays for the people in your
  voice channel, and the green talking ring shows round the face of whoever
  played it, with no toast. Every sound, the board's own and the ones people
  add, is brought to the same loudness (-23 LUFS, by ITU-R BS.1770), so none
  is much louder than another. The board by the voice bar only plays; its
  cog opens Space settings, Soundboard, where sounds are added, renamed,
  sorted into groups and taken off, and where you set how loud it is for you.
- **Each person's volume** is a right click on them in the voice channel, on the left.
  It goes from 0 to 200%, and starts at 100%. A double click puts it back.
- **Playing**: the desktop app sees the game you have open and shows it under
  your name, the way Discord does, in the list of people and in voice. It
  finds a game in a Steam, Epic, GOG, Riot, Ubisoft, EA, Xbox or Rockstar
  library folder, or by the name of a well known game. Only the name, and a
  Steam game's app id, go out. A Steam game has Steam's own picture in the
  person's menu, fetched from Steam by whoever opens it. Settings, Activity
  turns it off. A browser cannot see other programs,
  so the web page never shows a game of its own.
- **Clips from your recordings**, in the desktop app: the clip button in the
  message box lists your Steam game recordings, the Videos folder where
  NVIDIA, OBS and Xbox save theirs, and any folder you add in Settings,
  Recordings. A tab for each game, the one played last first, and a chip
  for each source, pick which show. Pick one, drag its two ends to the part you want (or press I
  and O while it plays), and Add to message puts the clip in the message box,
  the way a file you drop does. Save clip keeps it on your computer instead.
  The mute button (or M) silences the editor while you pick; the clip keeps
  its sound.
  Steam does not keep a recording as a video file: it keeps a folder of small
  pieces, the picture and the sound apart (`session.mpd`,
  `init-stream0.m4s`, `chunk-stream0-00001.m4s`, and so on), in
  `userdata/<id>/gamerecordings`, or where `BackgroundRecordPath` in Steam's
  `localconfig.vdf` says. The desktop app (`desktop/recordings.cjs`) serves
  those pieces as one MP4 with its sound, at a `nook-rec://` address, and the
  page plays it a piece at a time. The clip is copied as it is when it fits
  the server, and compressed when it does not, on your device, with the
  browser's own encoder (`src/media/clip.ts`). HEVC becomes H.264, which
  every browser plays.
- **GIFs** come from the server of the space, with its key: whoever runs it
  sets `NOOK_KLIPY_KEY`, `NOOK_TENOR_KEY` or `NOOK_GIPHY_KEY`, and
  everybody on it can search. Nobody puts a key of their own in the page.
  The picker has All, the search, and Favourites: the star on a GIF keeps
  it there, up to 100, and they follow you to your other devices with your
  settings. Favourites need no server.

Every space you are in is connected at once, over one WebSocket per server, so
a direct message or a mention in any of them reaches you wherever you are.

## Where things are kept

| What | Where |
| --- | --- |
| Messages, channels, levels, reactions | Postgres on the server, and on every server of its cluster |
| Files | On the server's disk, sealed, and on every server of its cluster. The key is in the message |
| Your list of spaces and read marks | The server, in one record per person, sealed with a key made from your identity |
| Who is here, and in which voice channel | The server holds each live session in memory, sealed, and says when it changes. Its list is the truth: each page checks against it every minute |
| Picture and sound | Straight between browsers, or through the server's TURN relay when it has one, encrypted with DTLS-SRTP |
| Your preferences: quick reactions, volumes, sounds, showing your game, space order | This device, and a copy in your sealed record on your servers, so they follow you to every device |
| Your identity key | Your devices only, and only the ones you link or restore. It signs everything you write |
| A space's newer keys, after somebody was removed | The log of the space, one copy sealed for each person |
| Where a device takes notifications while Nook is closed | The log of each space it is in, sealed, so only the people in the space see it |
| Your microphone and speaker | This device only: they are its hardware |

Nothing about a space is written to IndexedDB or local storage.

**The move to nookchat.app.** The home site was `cathode.video`, and is
`www.nookchat.app` now. Nothing loads the old site any more. The desktop app
kept its account in the old site's storage, which Chromium keeps apart from the
new site's, so on its first start on the new home it copies the account across,
once, before its window opens (`desktop/move-home.cjs`). It never asks the old
site: while it copies, the shell answers for both sites itself with an empty
page, so the copy works with the old domain gone. It copies only Nook's own
keys, and only into a new home that has no account yet.

**A backup.** Settings, Your account, Save a backup, saves your account
as one small file, with a password if you want one, and Settings says when
this device last saved one. If a browser's data is ever cleared, open Nook,
choose "I have an account", then "Use a backup file", and choose the file or
drop it on the screen. You are back with every space and message. Anybody
with the file can be you, so keep it somewhere private.

**Another device.** Settings, Link a device, shows a QR code, a link, and a
code like `K7M2-9QPT-VB2W` with the server it waits on. Point the new
device's camera at the QR code, open the link there, or choose "I have an
account", then "Use my other device", and type the code and the server. The
new device becomes you: your key, your name, and which servers hold your
spaces (your picture comes from them), so it has the same spaces, messages
and direct messages. What travels is sealed with a key made from the code,
waits on your server for ten minutes, and can be taken once. The device that
shows the code hears how it went: "Your other device has the code" while the
other one asks, then Linked, or Not linked when it kept its own account. A
server from before this says nothing, and the code stays on screen.

**A new device with no camera.** Three more ways in, all in Settings, Devices
& backup, and on "I have an account":

- *A passkey.* Settings, Sign in without another device, Make a passkey. The
  passkey's own secret (the WebAuthn PRF extension) seals your account on your
  server. On a new device, "Sign in with a passkey" is one tap and a
  fingerprint or a face: no camera, no typing, and no other device open. A
  passkey kept by iCloud Keychain, Google Password Manager or a password
  manager is on every device you own. A passkey works on the address it was
  made on. The server it uses is in the passkey, so nothing is asked.
- *A recovery key.* Make a recovery key shows 100 random bits, once, as four
  groups of five. Keep it in a password manager. It works from any browser,
  and a new one stops the old one.
- *A code on the new device.* "Use my other device" shows a code on the new
  device at once. On the device you use now, Settings, Link a device has a box
  for it. Typing on a computer is easier than on a phone, and the code is
  sealed the same way as a link. The code is not asked for with a server when
  it waits on this device's own.

Link a device also has Send the link, which opens the share sheet where there is
one, to send the link by AirDrop or a message.

Everything is sealed with AES-GCM under a key made from the space code (and its
password, if it has one) before it leaves the browser, or under a newer key
after somebody was removed. Every event is signed
by its writer, and every device checks each signature, so a server can neither
read a message nor forge one. See
[Encryption in server/README.md](server/README.md#encryption) for exactly what
a server can and cannot see.

## Servers

The page and the server are deployed apart. The page stays on Vercel, or on
any static host, and **it comes with no server**. Each person adds their own:

- **Somebody new** is asked for a server on the home page, in place of New
  space, with a link to the guide for running one.
- **An invite names its server**, so anybody can join a space they are sent
  without adding a server at all.
- **A space with a password** asks for it once, on an invite. The password
  is part of the space's key, so a wrong one names a room nobody wrote in:
  the app asks the server if that room has anything in it, and says the
  password is wrong in place of opening an empty space. A reload, or a slow
  server after an update, takes the password from your list of spaces, and
  waits for the whole list before it asks again.
- **A server is seen only by the people you send an invite to.** Joining
  somebody's space does not make their server the place your own spaces go.

In the app, **Settings, Servers** shows your servers, whether each is up, and
the other servers of its cluster. Under **From invites** are the servers of
spaces you joined. **Use for new spaces** picks where new spaces go.

`VITE_NOOK_SERVER`, set when the page is built, gives every visitor a
server. It is for development, where the tests use it. Leave it unset on a
public page.

To run your own, follow [docs/self-hosting.md](docs/self-hosting.md). It takes
one `docker compose up`. `server/README.md` has every setting and the API.

**A restart** of a server, for an update, needs nothing from anybody. Each
page tries again every few seconds while its server is gone, and at once when
the network or the screen comes back. What somebody writes meanwhile waits in
the page and goes out when the server is back, and voice and screen shares
keep going, since they go between the browsers. `node test/restart.test.mjs`
restarts a server under two people in voice.

**A socket that goes quiet** can look open for many minutes after a laptop
sleeps or moves to another network. When the server has said nothing for 30
seconds, or the network or the screen comes back, the page asks it who is
here; with no answer in 10 seconds it dials again, and what it shows catches
up: the messages, and who has left meanwhile. An old server that never
answers the question is never counted gone for it.
`node test/stalled.test.mjs` stops a server under three people, and one of
them leaves while it is stopped.

**A cluster.** Several servers that name each other in `NOOK_PEERS` and share
a `NOOK_CLUSTER_SECRET` keep every space on all of them. When the one a page
is talking to goes down, the page moves to the next without anybody doing
anything, and the server that was down catches up when it comes back.

## Invites

A space is a code, written the way Windows wrote a product key. The link names
the space's servers after an `@`:

```
https://nookchat.app/#K7M2-9QPT-VB2W@nook.example.org,nook.friend.net
```

Every link people share, an invite or a device link, starts with
`https://nookchat.app` when the page came from the home site, with or without
`www` (`shareBase` in `src/room.ts`).
A copy of Nook served elsewhere, such as `localhost`, uses its own address.

The code uses Crockford's base32 alphabet, which leaves out I, L, O and U, so
no letter can be misread as a digit. It is read back however it was typed, in
any case, with or without hyphens. The code is the key, and it sits after the
`#`, so it never reaches the webserver that sends the page.

**Invite people**, in the space menu, shows the link, a Copy button, and a QR
code. The QR encoder is in `src/ui/qr.ts`: byte mode, error correction level
M, versions 1 to 10. `npm test qr` renders every version and reads it back
with the QR decoder built into Chrome.

## Look

Nook follows the brand in `src/brand/` (read `src/brand/STYLE_GUIDE.md`).
Warm cream by day, near-black charcoal after dark, and a small ghost at the heart of it.
The channels are on the left under the switcher, the conversation is in the
middle, and who is here is on the right.

- **Two themes, one set of names.** Settings, Appearance picks System, Light
  or Dark. System follows the device. The choice is set on `<html>` before the
  first paint, so the page never flashes the wrong colours.
- **One ember spot.** Ember is the send button, the unread count, a mention of
  you, and the first button on the welcome card. Text on ember is always ink.
- **Messages as Discord lays them out.** Every message is on the left, with
  no bubbles. A new sender, or five quiet minutes, starts a new group under a
  face and a name. A message that names you has an ember wash and bar.
- **The ghost.** It floats in empty places, types along when somebody types,
  sleeps when no server answers, peeks in with a message and wiggles when you
  are mentioned. Only one ghost moves on a screen at a time, and none move with
  reduced motion.
- **Type.** Bricolage Grotesque for titles, DM Sans for everything else, and
  JetBrains Mono for code. The fonts are part of the build, so they work
  offline too.

**The brand tokens are in `src/brand/tokens.css`.** The block at the top of
`src/styles.css` gives them the names the app uses, and nothing below that
block names a colour. `test/polish.test.mjs` checks that every text colour
clears 4.5 to 1 on every surface.

`node test/tour.mjs` puts three people in a space, fills it, shares a screen,
and writes screenshots at desktop and phone width to `test-output/tour/`.

## Speed

Measured with `node test/speed.mjs` on a space with 3000 messages:

| What | Time |
| --- | --- |
| Open the space | 85 ms |
| Switch channel | 63 ms |
| A sent message on screen | 26 ms |

Every signature is checked on a pool of Web Workers, so the page never waits
on it. A channel draws its newest few screens, and a scroll up draws more.

`npm run perf` builds the page as it ships, fills a space with 2000 messages,
and times what people do in it with the processor slowed four times: Home, the
first and a second open of the space, a channel switch, a sent message, the side
bars drawn again, and a scroll up the history. It counts the JS heap, the
elements on the page and the size of the build too. Each number is the median of
five rounds, held up against `test/perf-baseline.json`, and the run ends with 1
when one is slower by more than 10%.

`npm run contrast`, with the stack running, opens the app as two people and
goes through Home, a direct message, a channel with news, a note, a voice
channel with a shared screen, menus, the invite window and both kinds of
settings, on a computer and on a phone. In light and in dark, and again with
the pointer on each picked row, it measures every piece of text and every icon
against what is behind it, and lists what is under 4.5:1 for text (3:1 when
large) or 3:1 for an icon, worst first. Text over a picture, a video or a
gradient is left out.

Before a change that could make the page slower, compare it with the last
commit. The two builds run turn about in the same run, so a busy machine slows
both:

```
npm run perf -- --against HEAD   # this tree against the last commit
npm run perf -- --against main   # or any branch, tag or commit
npm run perf -- --save           # this tree becomes the baseline; commit the file
```

When the side bars kept their rows ([0ea2bb6](https://github.com/nookchat/nook-app/commit/0ea2bb6)), each draw took 3.1 ms
of processor time in place of 17.3 ms, and made no elements anew in place of 31.

`npm run perf -- --profile` shows where the time goes in each scene: the busiest
functions, the split of script, style and layout, and the slowest CSS selectors.
With it, the next changes made the chat lighter. Against that first baseline:

| What, processor slowed 4x | Before | After |
| --- | --- | --- |
| Open a big space | 783 ms | 613 ms |
| Switch channel | 102 ms | 54 ms |
| 40 frames of scrolling up | 1499 ms | 782 ms |
| Longest frame in that scroll | 213 ms | 57 ms |
| Elements on the page | 20,041 | 9,481 |

A message makes its bar of actions when the pointer or the focus first comes to
it, and every row has one once Tab is pressed. A link's card is asked for when
its message comes near the screen. Rows are marked when drawn, not found with
`:has()`, and no selector ends in `:is()`. A channel opens with 60 messages and
draws 60 more when the page is idle. `content-visibility` on the rows was tried
twice: it made scrolling a third slower, so it is not used.

Then typing and the emoji picker, against [fecfd73](https://github.com/nookchat/nook-app/commit/fecfd73):

| What, processor slowed 4x | Before | After |
| --- | --- | --- |
| Open a big space | 654 ms | 461 ms |
| Processor time per key typed | 2.21 ms | 0.54 ms |
| Emoji pictures loaded for Home | 227 | 0 |
| Open the emoji picker, first time | 37 ms | 49 ms |

The picker's groups wait hidden with the device's own emoji, and each is drawn
as Twemoji when a picker shows it. The message box grows by CSS `field-sizing`
where the browser has it. A `:has()` with a `:not()` inside, over the chat, made
the whole chat styled again at every key: a sibling selector does it now.

`node test/server-bench.mjs` on a space of 50,000 lines:

| What | Time |
| --- | --- |
| Catch up on the last 10 lines | 2.2 ms |
| Read all 50 MB of it, page by page | 520 ms |
| Append one message | 3.5 ms |
| A signal between two sockets | 0.1 ms |

`node test/file-speed.mjs` sends a 36 MB, 1080p video, then plays it on another
device: here, and over a line that a proxy slows down (`LATENCY_MS` each way,
`MBPS` at most). AES-GCM itself opens all 36 MB in about 10 ms, so the time is the
line's. A video streams in windows that double from 2 MB to 8 MB, and the next
window is asked for one round trip before the last one ends, so the line does
not wait and does not carry two windows at once. A window that the player lets
go stops downloading.

| What, 200 ms round trip | 30 Mbit/s | 200 Mbit/s |
| --- | --- | --- |
| First frame | 300 ms | 226 ms |
| Jump to 60% | 898 ms | 302 ms |
| Stream all 36 MB | 11.2 s | 2.1 s |

Nothing polls. The page says who it is when that changes, the server says when
somebody arrives or goes, and the only timer is the server's 10 second ping.

## Development

```
npm install
npm run stack        # Postgres in Docker, a server on 8787, and the page on 5173
CHECKS=all npm test  # every check, against the stack (npm test alone is off for now)
npm test chat files  # only these checks
npm run speed        # how long opening, switching and sending take
npm run perf         # the page's speed and size against test/perf-baseline.json
npm run bench        # how fast the server reads, writes and passes on
npm run file-speed   # how fast a video goes up, comes down, plays and jumps
npm run tour         # screenshots of every screen, in test-output/tour/
```

## Layout

```
src/
  main.ts             start every space, then show Home, a space, or Settings
  backend.ts          which server, and checking one answers
  room.ts             the code, the room id, the key, and the link
  space/
    registry.ts       every space you are in, started at once
    runtime.ts        one space: its log, its connection, who is here
    keys.ts           a new space key after a removal, and a copy for each person
    templates.ts      the starting points for a new space: channels, topics, notes
  net/
    connection.ts     one WebSocket per server, carrying every space on it
    cluster.ts        the servers of a cluster, and moving to the next
    server-api.ts     sealing a line, link cards, GIF search, health
    files.ts          files: sealed with a key each, uploaded, fetched and opened
    link.ts           linking a device, and backups: what travels, and how it is sealed
    vault.ts          the account sealed on a server, and recovery keys
    passkey.ts        a passkey that opens a vault
    mesh.ts           who is here, from what the server passes on
    voice.ts          voice channels, mic.ts denoise.ts talking.ts around them
    uplink.ts         how much upload Nook may use, guessed then measured
    push.ts           notifications while Nook is closed: subscribe, seal, send
    recordings.ts     your recordings, as the desktop app finds and serves them
  signal/
    bus.ts            signals in and out of a space, de-duplicated
    envelope.ts       AES-GCM seal and open, replay guard
    transport.ts      the transport interface and the retry backoff
  store/
    identity.ts       the key pair that makes you you, kept on the device
    log.ts            signed, immutable events and what they add up to
    room-chat.ts      one room's conversation, on top of the log
    note-text.ts      a note's text, folded from its changes
    text-merge.ts     the diff and the merge for two people writing at once
    server-spaces.ts  your sealed record of spaces on each server
    prefs.ts          the preferences that ride in that record, newest wins
    verify-pool.ts    signature checks on Web Workers
    gifs.ts           what a GIF is; the server searches, with its key
  rtc/                screen share connections, codecs, quality, stats
  media/              the screen picker, the microphone, the mix, and clips from recordings
  brand/              the brand tokens, the ghost's motion, its components, and the style guide
  ui/
    home-view.ts      Home: direct messages from every space
    welcome.ts        the first visit: your name, and a picture
    landing.ts        the page about Nook, before somebody signs in, in a browser with no invite
    whats-new.ts      what came with an update, once after it, and all of it in Settings, About
    tour.ts           the tour after I’m new: what Nook is, and how to start
    call.ts           a call ringing, the strip over a conversation, the voice dock
    voice-settings.ts microphone and speaker, a microphone test, a relay test
    space-view.ts     a space: channels, voice, sharing, search, people
    desktop-offer.ts  the desktop app and its download, under the people in a browser
    gestures.ts       a finger on a phone: drawers, sheets, a long press, the back button
    tab-bar.ts        the bar along the bottom of a phone: Home, the space, and You
    phone-shell.ts    the Android app around the page: notifications, looking, saving
    phone-voice.ts    the call's notification in the Android app, with Mute and Leave
    space-list.ts     the home page: your spaces, making and joining one
    new-space.ts      the steps of New space: a starting point, then a name
    chat-panel.ts     the conversation, drawn as nodes and never as HTML
    attachments.ts    files in a message, the picture viewer, and the upload tray
    recordings.ts     your recordings, and the clip editor with its two ends
    settings-view.ts  profile, identity, servers, this space, preferences
    levels.ts         the levels of a space: names, colours, what each may do
    space-switcher.ts going from one space to another, behind the space name
    ghost.ts          the Nook ghost, its moods and moves, and the lockup
    theme.ts          light, dark, or what the device uses
    icons.ts          the icon set: a 24px grid and a 1.75px stroke
    video-surface.ts  fit, fill, and one to one with zoom and pan
    qr.ts             a QR encoder, byte mode, level M, versions 1 to 10
server/               the server and its Docker image; see server/README.md
android/              the Android app, a Capacitor shell; see android/README.md
mobile/www/           the page the Android app shows when it cannot reach the site
docs/
  self-hosting.md     run your own server, or a cluster with friends
test/
  harness.mjs         the browser, check() and finish(), shared by every check
  run.mjs             npm test: runs every *.test.mjs, or the ones named
  stack.mjs           Postgres, a server and the page, for every check
  pg.mjs              a fresh database and a server, for the checks that start their own
  *.test.mjs          one check each: e2e, chat, files, voice, cluster, failover, ...
  speed.mjs           how long opening, switching and sending take
  perf.mjs            the page's speed and size, against a baseline or another commit
  server-bench.mjs    how fast the server reads, writes and passes on
  tour.mjs            screenshots of every screen, filled with a conversation
```

## Keyboard, on a shared screen

A shared screen shows at its actual size, made smaller only when it does not
fit, with the zoom. The bar also has Full window, Fullscreen, and a button that
closes the stream: Stop watching, or Stop sharing on your own screen. Your own
screen has no tag over it, since the tab above it says who is watching.

| Key | Action |
| --- | --- |
| `W` | Full window: the stream over the whole Nook window |
| `F` | Fullscreen |
| `M` | Mute |
| `0` | Reset the zoom |
| `+` `-` | Zoom in and out |
| `Esc` | Leave full window. Otherwise take every share off your screen. In fullscreen it also leaves fullscreen |

Double click on the picture resets the zoom. Control plus the wheel, a
trackpad pinch, or `+` and `-`, zooms. A drag moves a zoomed picture.

## Keyboard, anywhere in a space

| Key | Action |
| --- | --- |
| `Ctrl`/`Cmd`+`Shift`+`M` | Mute or unmute your microphone in voice |
| `Ctrl`/`Cmd`+`K` | Search this space |
| `Ctrl`/`Cmd`+`1`-`9` | Jump to a channel, in the order of the list |

## Apps

- **Phone:** open the site and add it to the home screen. On an iPhone, use
  Share, then Add to Home Screen. On Android, use Install app. Voice and chat
  work. A phone cannot share its screen from a browser. On a phone, Nook
  works the way Discord's app does:
  - A finger pulls the channels out from the left and the people from the
    right, and pushes them back.
  - A bar along the bottom has Home, the space you were last in, and You. It
    shows on home, in settings, and with the channels out, and goes while you
    read or write a conversation.
  - A long press on a message, a channel, a note or a person opens its menu,
    where a computer uses a right click.
  - A menu, the emoji, the GIFs and the soundboard come up from the bottom as
    a sheet. Pull it down, or tap the page above it, to put it away.
  - A picture opens full screen. Pull it down to close it, push it to the
    side for the next one, and pinch or double tap to zoom in.
  - The back button closes the picture or the side bar before it leaves the
    page.
- **Android:** `android/` is a Capacitor shell around the site, as the
  desktop app is. It loads `https://www.nookchat.app`, so invite links stay
  the same and each update of the site reaches it at once, and it adds what a
  WebView does not have (`src/ui/phone-shell.ts`, and `NookPhonePlugin.java`
  on the other side):
  - Notifications, shown by Android, with the sender's face and the picture
    from the message. A tap opens the app on what it was about.
  - A call keeps going with the app put away or the screen off. Android lets
    the microphone go on only behind a notification, so the call has one, with
    Mute and Leave (`VoiceService.java`, `src/ui/phone-voice.ts`). The first
    join asks for leave to notify, since Android hides that notification
    without it.
  - Save puts a file in Downloads.
  - The status bar and the navigation bar take the colour of the page.
  - Back goes back through the page, and with nothing left it puts the app
    behind the others, so a call keeps going.
  - A `nook://` link, or an invite link to the site once Android trusts the
    site (`assetlinks.json`), opens in the app.

  The app has no push service yet, so notifications come only while it runs:
  open, in a call, or in the first minute or so after it is put away, before
  Android freezes it. `android/README.md` says how to build it and send it to
  Google Play.
- **Desktop:** `desktop/` is an Electron shell around the site. It loads
  `https://www.nookchat.app`, so invite links stay the same, and it adds a picker
  for a screen or a window. On Windows it can share the system sound too. It
  also tells the page what game you are playing: `desktop/games.cjs` looks at
  the running programs every 15 seconds, while Settings lets it.
- **The desktop offer:** in a browser on a computer, the foot of the list of
  people says what the desktop app adds, with a download for your system
  from the latest release (`src/ui/desktop-offer.ts`). Its close button hides
  it for good. The desktop app and a phone never show it.
- **Right click in the desktop app:** a text box, a selection, a link or a
  picture gets the menu a browser gives, with spelling guesses
  (`desktop/edit-menu.cjs`). The page's own menus, on a channel or a
  person, stay as they are. Full screen pictures and dialogs sit under the
  app's title bar, not behind it.
- **Desktop windows:** the picker for a screen or a window opens over the
  Nook window, on its screen, so with Nook on a second screen the picker is
  there too. Nook opens where it was when it last closed: the same place,
  size and screen, maximized if it was (`desktop/placement.cjs`). If that
  screen is gone, it opens in the middle of the main screen.
- **The tray:** closing the desktop app puts it in the tray (the menu bar on
  macOS), as Discord does. The tray's icon is the ghost alone, drawn from
  `desktop/tray.svg` at each size Windows asks for. A red dot in its corner
  says something came that would notify you while you were away, and its
  tooltip and the top of its menu say how many, with Open Nook and Quit
  Nook (`desktop/tray.cjs`). The Dock and the taskbar have the same count,
  and it goes back to none when you open the window.
- **Away, in the desktop app:** the app tells the page when its window is
  shown and in front (`src/ui/looking.ts`). A window put away in the tray
  can still read as visible to the page, as it does on Windows. While you
  are away a mention or a direct message notifies you, and the channel on
  screen stays unread until you come back.
- **Notifications, in the desktop app:** the shell shows them
  (`notify:show` in `desktop/main.cjs`), not the page, so one shows while the
  window is put away in the tray. A click brings the window back and opens
  what it was about. A desktop app from before this makes them in the page.
  A message with a picture, or a video, shows it: opened on your device, made
  640 pixels wide, and shown across the foot of the notification on Windows
  (`noticePicture` in `src/ui/notify.ts`). It waits 2.5 seconds for the picture
  at most. Where the text of messages is hidden, so is the picture. macOS and
  Linux have no place for a large one, and keep the sender's face.
- **The Windows icon** (`desktop/build/icon.ico`) is the ghost alone, with its
  dark outline and no tile behind it, so it reads on a light taskbar and a dark
  one. It holds each size from 16 to 256, drawn from `desktop/tray.svg`, with
  the cheeks from 32 up. macOS and Linux keep the tile in `desktop/build/icon.png`.
- **Your recordings, with big files**: a picture of a plain video comes from the
  system's own thumbnail (`recordings:thumb`), a few at a time, and never from a
  black frame. A video of gigabytes streams from disk and is not read whole. The
  list of the last look shows at once, and its cards wait for the new look to
  find their pictures, so none turns black or is left out.
- **Desktop updates:** the desktop app looks for a newer version in the
  [GitHub releases](https://github.com/nookchat/nook-app/releases) at start
  and every 4 hours (`desktop/updates.cjs`), and downloads it. The page offers
  Restart, which also takes a waiting web update, so both go in at once and
  you come back to the same screen, out of any call; a web update found while a
  desktop one downloads waits for it. Later means this start: the update
  goes in on the next quit. Windows and Linux use electron-updater. macOS
  installs only updates signed by a known developer, which this build is
  not, so there the shell checks the download against `SHA256SUMS.txt` and
  puts the new app in place itself.

To release, raise `version` in `package.json` and `desktop/package.json`,
commit, and push a tag of that version:

```sh
git tag v0.3.2 && git push origin v0.3.2
```

The `desktop release` workflow builds the app on macOS, Windows and Linux, each
on its own system, puts the builds and `SHA256SUMS.txt` in a draft release, and
publishes it once all are there. Run the workflow by hand to build without a
release: the builds are kept as the run's artifacts.

The `checks` workflow runs on every push: the types, the build, and every check
in `test/`, against a real server, Postgres and Chrome.

```sh
cd desktop && npm install
npm start              # against https://www.nookchat.app
npm run dev            # against the Vite server on localhost:5173
npm run dist:mac       # or dist:win, dist:linux; the builds go in desktop/release
```

Set `NOOK_URL` to point the shell at another home.

## Credits

The emoji pictures are [Twemoji](https://github.com/jdecked/twemoji), by
Twitter and its contributors, under [CC-BY 4.0](https://creativecommons.org/licenses/by/4.0/).

The app's sounds (joining, leaving, a message, a mention, a call ringing, mute,
deafen and a share that starts) were made for Nook, and are in `public/sounds`.
They are Twemoji 17, from its GitHub release, as the `twemoji-art` package.
