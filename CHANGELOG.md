# Changelog

What changed in each release, in plain words. The release workflow posts a version's section as its GitHub release
notes. Each pull request adds its notes as a file in `changes/`; a release gathers them (and anything under
**Unreleased**) into the new version's section here.

## 0.12.1 (2026-12-17)

### Fixed
- A long device name no longer runs out of its mixer strip and over Add input: it's cut short, and the whole name shows when you point at it. Low latency's ? and DRY stay inside the strip, on their own line.
- The strip's number is now in a ring of its colour, so a red strip's "1" no longer looks like an unread badge.
- The jam room's Console uses the mixer's narrow strips, so many more tracks fit. Mute, Solo and Record line up on every track, with an empty place where a track has no Record.
- A long track name on a Console strip is cut short; pointing at it shows the whole name, kept inside the window.

## 0.12.0 (2026-12-16)

### Better
- The mixer's console has narrow channel strips, like Logic's, so many more inputs fit side by side. Each strip reads top to bottom: name, source, effects, send, pan, levels, the fader with its meter, then Mute, Solo and Hear, and a name plate in the strip's colour.
- To call ends the console the same way, with its own Mute, Solo and Hear row and name plate.

### Fixed
- On Windows 11, the Low latency guitar engine keeps its precise timing while no window of it is showing, so the guitar and vocals it sends to the call drop out less.

## 0.11.3 (2026-12-16)

### New
- On a phone, a long press on a message opens a sheet from the bottom: quick reactions on top, then Reply, Copy text, Copy link, Mark unread, Pin, Forward, Save for later, Edit and Delete, each with its name.
- On a computer, every saved room stays live in the background: its unread pill and @mention count in the room rail update as messages arrive, with that room's notifications and message sound, and DMs and rings reach you there too. Hosted rooms get the live pill as well.

### Better
- On a phone, the mixer is now a simple list of cards. Each input has its device, a level slider, and Send, Hear and Mute buttons, with Adjust for trim, noise, gate, EQ and pan. Each friend gets a row with their volume and Mute. Scenes, Protect and music mode are in the ⋯ menu. Computers keep the full console.
- On a private server, Server access (who may use its rooms) has its own page in User settings. Older accounts get a Sign in with Discord again button there.
- Changing a password shows a short "Password saved" note at the top.
- On an iPad or another touch screen wider than a phone, the buttons, channel rows, headings and settings controls are finger-sized, and text fields no longer make the page zoom in when you tap them.
- On an iPad, the message box stays above the on-screen keyboard while you type.
- In a song on a touch screen, a track's EQ and stereo/mono buttons and a take's × show without hovering.

### Fixed
- Reconnecting at the same moment as another copy of yourself no longer lets a second you into the room, or past the check that keeps names unique.

## 0.11.2 (2026-12-16)

### New
- A "Check for updates" button next to the version (on the join screen and in User settings > App), and in the tray menu: it says "You're up to date", or starts the update. On the web app it looks for a newer version.
- Room admins can delete a room for everyone, from the Danger zone at the bottom of Room settings. Its chat, songs and settings go, and everyone's app forgets it. Recordings kept in a linked Google Drive stay in that Drive folder. A hosted room is deleted from the host's own app and starts over empty.

### Better
- On phones, Jams has its own tab next to Chat, Voice and People: Scheduled jams and the songs, one tap away instead of at the bottom of the menu.
- The phone top bar is lighter: ☰, the channel, Search and ⋯. Pinned messages, Mentions, Saved messages and the channel's notifications are under ⋯, and the channel name no longer wraps on small phones.

### Fixed
- In the desktop app, a jam's MIDI regions bounce again. The first bounce after the app started could wait for weeks, so friends kept seeing "Waiting for … to bounce".

## 0.11.1 (2026-12-16)

### New
- Click your picture for a status menu: Online, Idle, Do Not Disturb (for 30 minutes, 1 or 2 hours, or until tomorrow) and Invisible, then your custom status and Edit profile.
- While Do Not Disturb is on, the bell shows a red dot too.

### Better
- A strip's settings are tidier. Its fader sits in the header next to its name, and presets and Reset strip are in a ⋯ menu. On/off settings are switches, and the dropdowns are now pickers with icons and a line about each choice.
- Low latency strips show their chain as one flow: IN, your effects, AMP, then OUT. The status is one line under the chain (latency, buffer, driver, plug-ins), and the latency is coloured green, amber or red.
- A DRY chip on each strip shows whether it also records a dry copy, and turns it on or off with one click. In the jam room, an armed track shows a small DRY tag.
- Adding an effect explains the choices, and Get free effects is at the bottom of that list.

## 0.11.0 (2026-12-16)

### Better
- Rebounce runs faster than real time when it can (built-in effects and your plug-ins); a rack with the TONE3000 amp still renders in real time, as it sounds right only that way.

### Fixed
- On a phone or tablet, a menu opened by a long press stays open when you lift your finger. A tap outside it closes it without tapping what was under it.
- On an iPhone, What's new and Sign in no longer run up under the status bar and Dynamic Island.
- On a phone turned sideways, the bottom menus and the call's More menu keep clear of the notch.
- On phones, a few small controls are easier to hit with a finger: reactions, a message author's name, the status's emoji and clear buttons, the profile colours, People's group headings, Mentions' links, What's new's buttons and every on/off switch.
- In a song on a phone, tapping the read-only tempo no longer zooms the page.
- The Low latency engine now quits when a plug-in window was still open as its effect or input was removed, instead of running until you quit.
- In a song, S, M, L and XL (and Alt + scroll) size every track again, including one whose edge you dragged, and picking the size that is already picked works too.
- In a small window or at a big zoom, the message box keeps room to type: its buttons move under it instead of squeezing "Message" into one letter a line, and it goes back to one line high when the window is wider.

## 0.10.4 (2026-12-16)

### New
- In-game overlay (desktop): turn it on in User settings > Voice and audio to see who's in the call, with a ring on whoever's talking, in a corner over your game. Press Ctrl/⌘ + Shift + O to click Mute or Deafen on it, then press it again or click your game. It works over windowed and borderless games.

### Better
- Jam: each take shows its own download and upload. A take still downloading shimmers with a bar along its bottom, your new take appears right away as an outline where it lands with a ring showing how far its upload is, and a track shows a small ring while any of its takes are moving. A chip by the transport counts the takes still loading. Nothing blocks: you can keep playing and editing meanwhile.
- Right-click someone in voice: their connection shows as small chips (Direct, 40 ms, 0% loss), with the full breakdown behind the ⓘ. The menu is narrower, their volume is the same slider as everywhere else, and Mute for me is a switch.
- The call's ⋯ menu no longer lights its first item when you click it open.

### Fixed
- Downloading a file a friend shared in chat now fails less often: when their browser now and then refuses to set up the connection, it tries once more instead of saying "Download went wrong".
- A new version is no longer held back when its Mac build waits a long time for a build machine.
- A hosted room's soundboard search is limited and cached as on the room server, so one friend can't flood MyInstants through the host

## 0.10.3 (2026-12-16)

