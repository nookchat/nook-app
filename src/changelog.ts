/**
 * What changed for people, newest first. Each entry shows once in What's new, on the first start
 * after the update that brings it, and all of them are in Settings, About.
 *
 * Add an entry at the top for each update people would notice. The id is the day it goes out,
 * as YYYY-MM-DD; two on one day take -2, -3.
 *
 * Write for people, not developers: short, plain and friendly, like an app store's What's new.
 * Say what somebody can now do or what got better, never how it was made. Only what people would
 * notice and care about; leave out small fixes and anything technical.
 */
export interface ChangelogEntry {
  id: string
  title: string
  items: string[]
}

export const CHANGELOG: ChangelogEntry[] = [
  {
    id: '2026-12-15-3',
    title: 'Skip to present, and better notes',
    items: [
      'Channels always open at the newest message, also on a new device. Scroll up, and Skip to present takes you straight back down.',
      'In the small app, notes keep what you type in view. Undo, cut, copy, paste and select all work from the keyboard and the right-click menu.',
      'In the small app, profiles are tidier: the volume is right there, and the other sound settings open when you want them.',
      'In the small app, tips show above the pointer, not under it.',
    ],
  },
  {
    id: '2026-12-15-2',
    title: 'Type emoji by name, and the small app on Linux',
    items: [
      'In the small app, type a colon and a word, like :laugh, and pick from the emoji that fit. Finish it with another colon to put it straight in.',
      'The small app runs on Linux now. Get it from the releases page, and it keeps itself up to date.',
    ],
  },
  {
    id: '2026-12-15',
    title: 'See who reacted in the small app',
    items: [
      'Rest the pointer on a reaction to see who left it.',
      'The buttons in a chat say what they do when you point at them.',
    ],
  },
  {
    id: '2026-12-14-4',
    title: 'Adding a device is much easier',
    items: [
      'The small app can link devices now. Show a QR code or a code in Settings, Devices & backup, or paste a link when you sign in.',
      'One device shows the code and the other takes it, with clear steps. Nook says when it worked, and what to do when it didn’t.',
      'Before a device changes account, Nook asks if that’s really you.',
      'The small app can make a recovery key, save a backup and log out.',
      'Messages you wrote no longer go missing from your own device, and ones you wrote offline go out the next time you open Nook.',
      'Spoilers stay hidden in replies and on Home.',
    ],
  },
  {
    id: '2026-12-14-3',
    title: 'A home page worth opening',
    items: [
      'Home in the small app shows the latest from all your spaces, with your spaces on the left. Make or join one from there.',
      'Shared screens always fit, with nothing cut off. In the small app, point at a button to see what it does.',
      'In the small app, click beside a picture or video to close it, and click a face or name in the chat to see who it is.',
      'Voices can go up to 256 kbps in the small app. Pick it in Space settings, Voice & video quality.',
      'Settings are tidier: input sensitivity comes right after the mic test, and what’s new is there to read in About.',
    ],
  },
  {
    id: '2026-12-14-2',
    title: 'See how your files are getting on in the small app',
    items: [
      'Files you send show how far along they are, and you can cancel. If one doesn’t make it, nothing is lost: press Try again.',
      'Pictures show how much has loaded, with a blurred preview first. If one doesn’t load, click it to try again.',
      'Files you download show their progress in the message. Click a saved file to show it in its folder.',
      'Voice calls lose fewer connections when somebody joins.',
    ],
  },
  {
    id: '2026-12-14',
    title: 'Check for updates and test your servers in the small app',
    items: [
      'Settings, About has a Check for updates button, so you don’t have to wait for a new version to turn up.',
      'Settings, Servers has Test connection next to each server. It says if the server answers and how fast.',
    ],
  },
  {
    id: '2026-12-13-4',
    title: 'NSFW pictures stay blurred in the small app',
    items: [
      'In a channel marked NSFW, pictures, videos and GIFs are blurred until you click one.',
      'Right-click the message and pick Blur again to hide them.',
    ],
  },
  {
    id: '2026-12-13-3',
    title: 'Copy any text in the small app',
    items: [
      'Drag over words in messages, threads and notes to pick them, then press Ctrl+C (⌘C on a Mac). Drag over several messages to copy them all.',
      'Double-click to pick a word, or right-click a message to copy it or a link in it.',
    ],
  },
  {
    id: '2026-12-13-2',
    title: 'Moving to the small app is easier',
    items: [
      'Coming from the old Nook app? The small app finds your account, signs you in and shows you what came with you.',
      'You can uninstall the old app and stay signed in. The small app keeps its own copy of your login.',
    ],
  },
  {
    id: '2026-12-13',
    title: 'Tag people in the small app',
    items: [
      'Type @ in the small app to find somebody and tag them, in chats and in thread replies.',
      'Tags now stand out in messages, in the colour of the person\'s role.',
    ],
  },
  {
    id: '2026-12-12',
    title: 'Clearer voices and smooth videos',
    items: [
      'In the small app, Smart noise removal now takes out keyboards, clicks and other noise much better, and voices are sent in higher quality.',
      'Videos and game clips play smoothly in the small app.',
      'The soundboard pops up above its button. Add and change sounds in Space settings.',
      'Space owners can set how good voices and shared screens may be, in Space settings.',
      'Pick between screens and windows when you share. Your share ends when you leave the call.',
      'If a microphone or speaker will not open, Nook goes back to the one that worked.',
      'Connect Claude and other AI apps from Settings, MCP.',
    ],
  },
  {
    id: '2026-12-11-5',
    title: 'The small app comes to the Mac',
    items: [
      'The small, fast Nook app now runs on Macs too, Apple silicon and Intel.',
      'It shows the game you play and the song you play on Spotify under your name. Turn either off in Settings, Activity.',
      'Add soundboard sounds from a YouTube link.',
      'Start a new space from a template, or bring a Discord server\'s channels and roles from its template link.',
      'Click somebody\'s name for their full profile: their cover, status, and the song and game they have on.',
      'See where others are writing in a note.',
      'Connect Claude to your spaces, or delete your account, from Settings.',
      'The computer stays awake while your files send.',
    ],
  },
  {
    id: '2026-12-11-4',
    title: 'The small Windows app does it all',
    items: [
      'Draw together on whiteboards, with pens, shapes, arrows, words and sticky notes.',
      'Turn your camera on in voice channels and see everybody else\'s.',
      'Make clips from your Steam and NVIDIA game recordings, and send them in a message.',
      'Call people from your direct messages, and answer or decline when they call you.',
      'Send voice messages, and see who is typing.',
      'Set your status, ask polls, and change space and channel settings.',
      'Close it to the tray, and click a video to pause it.',
    ],
  },
  {
    id: '2026-12-11-3',
    title: 'The small Windows app catches up',
    items: [
      'Home looks like the other apps: your messages, your spaces, and making or joining a space.',
      'Pick GIFs from the GIF button, search them and keep favourites.',
      'Open and write notes, side by side with how they read.',
      'Add sounds to the soundboard from any sound or video file, and rename, group or take them off.',
      'Share your screen from a menu with a live picture of each screen and window.',
    ],
  },
  {
    id: '2026-12-11-2',
    title: 'More in the small Windows app',
    items: [
      'Pictures and videos open right in the app, with zoom, and GIFs play in the chat.',
      'Sounds, the soundboard and notifications are there too.',
      'See how a shared screen is coming through, and zoom, focus or watch it full screen.',
    ],
  },
  {
    id: '2026-12-11',
    title: 'An equalizer for every voice',
    items: [
      'Shape your own voice in Voice settings: more bass, a clearer voice, less hiss, or set each band yourself.',
      'Right click somebody in a call to give their voice its own equalizer, just for you.',
      'Nook for Windows now comes as a small, fast app of its own too. Find it with the other downloads.',
    ],
  },
  {
    id: '2026-12-09-5',
    title: 'Hear a sound first',
    items: [
      'Hover a sound on the soundboard and press the small speaker to hear it yourself before you play it for everybody.',
    ],
  },
  {
    id: '2026-12-09-4',
    title: 'Easier to read',
    items: [
      'Words on highlighted rows and on Live badges are now easy to read, in light and dark mode.',
    ],
  },
  {
    id: '2026-12-09-3',
    title: 'See who is in a note',
    items: [
      'See everybody who has a note open, right in its top bar.',
      'Watch where others are typing: each person has a coloured cursor with their name, and you can see what they select.',
    ],
  },
  {
    id: '2026-12-09-2',
    title: 'Write notes together',
    items: [
      'Two people can now type in the same note at once, and nobody loses what they wrote.',
      'What others type shows up in a moment, right where they are writing, and your cursor stays put.',
    ],
  },
  {
    id: '2026-12-09',
    title: 'Quicker updates',
    items: [
      'A new version downloads while you use Nook. Update now opens it straight away, with no wait for a download.',
      'Close Nook or put it away, and it opens on the new version next time.',
    ],
  },
  {
    id: '2026-12-08-7',
    title: 'Open space links in the app',
    items: [
      'Open a space link in a browser on your computer, and Nook asks if you want it in the Nook app or in the browser.',
      'Tick Remember my choice, and the next link goes straight where you want it.',
    ],
  },
  {
    id: '2026-12-08-6',
    title: 'Links to messages',
    items: [
      'Right click a message and pick Copy message link to share it anywhere. Whoever is in the space opens it right at that message.',
    ],
  },
  {
    id: '2026-12-08-5',
    title: 'Sharper screen shares',
    items: [
      'Shared screens stay sharp. A short blip on the network no longer drops the picture to a blur for the rest of the stream.',
      'One viewer on slow wifi no longer makes the picture worse for everybody else.',
      'More computers now use their graphics chip to send moving pictures, so the computer works less and the picture stays smooth.',
      'When a stream is below full quality, a small note at the bottom right says why: a busy computer, a slow upload, or a slow connection, and what helps.',
    ],
  },
  {
    id: '2026-12-08-4',
    title: 'Always the newest Nook',
    items: [
      'Open Nook and it loads the newest version for you, so you do not have to click Update now first.',
    ],
  },
  {
    id: '2026-12-08-3',
    title: 'Name your bot, and a search that starts somewhere',
    items: [
      'Your bot\'s profile has Rename. Everybody sees the new name, on its old messages too.',
      'Search opens on All, with the latest messages, so there is something to look at before you type.',
      'from: takes a whole name, spaces and all, and shows it as a tag, as a mention does.',
    ],
  },
  {
    id: '2026-12-08-2',
    title: 'Bots look like bots',
    items: [
      'Claude and other bots have a robot beside their name and on their picture, so you always know who is a person.',
      'Bots have their own section at the bottom of the member list.',
      'Is the bot yours? Open its profile and give it a picture.',
      'Added Claude before? Settings, Claude has a short command to bring it up to date.',
    ],
  },
  {
    id: '2026-12-08',
    title: 'Quicker reactions, and a search that shows more',
    items: [
      'Point at a message, and the three emoji you used last are first in its bar. One click reacts.',
      'A reply shows the message it answers with its bold, its code and its mentions.',
      'Search shows each message as the chat does, with its pictures and files. Chips keep it to text, files, pictures, links, code, polls or pins.',
      'Fewer pop-ups: Nook tells you when something goes wrong, not each time it goes right.',
    ],
  },
  {
    id: '2026-12-07-4',
    title: 'Richer messages, and a Claude that does more',
    items: [
      'Messages take headings, links with their own words, and bold inside italic. Channel topics and statuses take bold, italic and links too.',
      'On a computer, the menu under the space name keeps to that space. Switch or add a space from the bar on the left.',
      'Claude can now send and open files, write notes, ask polls, read threads and pin messages.',
    ],
  },
  {
    id: '2026-12-07-3',
    title: 'A cozier Nook, and Claude in your spaces',
    items: [
      'Your spaces sit in a bar down the left, each one a round face. One click hops between them.',
      'Everybody\'s name is in their own colour, so a busy chat is easy to follow.',
      'Softer, rounder shapes everywhere, warm side panes, and the ghost says hello at the top of every channel.',
      'The channel you are in glows orange.',
      'New in Settings: Claude. Add Claude to a space, and it can catch you up, reply and react.',
    ],
  },
  {
    id: '2026-12-07-2',
    title: 'Easier to read on a big screen',
    items: [
      'On a wide screen, the messages and the message box stay in a column in the middle, so lines stay easy to read.',
      'The message box has a little room under it.',
    ],
  },
  {
    id: '2026-12-07',
    title: 'No more echo when you share your screen',
    items: [
      'When you share your screen with sound, the voices in the call stay out of it, so nobody hears themselves back.',
    ],
  },
  {
    id: '2026-11-11',
    title: 'A fresh, cleaner look',
    items: [
      'Everybody and every space now has a colour of their own, so you can see who said what at a glance.',
      'The channels and the people now run the full height of the window, with crisper corners everywhere.',
      'The emoji picker has a tab for each group, and the emoji you used last come first.',
      'Mute, deafen and hang up are bigger and easier to find when you are in voice.',
      'Home puts New space and Join side by side at the top.',
      'Dark mode has a little more contrast between its parts.',
    ],
  },
  {
    id: '2026-10-13',
    title: 'Sign in on a new device with no camera',
    items: [
      'Make a passkey in Settings, and sign in on any new device with a fingerprint or a face.',
      'Or make a recovery key, and keep it in your password manager.',
      'A new device can show a code, and you type it on the device you already use.',
      'Link a device now has a Send the link button, to send it by AirDrop or a message.',
      'A code no longer asks for the server when it is your own.',
    ],
  },
  {
    id: '2026-10-12',
    title: 'Instant pictures and channel emoji',
    items: [
      'Pictures, videos and link previews now load instantly, even offline.',
      'Give any channel an emoji, like 🔫 for an airsoft channel.',
      'Right click a channel and pick Edit channel to change everything about it in one place.',
      'Create and reorder your channels in Space settings, under Channels.',
      'Read something on one device and it shows as read on all of them.',
    ],
  },
  {
    id: '2026-10-06',
    title: 'Opens instantly',
    items: [
      'Your spaces and messages show up the moment you open Nook.',
      'Deleting a message is quicker to confirm.',
    ],
  },
  {
    id: '2026-10-05',
    title: 'Faster everywhere',
    items: [
      'Spaces open faster and typing feels snappier.',
      'Long chats scroll more smoothly.',
      'See what’s new after each update. Find it again in Settings, About.',
    ],
  },
  {
    id: '2026-10-04',
    title: 'Clearer voice',
    items: [
      'Fixed crackly voice after Nook had been in the background for a while.',
      'Save pictures and videos to your device.',
      'Nook uses less memory.',
    ],
  },
  {
    id: '2026-10-03',
    title: 'Spoilers and NSFW channels',
    items: [
      'Hide text in a ||spoiler||. Others tap it to reveal it.',
      'Mark a channel as NSFW to blur its pictures, or Media only for just pictures and videos.',
      'Start a space from a Discord template link.',
      'Make a voice channel listen only, so only hosts can talk.',
    ],
  },
  {
    id: '2026-10-02',
    title: 'Nook for Android',
    items: [
      'Nook is on Android, with notifications and calls that keep going in the background.',
      'Ten new voices in the voice changer.',
      'New here? A quick tour shows you around.',
    ],
  },
  {
    id: '2026-10-01',
    title: 'Voice messages',
    items: [
      'Send voice messages.',
      'Add a cover picture to your profile.',
      'Change how you sound with the voice changer.',
      'Favourite GIFs to find them again.',
      'The desktop app can keep running in the tray.',
    ],
  },
]