### New
- In Mix, a take flipped to Dry has "Rebounce through the rack" in its menu: it plays the take through its track's rack and records the result as a new take in the same folder, so the old sound stays one click away.

### Better
- The web app opens about twice as fast on a slow phone connection: its code now comes as one file instead of 45 (on a throttled 3G phone, from about 9 s to 4.6 s to reach the room).
- The jam room's menus (a take's, a track's ⋯, + Track and a track's Input) have an icon on every row and their keys on the right, and Delete is red. A track's size is one Height ▸ row with S, M, L, XL and Fit, Low latency inputs show ⚡ LL, and + Track lists the instruments by name.
- Jam: the "recording through the browser" timing warning is no longer squeezed into the toolbar. An armed track gets a small amber ! on its R instead; click it to see why, with a button to turn on Low latency or to set the recording offset.
- A track's rack (and a Low latency strip's) is easier to read: each effect is a row with its on/off lamp, its name and where it's from, and a ⋯ menu with icons. The amp and the input and output channels are pickers instead of plain dropdowns, and the effect list shows an icon and a short line for each effect.
- Settings fill the window and have a search box: type a word and pick a setting to jump straight to it, in User or Room settings.
- The settings list is grouped like Discord's (User settings, App settings, your room, People), with the version and What's new at the bottom, and Room settings ends with a red Danger zone to leave the room.
- The bell's Notification settings opens straight at Notifications.
- On a phone, settings open at the list; tap a section for its own page and Back to return.
- User settings and Room settings open as one wider window with a list of sections on the left: pick a section to see just it, or move through the list with the arrow keys. Admins see their room's sections in the same list.
- Audio quality, song chat notifications, the message sound and zoom are proper pickers now, and a room emoji's picture is chosen with a button that shows it.

### Fixed
- Accounts: a room saved on one of your devices no longer disappears when another device joins a different room. Your saved rooms are now merged across devices, and a room you forget is forgotten on all of them.
- Accounts: setting a first password on a Discord-only account now shows a recovery code. Setting it, or unlinking Discord, needs a sign-in from the last few minutes.
- Hosting a room on Windows: shutting down, restarting or signing out with the app in the tray no longer loses the newest chat messages.
- Jam room on Windows: a downloaded or imported file no longer fails because a virus scanner briefly holds it, and a failed download no longer leaves a partial file behind.
- Deleting a take you recorded over part of a take folder now shrinks the folder back to the takes it still has, instead of leaving a silent stretch where the deleted take was.
- A hosted room keeps its bans after the host's app restarts
- A busy hosted room saves each message on its own instead of rewriting the whole chat history every time
- A jam track played through its own rack with Send on now reaches friends in time with the rest of its track, instead of a few milliseconds early.

## 0.10.2 (2026-12-16)

### New
- Jam tracks can be short or tall: S, M, L or XL beside the zoom − + (or Alt + scroll wheel), and Shift+Z fits every track in the window. Drag a track's bottom edge to size just that one (double-click it to put it back). A short track keeps its name, M S R, volume and meter, with the rest in its ⋯ menu. Each song remembers its heights on your computer, and Settings > Jam room sets the size new songs start with

### Better
- Every volume fader looks, sizes and reads the same, in dB: the mixer, the Console, a jam track, a friend's volume, a share, the soundboard and the backing track. 0 dB is unchanged, a double-click puts it back there, and Alt (Option) while dragging moves it finely.
- The bell above a channel is a short menu now: pick All, @mentions or Nothing in one tap, mute the channel for a while, and find the room's own settings in their own row.
- A channel's and a room's right-click menus are shorter: Notifications and Mute each open a small side menu showing what's set.
- A muted channel's bell turns amber with a line through it, so you can see it's muted, and it says when the mute ends.
- A person's card looks like a profile popout: a bigger picture with their status dot over a band in their color, their custom status, and chips for their voice channel, their delay, Admin, Guest and "Muted for you"
- The card's actions sit in one row: Message, Call, a volume fader for them, and a ⋯ with Mute for me, Mention and Copy name, plus a Moderation group (Make admin, Kick, Ban) for admins
- Menus look and behave the same everywhere: every right-click menu, ⋯ menu and the bell's menu has the same rows, icons lined up, shortcuts on the right and danger items in red.
- A menu opened with the mouse no longer starts with its first item highlighted; opened from the keyboard, the first item is ready for the arrow keys.

### Fixed
- In an invite-only room, reconnecting no longer resets your connection's daily limit on saved messages
- Your other rooms in the rail show their @mention counts even when a busy channel there has news too
- Removing one person's access ends their peek at the room's activity too, as a kick does
- "Last seen" in the Offline list counts days in your own time zone, not UTC
- Changing a room password now says that people with access still get in, and how to keep someone out

## 0.10.1 (2026-12-16)

### Better
- A more consistent look: one set of sizes, spacing and colours across the app.

### Fixed
- One chat message with a link like `pf:toString/1`, or a channel named `constructor`, no longer stops the room loading for everyone.
- Switching rooms or reconnecting no longer loses what you read, so your other devices clear those channels too.
- Messages you send from your other device no longer show as unread.
- Private server: someone new, joining a room from an invite, now lands in that room after Sign in with Discord, under their Discord name, instead of on the join screen.
- Accounts: settings you removed no longer pile up on the server for ever. A long-used account could fill up and stop syncing new settings; old removals are now cleared, and nothing you still use is touched.

## 0.10.0 (2026-12-16)

### New
- A Blurple colour scheme that matches Discord's dark look, headers and channel names included: pick it in User settings > Appearance
- Notes on parts of a song: select a take or drag the cycle on the ruler, then press N (or right-click the ruler or a take) to leave a note for everyone, with @mentions. Each note is a flag on the ruler, a range is shaded over the tracks, and anyone can reply or mark it resolved.
- A Notes button in the song lists every note in song order (Open, Resolved, Mine, @me); click one to jump there and press Space to play from it. You get a notification when a note mentions you or someone replies to yours.

### Fixed
- Jam room (desktop), Mix: the Console view now shows each track as a real mixer strip: full name, inserts, EQ, Input, pan, M S R in one row, and a fader with its scale, meter and dB readout. Every strip is the same height and width, and they scroll sideways when they don't fit.

## 0.9.0 (2026-12-16)

### New
- Statuses, like Discord: click your picture to pick Online, Idle, Do Not Disturb or Invisible, and set a custom status with an emoji. Each can clear itself after 30 minutes, an hour, 4 hours or at the end of the day.
- A status dot on every picture: green when online, a moon when idle, red when Do Not Disturb is on. Invisible friends show as offline.

## 0.8.0 (2026-12-16)

### New
- Signed in, what you've read now follows you: read a channel on your phone and it's read on your computer too, within half a minute or as soon as you look away. Guests keep it on each device as before
- Your other rooms in the rail show a red count when someone @mentions you there (signed in), next to the white dot for new messages

### Better
- Unread is easier to see, like Discord: an unread channel, DM or song chat shows its name bold and bright with a small pill at the left edge, and a muted one never looks unread. DMs show how many new messages they have
- Opening a channel with new messages shows "N new messages since …" at the top while they're above where you are: click it to jump to the first one, or Mark as read. Esc marks the channel read and Shift+Esc the whole room. DMs and song chats have Mark as read in their right-click menu too

## 0.7.1 (2026-12-16)

### Fixed
- Room admin now follows your account to every device you sign in on
- Voice stays snappier when your connection is busy; hover someone's ping to see why it's slow

## 0.7.0 (2026-12-16)

### Better
- Under the hood, the app's code is now split into proper modules, so fixes and new features can land faster and more safely. Nothing should look different; if anything seems broken, tell us

## 0.6.0 (2026-12-16)

### Better
- The app's own code is packed into fewer, smaller files, so installs and updates have less to unpack

### Fixed
- On Mac, other programs can no longer use Ping Floyd's mic, camera or screen permission

## 0.5.10 (2026-12-16)

### New
- Magic words: some words in a chat message now set off an animation for everyone. Finding them is up to you. Room admins can switch each one on or off, and make their own, in Room settings > Magic words.

### Fixed
- A message with two chat effects plays both.
- In a song's Mix view, Console no longer sits on top of the jam voice button: the header keeps every button apart at any window size, and when it gets narrow the buttons shrink to their icons
- The song bar's Plays for (Just me, Into the call, Everyone) is a picker with icons, and each choice says what it does or what it needs

## 0.5.9 (2026-12-16)

### New
- Turning baby talk on or off now plays a fanfare for everyone in the room: a banner, rattles, a shower of bottles and teddies and a music-box lullaby with a giggle when it starts, and a pacifier popping off with a "waaah" and a ta-da when it ends. Everyone's picture ripples into a baby and back.
- The message box has a formatting bar, like Teams: press **Aa** for bold, italic, underline, strikethrough, code, links, lists, quotes, spoilers and headings, or use the shortcuts (Ctrl/⌘ + B, I, U, K and more). Formatting shows as you type, and pasting from a web page or Word keeps the bold, links and lists. Messages can now have underline, quotes, lists and headings too.

### Better
- Jam room (desktop): recording is set up on each track now, like a DAW. Pick the track's Input and press its R; Record records every armed track in one take. The R1 / R2 buttons next to Record are gone.
- A track's Input is a chip with the input's colour, name and a small meter. Click it for a menu of your inputs, each with a live meter, or "No input".
- + Track can start an audio track with an input, already armed. With nothing armed, Record still records your Low latency guitar (else your first input) onto a new track.
- Phones: every button is at least finger-sized, the smallest text is a little larger, and a channel's bell opens its menu as a sheet from the bottom.
- Easier to read: the green Join buttons, GIF and / in the message box in Light, the "Notifications are blocked" warning in Light, the time on a message that mentions you, and code colors in Light.
- Phones: a friend's screen share is one line over the chat until you press Watch, long room and song names get more room, and the song says recording is in the desktop app.
- Phones: opening the app on a slow connection says "Loading…" instead of an empty card, and on its side with the keyboard up the chat gets the top bar's room too.
- iPhone: the top bar stays in place while you type.

### Fixed
- Links to GIFs from any site show the GIF.
- Dragging a clip to the edge of the song scrolls it, and a song's first track can always be dragged

## 0.5.8 (2026-12-16)

### New
- Colour schemes (Slate, Midnight, Aubergine, High contrast, Follow system) and an accent colour: User settings › Appearance shows each theme as a card with a little preview, and the accent swatches (or any colour you like) change buttons, links and focus rings. Both follow your account to your other devices.
- You can change your name with /nick <name>

### Better
- Baby talk is much babier, with lots more babies that reshuffle each time it starts, and chocolate milk gets the baby treatment too.
- A message that matches several chat effects plays them all at once.
- Jam room, Mix (desktop, Low latency): works on any song now, with or without dry takes. Every track plays through its own effects, like a channel insert. A new track starts empty, so it sounds exactly as recorded until you add something.
- Each track header in Mix shows its inserts in place of the Rack button: the effect names with an on/off dot. Click one to open it, + adds one, drag to reorder, and ⋯ opens the whole rack. "Re-amp this track" now flips all of a track's takes that have a dry copy.
- A Console button in Mix shows the tracks side by side as channel strips, with inserts, EQ, pan and a fader with a meter.
- The Jam / Mix switch is bigger and sits in the middle of the song's header. Mix tints the song so you can tell, and X switches between them. In the web app the switch shows Mix greyed out, because it needs the desktop app.

## 0.5.7 (2026-12-16)

### New
- Jam room, Mix (desktop, Low latency): each track gets a Rack button, the same rack as a mixer strip (effects, the amp, TONE3000). Clips you flip to Dry play through it, and "Re-amp this track" sends all of a track's clips through it, for example a DI track. Only you hear it, and it's saved on this computer for that song and track.
- Admins can turn on baby talk with /babytalk 🍼
- Files and pictures you share in chat (up to 25 MB) are now kept in the room, so friends can download them after you've left. They're kept for 30 days, or for as long as they're pinned. Bigger files, and files shared in a full room or a self-hosted room, still go straight from you while you're in the room.
- Type chocolate milk 🥛
- Right-click (or long-press on a phone) almost anything for its menu: a person, someone in voice, a voice channel, a room in the side rail, a song in the Jams list and a track in the song. Text channels, messages and takes have the same new look, with icons and shortcuts.
- A person's menu has their volume and Mute for me, Message and Mention; admins also get Kick and Ban.
- The bar over a message is smaller: your three most-used reactions, Reply, Edit, and ⋯ More for the rest. On a selected message, R replies, E edits, + reacts and Delete deletes.
- Channel links: Copy link on a text or voice channel pastes a link that opens it.
- Desktop notifications for jam activity: when someone starts jamming in a song's jam voice (once per song every 10 minutes), makes a new song, or adds a take (off by default). Each has its own switch in User settings > Notifications, on the web app too.
- An @mention in a song's chat now shows a count on the song in the Jams list, like a channel.
- In the jam room each audio track has an Input picker under its volume: choose which of your mixer's inputs records onto that track, and Record arms it. A Low latency input also gets a Rack button there, which opens the same rack as the mixer (inserts, amp, plug-in windows) without leaving the song. Both are in the desktop app. During a take the rack still works; the Input waits until you stop.
- Rooms on the room server remember who they've let in. Once you've joined a room with its password, you get back in without it, even after an admin changes the password. A ban still keeps someone out.

### Better
- Raise hand is gone; Click for everyone and Clip that moved into ⋯ More on the call bar. While either is on, a chip on the bar shows it: click the metronome chip to stop the click for everyone.
- Dragging a mixer strip or a jam track by its grip feels physical: it lifts and follows your finger or pointer, the others slide aside to show where it will land, and it settles into place when you let go. Near the edge, the mixer or song scrolls by itself. Press Esc mid-drag to put it back. With reduced motion on, it moves without the animation.
- When R routes an input onto a track, its header shows a proper input meter: green, amber and red segments with a peak hold, a clip lamp, and the input's colour on its edge. It says No signal after 3 s of silence, so a wrong input shows before you record. R pulses red while you record.
- A browser input's meter now moves before recording even with the call and the mixer closed.
- On the official server, Sign in with Discord now leads the start screen. If your Discord name is not on the list, it says so and offers Host a room.

### Fixed
- Signing in with Discord on the desktop now says so: the browser tab tells you it is finishing in Ping Floyd and that you can close it, and the app shows "Signed in with Discord as" your name.
- The jam room's chat no longer makes a sound on every message when you're signed in on two devices: your own messages, sent from your other device, stay quiet.
- The jam room's Play and Pause work on the first press.
- A screen share that was still starting when you were taken out of voice (your channel or the song's voice was deleted) now stops, so friends in your next call don't see your screen unasked.
- In the mixer, a mic that's unplugged no longer switches over to your computer's default mic when another strip already uses that mic. Before, you were heard twice as loud, or a DAW strip with Hear on could feed back. Its strip now says the mic isn't plugged in, and it comes back when you plug it in again.
- Signing in with Discord to join a room takes you straight into it.
- Signing out takes you back to the start screen.
- Tenor share links show the GIF.

## 0.5.6 (2026-12-16)

### New
- The official server is now private to the developers. Host your own room with Host in the desktop app.
- Songs have a Jam / Mix switch (desktop). Jam is the song as everyone hears it. Mix is your own view: a take that has a dry recording (before your amp, effects or noise suppression) gets a Dry/Wet button, and only you hear Dry. Pressing Record switches you back to Jam.
- The member list now has Online, Guests and Offline groups, each of which you can fold. Offline lists signed-in friends who have been in the room before, greyed out, with when they were last seen. Leaving a room (or being removed) takes you off it, and anyone not seen for 90 days drops off. Self-hosted rooms look as before.

### Better
- On a Mac, turning Show Dock icon off now tells you when macOS's "Show suggested and recent apps in Dock" is on, since Ping Floyd can still appear in the Dock then, with a link to Desktop & Dock settings.
- Jam room: a take recorded over only part of an earlier take on the same track now keeps all of it. The take folder grows to cover both: the new take plays where you recorded it and the old one plays around it, and the old take is still one click away in the folder

### Fixed
- The message toolbar no longer covers a message while you edit it.
- The mixer button closes the mixer when it's already open, instead of reopening it.
- In the web app, the mixer's Friends tab no longer shrinks to a thin bar: it keeps the Inputs tab's size, so the Output row and your friends' faders show.
- The mixer's Friends tab follows the window when you resize it.

## 0.5.5 (2026-12-15)

### New
- Each jam track has an EQ (hover its header, then EQ): a high-pass, plus Low, Mid and High. Like a track's volume and pan, it's part of the song, so everyone hears it, the web app and exports too.

### Better
- Signing in with Discord on the desktop app now opens the app for you, on a proper page.
- Idle members now show a small sleep badge instead of a yellow ring.

### Fixed
- Unplugging your audio interface while you record a Low latency take now says that the interface stopped, instead of blaming the low latency engine. The message stays after the take is saved.
- Low latency takes recorded with a Mac's built-in or USB mic now count all of the delay macOS reports for the mic and for the speakers or headphones, so they line up with the song. Before, part of it could be missed, and the take landed late.
- Signed in on more than one device, you show up once in the member list. Hover your name to see which devices you're on.
- Joining voice on a second device moves you there, and the first device leaves voice but stays in the room, so you don't hear yourself twice.
- A mixer strip keeps its colour when you move it.

## 0.5.4 (2026-12-15)

### New
- Jam: a strip can record a dry copy of each take (before noise suppression and the gate), kept on your computer to re-amp later. Turn on "Record a dry copy" in the strip's settings.
- Mic strips in the mixer have an EQ: a high-pass, and Low, Mid and High bands, the same as the built-in EQ on Low latency strips. It works in the web app too.
- The jam room tells you once when you record through Bluetooth headphones or a Bluetooth mic: Bluetooth adds delay, so use wired headphones or Low latency for recording.
- Low latency strips have a Record a dry copy switch (off by default) for re-amping later.
- The picture viewer zooms: click a picture for actual size, scroll or pinch to zoom, drag to look around, and press + − 0 1 on the keyboard. Right-click a linked picture to open it in your browser.

### Better
- The room server is ready for rooms you aren't looking at to stay connected cheaply: such a connection gets only the messages you haven't seen, and rooms save less each time anyone joins

### Fixed
- Closing the mixer while it was still applying a change could leave your Low latency inputs silent (no Hear, nothing sent to friends) for up to 30 seconds.
- A file or video from chat no longer gets stuck on "Connecting…" now and then: a connection the browser refuses is tried again at once.
- Switching rooms or leaving while your take is still uploading now asks first, instead of cutting the upload without a word.
- In the jam room, pressing Play then Stop quickly (Space twice) right after opening a song now stops it. Before, the song could start playing anyway. Closing the song at that moment no longer leaves its click scheduled in the background.
- On a Mac, Ping Floyd refuses to start with debugging switches another program could use to listen through your mic, camera or screen.
- Chat search in a room on the room server now ignores case for accented letters too: "élan" finds "Élan".
- Turning an input down and sending it to the call at the same moment no longer lets a split second of it through at the old level.
- Changing a song track's volume and muting it at the same moment no longer lets a split second of it through louder.
- On a phone turned sideways, the web app keeps clear of the notch, and the tabs take less room.
- Room settings and the jam room no longer sit under the iPhone status bar.

## 0.5.3 (2026-12-15)

### Fixed
- Signing in with Discord no longer passes through a page Chrome can flag.

## 0.5.2 (2026-12-15)

### Better
- Up arrow in the message box brings back your earlier messages, to send one again (Down goes back, Esc puts back what you were typing); Right arrow on one edits it instead

## 0.5.1 (2026-12-15)

### Better
- In the jam room, a take recorded through the guitar engine lands right after you stop: it is saved as you play instead of being converted afterwards (a few seconds less wait with many strips recording)
- Opening the mixer without a Low latency strip no longer keeps the Low latency engine running for 30 seconds: it lists your devices and quits within 5 seconds (a little less CPU and battery).

### Fixed
- Signing in with Discord from the desktop app no longer bounces through a page Chrome can flag as dangerous. The browser tab now shows a 6-digit code: type it into Ping Floyd to finish (it keeps a sign-in link someone sends you from giving them your account).
- A room you host no longer loses its chat history if the file is busy when hosting starts (for example a virus scanner is checking it): hosting asks you to try again instead
- One person sending messages non-stop can no longer stop everyone from joining any room for the rest of the day. Each connection now has a daily limit in each room, far above what friends use, and can make at most 5 new rooms every few months

## 0.5.0 (2026-12-15)

### New
- Mac: the menu bar icon now matches the menu bar (black or white, like other apps), with the unread count beside it
- Mac: "Show in menu bar" and "Show Dock icon" switches, in User settings > App and in the menu bar icon's menu
- Room settings: admins can turn on "Anyone can join without a password". The room keeps its password, so turning it off again brings it back; people already in the room stay

### Better
- Your chat messages and DMs show the moment you send them (dimmed until the room has them); one that fails says "Not sent" with a Retry button
- On a Mac you hear yourself about 5 ms sooner.
- Switching rooms from the rail no longer shows the connect screen: the app stays up and says "Connecting to <room>…" at the top until the room is in

### Fixed
- A small GIF you send from your photos (under 75 KB) now plays in chat instead of showing as a still picture, and you can send one in a direct message too
- After the guitar engine restarts, a Low latency strip turned far down (or out of the call) no longer sends a short blip into the call.
- If the Low latency engine stops just as you press Record, recording no longer starts without it: it says recording didn't start.

## 0.4.2 (2026-12-15)

### Better
- Under-the-hood clean-up so fixes come faster; nothing changes in how the app works.

### Fixed
- The volume slider on a shared screen is its proper size
- The reply bar's × is easier to tap on phones
- A take recorded through the browser no longer stops by itself about 30 seconds after you close your last Low latency strip.

## 0.4.1 (2026-12-15)

### Better
- The Low latency engine now quits by itself 30 seconds after nothing uses it (mixer closed, no Low latency strip, no bounce), instead of running until you quit Ping Floyd. It starts again when you need it.
- Leaving voice no longer leaves a bit of the call's audio mix behind in memory each time.
- In a room a friend hosts from their app, the app now sends a key made just for that room instead of your own, so the host can't pretend to be you elsewhere. Songs, tracks and takes you made there before this update no longer show as yours (an admin can still manage them). Rooms on ping.shittydev.com are unchanged.

### Fixed
- Files kept in the room's Google Drive all go to its trash when their messages age out of the chat history, not just the first 40.
- A file download from chat no longer fails now and then with "Download went wrong".
- A Low latency take now stops when it reaches the room's 50 MB a file while it records, and says why, instead of recording on and then being refused at upload. A linked Google Drive has no such limit.
- Jam: recording with Punch just past the loop no longer goes round the loop for ever in the desktop app without a low latency guitar strip; it plays on into the punch and stops itself.
- On a Mac, unplugging your audio interface (or your headphones dropping off) now shows the interface as lost, instead of quietly moving your guitar, the backing track and the click to the laptop's mic and speakers.
- In a jam song, Play with the playhead past the last clip (after deleting a take at the end, say) now plays from the top, instead of doing nothing and only jumping the playhead back.
- Regions you drag into your DAW are no longer deleted after 30 days, so a saved project keeps its audio.

## 0.4.0 (2026-12-15)

### New
- Call tiles and the voice list show who is muted or deafened, with a crossed-out mic or headphones, like Discord.
- Signal bars next to each friend in a call show how good their connection is (green, amber or red); hover them, or open their card, for the delay, packet loss and jitter.
- Channels can have a topic: admins type /topic and a line (up to 200 characters), and it shows in the channel header for everyone
- Search understands filters: from:name, in:channel, has:link (or file, image, riff), and before:/after: dates like after:2026-12-01
- An @ button in the chat bar lists every message that mentioned you, with the new ones lit; a click takes you to the message
- A status line under your name (User settings > Status), "Idle" after 10 minutes away, Do Not Disturb shown to friends, and (desktop, opt-in) "In Reaper" or whichever DAW is open
- With a Google Drive linked to the room, a file you share in chat can be kept in the room's Drive (the upload button on its card), so friends can still download it after you've left
- Room emoji: admins add small pictures in Room settings, and everyone uses them as :name: in messages and reactions
- An emoji picker by the message box (the smiley), and typing a colon and a few letters (:fire) suggests emoji
- React to a message with any emoji: the new smiley-plus in a message's tools opens the picker
- Forward a message to another channel, a song chat or a direct message with its Forward button. It shows who wrote it and where, and a forwarded riff plays the same recording (nothing is copied)
- A light theme: User settings > Appearance > Theme > Light (Dark stays the default).
- YouTube, Spotify, SoundCloud and Bandcamp links in chat show a card with the title, artist and picture. Click it to open the link in your browser. The room server looks the link up, so those sites don't see your address (the picture still loads from them).
- Videos shared in chat play right in the chat: press Play on the card (no need to download and open them elsewhere)
- A soft blip when you mute, unmute, deafen, undeafen or leave voice, so hotkeys, pedals and the tray give feedback while the window is hidden. Push-to-talk stays silent. Turn it off in User settings under Notifications.
- Polls in chat: type /poll Which song? | Creep | Wonderwall (put 2h or 3d first to close it later). Everyone taps an option and bars show the votes. Older apps see the question as text
- Press the up arrow in an empty message box to edit your last message.
- Alt + Shift + Up or Down jumps to the previous or next channel with unread messages.
- A message has a new "Copy link" button. Paste the link in a message and it shows a quote of that message; click it to jump there.
- Right-click a channel for Mark as read, its notification level and mute.
- Alt + click a message, or use its new "Mark unread" button, to mark a channel unread from there and come back to it later.
- Raise your hand in a call (the hand button, or Ctrl/Cmd + Shift + H): everyone sees it on your tile and in the voice list, numbered in order. It goes down when you click again, leave, or start talking.
- Ring a friend into voice: in a voice channel, open their card and press Ring. Their app rings for up to 20 seconds, flashes in the taskbar or Dock and shows a notification, even from the tray; Join puts them in your channel. Do Not Disturb shows the ring silently. Works in the web app too.
- Scheduled jams: the calendar button by the room name plans a jam (a title, a time, a voice channel); friends tap Going and get a reminder 10 minutes before
- Add to calendar saves the jam as a calendar file for your phone or computer calendar
- Invite people: the new button by the room name copies a link that opens the room, password included, so friends just tap it
- In the desktop app, paste an invite link into the Room box: it fills in the room and its password
- Your other rooms show a small white mark on the left when they have new messages (checked every few minutes)
- Save a message for later with its bookmark button, and open the Saved list from the bookmark by Pins. Each saved message can have a reminder (in 1 hour, in 3 hours or tomorrow morning); it follows your account
- Pop a screen share out into its own window (the button at its top right), to watch it beside chat, the mixer or another app; the web app uses picture-in-picture
- A friend's screen share now shows a Watch button: it only comes to you (and uses their upload) once you click it, and Stop watching turns it off again
- When you share, your screen shows who is watching
- After an update, a small "What's new" note by your name shows what changed.

### Better
- Works better with a keyboard and screen readers: the member list, the song's playhead, chat and direct-message announcements
- Member names are easier to read; the message box's focus ring is quieter after a click (Tab brings it back)
- Call buttons look the same on phones and computers: round, with a clear red fill when muted or deafened and a small press effect.
- Camera and Share keep their icon while on; the dock shows tidy tooltips, and the loudspeaker button no longer looks like a warning.
- In a call on a computer, the member list steps aside so the call gets the room.
- On a phone, the Voice tab shows the channel name on top instead of a separate status row, two people get wider tiles, and the volume sheet slides up with a handle.
- The voice channel you are in is highlighted in the sidebar.
- A friend whose call is still connecting shows as dimmed with "Connecting…", and the voice status turns amber until everyone is connected.
- A red LIVE tag shows next to whoever is sharing their screen; click it to watch.
- The call says "Waiting for friends to join…" when you are alone, new tiles fade in and out, and the camera preview says "Starting camera…" while it opens.
- A picture you send shows as the picture itself, with its name and size under it and Download on hover
- The bell over the chat opens a menu: pick All, Only @mentions or Nothing, or mute for a while
- Message buttons stand out from the message and appear without a jump
- Recording a riff: Discard and Send sit together at the right, Send last
- The member list is roomier, with bigger pictures
- Direct messages in the sidebar show your friend's picture; the × to close one appears when you point at it
- Text channels have a # icon like the voice channels' speaker, and a new channel or DM starts with a welcome
- The quick switcher (Ctrl/⌘ + K) shows an icon or picture on each row
- Sign in with Discord right from the start screen; a username or joining as a guest still work
- A room's Google Drive has a limit now: takes and files kept from chat share 10 GB, and one person can use at most half of it, so nobody can fill the admin's Drive by accident. Past it the app says so and nothing is uploaded.
- Linux builds are no longer made: Ping Floyd is for Windows and Mac (the web app still works anywhere).
- You can edit and delete your own chat messages after restarting the app or reconnecting, not only during the visit you sent them.
- Scheduled jams: the Delete button on one you made stays after you change your name
- Ping Floyd uses less battery and CPU while it sits in the tray
- The song's playhead moves smoothly on long songs and takes less of the computer's time while playing.
- In a song, messages pop up over the tracks instead of pushing them down, and the zoom buttons sit in the corner above the track names instead of over your takes.
- Fades show their edge, new takes and waveforms appear smoothly, and a track's R blinks while it records.
- The mixer is roomier: strips side by side with no scroll bars inside them; friends' volumes, audio quality and scenes moved out of the way.
- In the mixer, each friend is now a strip like your inputs: their picture and name on top, a fader and meter for their voice and one for their instrument, and Mute at the bottom.
- Unnamed inputs are called Voice, Instrument and so on instead of repeating the device name, every strip has a color, the remove button shows when you point at a strip, and Add input is a small tile.
- Mixer meters now read on the same scale as the fader beside them, so 0 on the meter is 0 on the fader. To call has its own scale.
- The mixer is calmer: Send (now labelled) and Protect show their usual on state as an outline, empty boxes in a big window are gone, and the buttons read Mute then Solo like other mixers.
- On a phone, the Voice tab lists the voice channels with who is in each and a Join button.
- Tapping a voice channel in the side menu no longer joins straight away: it shows that channel, and Join confirms.
- In a call, the Voice tab shows a small green dot instead of a second highlighted tab.
- A half-typed message is now kept for each channel, even after you restart the app, and a pencil in the list shows where you left one. Drafts older than a week are dropped, and they stay on your computer.
- The Host screen says when to use Tailscale.
- The green ring around whoever is talking no longer flickers between words, and a busy call is lighter on your computer.
- Menus, popovers, cards and headers stand apart more clearly, with one look for hover, selected and disabled.
- Dialogs, menus and the phone drawer now glide in and out instead of popping, and buttons give a little press when tapped. Reduced motion in your system settings turns it all off.
- Kick asks first, like Ban
- The admin menu on someone's card says whose it is (on a phone it covers the card)
- A larger name on a person's card, and your own picture shows right after joining
- On a phone, GIFs, the soundboard and a person's card slide up from the bottom, like Account
- The phone drawer's section headers are evenly spaced
- Settings: Sounds is its own section, and the header gets an edge once you scroll
- Desktop notifications show off, with a warning, while the browser or system blocks them
- Push-to-talk is an on/off switch with a Set key button
- The default name color looks like "no color", and your picture shows a camera when you point at it
- Room settings: voice channels by the names in the sidebar
- Text sizes, titles, corners and spacing are more consistent across the app.

### Fixed
- Add app and Low latency work again without a restart after a failed start
- A file sent to the room's Google Drive must really be the audio it says it is, as files kept in the room already must
- A song a friend plays for everyone now plays for you even if it starts just as you close that song
- Leaving voice while "Reconnecting…" shows now hangs up for your friends as soon as you're back, instead of leaving you in their call for up to 20 seconds.
- A backing track no longer causes dropouts when the disk is busy.
- Hosting a room in the app: one malformed message from someone on your network could crash the app. It is now ignored.
- A Gain, Fades or region menu left open in the song's own window no longer changes another song when you open one
- With Loop on, the playhead past the loop shows where the song really plays, and a punch after the loop stops by itself
- A take recorded onto a track someone deleted before it uploaded now uploads onto a new track instead of failing every time
- A long take that is too big for the room (over 50 MB with no Google Drive linked) now offers Save to a file, instead of an upload that always failed.
- Old jam files (for example an MP3 with a long gap before its first sound) play in the desktop app again instead of skipping the local cache
- Songs open again in the web app on iPhones older than iOS 17.
- The mixer's peak line (the thin marker that holds the loudest recent level for a second) moves with the sound again instead of sitting still.
- Someone kicked or banned from a room can no longer see when its channels last had a message
- A poll you start keeps its options when a friend hosts on an older version of the app.
- Two people can no longer join a room under the same name.
- A hosted room's password lockout and bans now cover a whole IPv6 network, like the room server's
- Deafen pauses a playing riff again, and stops soundboard sounds that are playing
- On a short window the join screen scrolls all the way up to your name
- What you type on the join screen looks like typed text, not like its label

## 0.3.0 (2026-12-15)

### New
- Optional sign-in with a username and password, so your settings follow you between computers. Guests work as before.
- You get a recovery code when you sign up. Keep it: it lets you set a new password if you forget yours.
- Your saved room passwords and admin keys are encrypted, so only your own computers can read them.
- Audio quality: Max (the default), High or Data saver. Set it on the mixer's To call strip or in User settings. With Max, your voice goes out at the same top quality as your music.
- If friends are losing parts of your audio, a hint suggests High or Data saver.
- Adding a DAW strip checks that your DAW's sound is coming in: press play and it says when it hears it.
- Steps for your DAW: the app finds the DAW you have open and shows where to pick its output.
- An interface's Loopback input is picked as the DAW source for you, so no virtual cable is needed.
- Sign in with Discord: one click, no new password to remember. You can also link Discord to an account you already have.
- Already use Ping Floyd as a guest? A small card after you join says sign-in is here; Not now hides it for good.
- Signing in keeps your rooms, room passwords and admin keys, and signing out never takes away an admin key your account doesn't have.
- Every mixer strip has a Trim to turn a quiet or loud input up or down. Its meter turns amber when the input runs hot.
- A strip warns you when your interface is clipping, so you know to turn its gain knob down.
- Auto level (on by default for talking) can be turned off for each mic.
- Every jam song has its own chat: press Chat in the song to talk about it.
- Markers on a song's ruler: double-click the strip under the bar numbers (or press M) to add one, drag it, name it, and click it to jump there.
- Share a spot of a song in chat: the link opens the song at that bar for everyone.
- Jam room: + Track can make an instrument track (Keys, Bass, Pad or Drums). Drop or import a MIDI file to bring in its parts, and drag a MIDI region out as a .mid.
- Jam room: instrument tracks play. When you change one, your desktop app turns its MIDI into audio a moment later ("Bouncing…" on the track) and everyone hears it, the web app too. A region's menu has Bounce now.
- Songs have notes for lyrics, chords and structure (in the gear menu).
- Duplicate song makes a copy, so you can try an idea without wrecking the original.
- An armed track shows a little input meter, so you can see your mic or guitar is coming in before a take.
- Export can raise the song to just under the loudest it can go (normalize).
- Every jam song has its own voice channel: open the song and press Join jam voice to talk and play with whoever is working on it.
- In a jam voice, Play starts the song for everyone, friends who join later hear it from where it is, and your takes are heard live.
- A new message sound, "Uh-oh", and you can pick the classic one or your own sound file in Settings › Notifications.
- Click a friend's tile or their name in the voice list to turn their voice and their instrument up or down, just for you. Each has its own mute and a live level.
- The mixer has a My ears side: every friend in your call with their Voice and Instrument faders, your Output, Instr. off and Deafen.
- Notification settings like Discord: turn pop-ups, the badge, taskbar flashing and each sound on or off, set a room's default, and mute a room or channel for a while.
- A song's chat now notifies for every message unless you change it: User settings > Notifications > Song chats (or the bell in the song's chat).
- Low latency strips have built-in effects: Reverb, Delay, EQ and Compressor, at the top of the + list. No plug-ins to install.
- Click an effect's name to set it with sliders; your settings are saved with the strip.
- Scenes: save your whole mixer (every input, its settings and effects) under a name and load it back in one click, from the Scenes button on the mixer.
- Strip presets: save one input's settings and effects, then load them onto any other input from its settings.
- Signed in, your scenes and presets follow you to your other computers; plug-in settings stay on the computer that saved them.
- Protect (on the To call strip, on by default) turns loud peaks down before friends hear them, so a loud guitar or a shout doesn't distort. It adds no delay.
- Put the mixer's strips in any order: drag one by its grip (or press the arrow keys on it). Nothing you or friends hear changes.
- Put a jam song's tracks in any order: drag a track by its grip, or use its Move up / Move down. Everyone sees the new order.
- A Song strip in the mixer holds the backing track and the open jam song. They play for you even with every Hear off.
- Plays for: Just me, Into the call or Everyone. It starts on Just me, so a private song never goes out by itself.
- A pan dial on every mixer strip: put your guitar a little left and your voice in the middle, for friends and in your own ears.
- Vocal: sing into a mic on another input device (Other input) while a Low latency interface carries your instrument. Your voice goes to friends as voice, so Instr. off never mutes your singing.
- Jam takes record that mic together with the interface's inputs.

### Better
- Opening a busy channel is faster.
- Your audio now goes out at exactly the quality you picked, the whole call. On a weak upload it may break up instead of getting duller: pick High or Data saver there.
- The mixer reads like a DAW: dB numbers on every fader's scale and a peak number above each meter (click it to reset).
- The mixer uses less CPU on 120 Hz screens (MacBook Pro).
- The mixer uses plainer words: To call (what friends get from you), Hear (what you hear), Output (where you hear friends) and Instrument (instead of Guitar).
- Turning off Hear on your guitar no longer silences the backing track, the jam song or the click.
- One metronome: Click for everyone waits while a song plays for everyone, and in a jam voice it follows the song's tempo.
- Pan is a dial on each jam track, like in a DAW: drag up or down, or double-click to centre.
- Smaller downloads: the installers leave out languages and files the app never uses, and pack the rest tighter.
- Cleaner look: no overlapping buttons in the jam bar, mixer strips that fit at small window sizes, and tidier dialogs.

### Fixed
- Your instrument track no longer sends anything when there is nothing to send, which frees up your upload.
- If another app changes your audio interface's sample rate, or its driver restarts and can't reopen it, Ping Floyd now stops it and tells you, so you can pick it again instead of sending friends broken sound.
- A noise gate threshold you move while the mixer is updating is no longer lost.
- Install free effects no longer hangs when the download stalls.
- A take you armed but never recorded no longer comes back as a recovered take, and a working effect is no longer sometimes left out of the effects list after a scan.
- Hosting on your computer: chat written just as you quit is no longer lost, and friends whose connection dropped leave the room instead of staying listed.
- Reacting to or editing an older message no longer shows it under the wrong name.
- A file dropped on a song no longer lands in a different song if you switch songs while it loads.
- A friend whose download never starts can no longer block others from downloading your files.
- Only a room's admins can make someone an admin.
- A second input (like a vocal mic on another device) no longer slowly slips out of time with your interface over a long session.
- The song's Record button is back in its top bar (the "Just me" picker had stretched over it).
- After recording a take, the song played nothing until the app restarted.
- Recording in a song you hadn't played yet started from the wrong place instead of where you clicked.
- If the song's sound output stops while playing, the song now says so (press Stop, then Play).
- On a Mac, ⌘R no longer reloads the app and drops you from the call, and the menu's own zoom can't fight the app's zoom anymore.
- On a Mac, a hotkey macOS already uses (like ⌘Space for Spotlight or ⌘⇧3 for screenshots) now says so in Keyboard shortcuts instead of silently never working.
- On a Mac, sharing with computer sound says how to allow it when macOS blocks it.
- Shared computer sound (music, a game) no longer goes through the voice filters.
- macOS no longer asks for the microphone again after every update (after one last time).
- On a Mac, clicking the menu bar icon only opens its menu: Ping Floyd's window no longer pops up from the tray at the same time.
- Friends now hear your stereo as stereo. Before, everyone heard it in mono, so music mode, a DAW or a guitar lost its left and right.
- A free-effects download that stops partway no longer leaves a leftover folder next to your plug-ins.
- A recording upload to a room you host that stops at once no longer leaves a stray file on your disk.
- The mixer's own window shows your strips and Add input first.
- Song track names show in full (M, S and R moved beside the volume), and who made a track is a small note after its name instead of a line of its own.

## 0.2.41 (2026-12-14)

- New: right-click in a text box gives Cut, Copy, Paste and Select all, and fixes for a misspelled word (or Add to dictionary).

### New
- **Server updates no longer drop calls:** when the room server restarts or your connection blips, the app reconnects in place ("Reconnecting…") and your call, mixer and open windows keep going. Everyone needs this version for it to work fully.
- **Track locks in the jam room:** several people can record at once now, each on their own tracks. Only the tracks being recorded are locked, not the whole song.
- **Pick what each track records:** a track's R menu lets you choose which of your inputs records onto it ("Record Input 2 here"), so two inputs can record onto the tracks you want in one take.
- **Record from any input:** inputs that aren't Low latency can record in the jam room too, with a warning that their timing is looser.

### Better
- **A cleaner mixer:** each input's settings (noise suppression, gate, buffer, how late you hear yourself) open from small slots on its own strip, like Logic's channel strip. The faders grow with the window, and the mixer window can be resized.
- **A new call layout on computers:** the call buttons sit in a dock under the video tiles, like Discord. In chat view, Mute and Deafen sit next to your name.
- **User settings** (the gear by your name) gathers your profile, notifications, keybinds, audio and zoom in one place.
- **Profile cards:** tapping a friend opens a card with their picture, about me, volume and Message.
- **Dialogs look and work alike everywhere,** each with an × in the corner.
- **The join screen** lists your rooms with their icons; your picture sits beside your name.
- **Chat:** files show as cards with a Download button, a picture that can't load shows a placeholder, and on phones a long press opens a message's tools.
- **The jam room's controls fit on one row,** like Logic, and the song fills its window at any size.
- **Icons instead of emoji** across the sidebar and call controls, and slim scrollbars (the Mac's own on a Mac).

### Fixed
- Closing the mixer's window and quickly opening it again could leave it closed.
- With a long channel list or a high zoom, your own row (Mute, Deafen, settings) could slide off the bottom of the window; the lists scroll now.
- The red dot on the jam room's Record button sits in the middle again.

## 0.2.40 (2026-12-14)

### New
- **Close goes to the tray**, like Discord: the X keeps Ping Floyd running (calls too) with an icon in the tray (the menu bar on a Mac) to open it, mute, deafen or quit. You can make X quit instead from the tray menu. If an update is waiting and you are not in voice, X installs it.
- **Opens straight into your last room.** The join screen shows only the first time, or when a room can't be joined
  (wrong password, banned). Add rooms with the **+** on the left rail; leave a room with the new **Leave this room** button (the door icon) next to the
  room's name, and forget one by right-clicking it in the rail (or Shift+F10).
- **The mixer opens in its own window** on desktop: drag it anywhere, even to another screen. It remembers where you left it, and it opens from the footer even when you're not in voice.
- **Add input asks what it's for:** Voice, Instrument (Low latency), Vocal, or **DAW / Music**. DAW finds a virtual cable (VB-Cable, Voicemeeter, BlackHole, Loopback) and sets everything up, with a short guide if you don't have one yet.
- **Notifications like Discord:** an unread badge on the taskbar or Dock and the tray icon, a flash when someone mentions you, a soft message sound, per-channel bells (All, Mentions only, Nothing), **Do Not Disturb**, and **Start with the computer** (in the tray menu).
- **Keyboard shortcuts:** Ctrl/⌘ + K jumps to any channel, DM, voice channel, song or room; Alt + ↑/↓ moves between channels; Ctrl/⌘ + / lists them all. Optional **global Mute and Deafen hotkeys** (off until you pick keys), **push-to-talk** while the app is focused, and a **MIDI pedal** for Mute, push-to-talk, and the jam room's Play and Record.
- **Riffs in chat:** record up to 60 seconds of what friends hear (your whole mix) and post it to a channel. Riffs and shared audio files play right in the chat with a waveform.
- **Playing together:** a **click for everyone** in your voice channel, in time on every computer (it never goes into the call), and **Play for everyone** starts a jam song on everyone's app at the same moment.
- **Clip that:** turn on the clip buffer in a call and it keeps the last few minutes (everyone sees a "clip buffer on" badge while it's on). Press **Clip that** to save the moment as a jam song with a track per person, or as a riff.

#### The jam room
- **A new look**, like a small DAW: a control bar with an LCD, a ruler with a yellow cycle brace, track colors, regions with waveforms, zoom (Ctrl/⌘ + wheel or pinch) and selection.
- **Editing:** trim a region's edges, fade in and out, set its gain, split at the playhead (S), join parts, and undo/redo everything (Ctrl/⌘ + Z).
- **Takes like Logic:** recording a loop keeps every pass in a **take folder**; swipe across a take to comp the best parts together, or pick a whole take. Recording over a take adds the new passes to its folder.
- **Punch in and out:** set a punch range and Record plays a bar first, records exactly that range, and stops by itself.
- **Record any input:** any mic, DAW cable or app strip can record now, not only Low latency strips. A take of several inputs lands on a track each, all in time.
- **Export:** the song or the cycle range as WAV 24, WAV 16, MP3 320 or MP3 192, as one mix or a stem per track.
- **Drag and drop:** drop audio files onto a track (or below the tracks for a new one), and drag a region out to your desktop or your DAW.
- **The song can pop out** into its own window, like the mixer.
- **Recording mutes you in voice** until the take is done, so friends don't hear the take while you record. If you unmute yourself during the take, that sticks.

### Better
- **Guitars on their own track:** friends' guitars (and the backing track or jam song) now arrive separately from their voice, so you can set a **guitar volume** per friend or **Mute friends' guitars** and still hear them talk.
- **Changing the mixer is quicker:** adding or removing an input opens only that input; the others keep running without a gap for friends.
- **A new mixer look:** flat cards, slim meters, modern faders and lamps; the jam room's buttons match it.
- **A fresher chat:** a cleaner message box, date and "New" lines, a jump-to-latest button and smoother motion.
- **Guitar and app sound no longer stutter when the app is busy:** they now go straight to the audio engine instead of waiting on the screen, so a slow moment in the app can't cause dropouts for friends.
- **The mixer is much lighter on your computer:** in a call with the mixer open the app now uses less than half the CPU it did (13.6% of one core, was 31.6%), and its meters run at 30 frames a second.
- **Guitar audio is cleaner when it's loud:** hot guitar mixes are no longer hard-clipped before the mixer's soft
  limiter, so friends hear a smoother peak instead of distortion.
- **No more slow dropouts:** the guitar and app audio now stay in step with your sound card's clock, which removes a
  small dropout or skip that could happen every few minutes.
- **Mute on a mixer input now only mutes it for friends:** you still see its meter and can hear it with Listen.
- **The backing track and jam song have their own Send**, so you can keep them private while your guitar goes to the call (or the other way round).
- **Takes are safer:** a quick run of takes waits for the room's upload limit instead of failing, and a take file Windows briefly holds is retried instead of lost.

- **Your half-typed message survives a reload** (and an update of the web app), and a "Slow down" keeps your text in the box.
- **Switching or leaving a room while recording asks first,** and warns about an unsent riff or clip.
- **Takes of a deleted song** are no longer stuck: save them to a file or discard them.
- **A plug-in that crashes the guitar engine** is taken out after it does it twice in a row, instead of the engine restarting until it gives up; if the engine can't start at all (antivirus), the app says so.

### Fixed
- A room whose only admin stepped down could end up with an admin nobody holds; claiming it works again.
- A downloaded file always keeps the name shown in chat, and a file dropped while a dialog is open is no longer posted.
- Busy rooms with lots of pictures keep them all when you join; very large rooms still join.
- Hosted rooms (Host a room) save chat without stalling call audio, and limit floods like the online rooms do.
- The web app can no longer be shown inside another site.

### For developers
- `npm run perf` measures startup, memory, CPU and UI-thread time at rest, in a room, in a call and with the mixer open.
- CI runs on every pull request; the renderer is split into feature scripts (the mixer and the guitar engine UI now have their own files), and main.js into native-host.js and jam-files.js; audio worklets get the build stamp on the web; test copies host on loopback only (no firewall prompts).
