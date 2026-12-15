# Chat, rooms, people and admins

Moved from `.claude/CLAUDE.md` by `scripts/docs-split.js`; long lines since split one sentence per line by `scripts/docs-wrap.js`. Read the map in CLAUDE.md for which notes cover which files.

## Key rules (from CLAUDE.md)
- **Beth easter egg** (owner's request, a running joke Beth loves; keep it a surprise: not in CHANGELOG.md or user docs): `BETH` in `renderer/beth.js` (tested in host.test.js) matches "beth is gay" and variations;
  a **live** `chat` message (never history, search or pins) gets a rainbow (`li.beth`), and `bethParty` in soundboard.js shows confetti (skipped with reduced motion) and a banner for 3 s, then removes them, plus `playCue('beth')`, a synthesized fanfare (not while deafened).
  At most every 10 s, not in a hidden tab.
  `web-e2e.js` checks it.
- **Images and GIFs in chat:** a chat message stays plain text; `imagesIn` in chat.js shows up to 4 pictures for https links that are images: a GIF-service link (KLIPY `static.klipy.com/ii/…`;
  a Giphy page link `giphy.com/gifs/name-ID` becomes `media.giphy.com/media/ID/giphy.gif`) or any URL whose path ends in .png/.jpg/.jpeg/.gif/.webp/.avif, or a known image host whose links have no extension (`imageHost`: Google image results `encrypted-tbn*.gstatic.com/images`, `lh*.googleusercontent.com`, `pbs.twimg.com/media/`, `images.unsplash.com`).
  Not http, not SVG.
  Nothing is stored: each viewer's app loads the image from that site (`referrerPolicy: no-referrer`; CSP `img-src 'self' data: https:`), which is the owner's choice (the site sees who loads it).
  A message that is only image links shows only the pictures, captioned with the site unless it's a GIF service; 2+ pictures are a grid; a picture that fails to load shows a placeholder with the `image-off` icon and its site (`.pic-off`), and the link text comes back if it was hidden.
  `?ww=&hh=` on a link reserves its size, and `?gq=` (GIFs only) is the search it came from, shown as its caption (the picker adds them; older apps ignore it).
  Tap a picture: the `#viewer` dialog shows it fit to the window with its link to copy.
  The **GIF** button's picker searches **KLIPY** (Giphy's API is paid now; Google shut the Tenor API on 2026-06-30): the app sends `{t:'gifs', q}` over the room socket, the room server (`searchGifs` in worker.js, KLIPY's Tenor-style `v2/search` and `v2/featured`) answers `{t:'gifs', q, results:[{title, preview, url, w, h}]}` or `{error}`.
  The key is the Worker secret `KLIPY_API_KEY` (set 2026-12-12 in the Cloudflare dashboard; deploys keep secrets), so the key never ships in the app or the repo, and only room members can search.
  A test key allows ~100 searches/hour in total, each search asks for 50 (`GIF_LIMIT`, KLIPY's most) and **More GIFs** (a button, not endless scrolling, since every page is a search) asks for the next 50 with KLIPY's `pos` (the server passes `next` back);
  the room caches results 30 min per search and page (in memory), allows 10 searches a minute per member, and the app waits 600 ms after typing and caches per session.
  `host.js` answers searches with an error (no key there); pasted links still show.
  Tests point `KLIPY_API` at a fake (server test, and web e2e with `wrangler dev --var`); the web e2e answers the GIF hosts through CDP `Fetch`.
- **Files in chat** (`// ---------- files` in files.js): the paperclip (or a drop on the window, but not on the song: `#jam-dialog` takes its own drops and shows no chat outline; nor on any other open modal dialog, so a picture dropped on the profile isn't posted; or a paste into the message box: a screenshot or copied picture) sends a chat message ending in `[file:<uuid>]` (`FILE_TAG`);
  the File stays in the sender's memory (`sharedFiles`).
  **Download** opens a data-only `RTCPeerConnection` per transfer to the sender, signalled with `{ file: { want, xfer, description } }` over the room's normal `signal` relay (anyone in the room, in voice or not; no server change).
  Offers and answers carry all their candidates (`gathered`, max 3 s), so there's no trickle.
  The sender sends `{name, size, type}` then 16 KiB pieces (the size every browser's data channel takes) with backpressure (`bufferedAmount`); the receiver checks the size, builds a Blob and clicks a download link.
  A gone file answers `{error: 'gone'}`; past `SERVE_MAX` = 8 transfers served at once, `{error: 'busy'}` (each is an `RTCPeerConnection`: near Chrome's ~500, calls fail).
  The download's name must equal the chat's `📎 name` line (no line: refused), so `photo.jpg` can't arrive as `photo.jpg.exe`.
  The chat shows a file as a **card** (`fileCard`, like Discord's attachment: a `file`/`file-audio` icon, the name and size read from the 📎 line by `FILE_LINE`, a status line (`.file-status`: how a download goes, or on your own "Stays available while you're in the room";
  the longer explanation is the card's tooltip) and Download (`.file-get`, a ghost icon labelled `Download <name>`) on others' files; an audio file's player sits in its card); the 📎 text stays in the message for older apps, search, pins and replies.
  Limits: the sender must still be in the room (ids change on a rejoin, though not on a reconnect), the receiver holds the file in memory (1 GB cap).
  Replaces the torrent-style PRs #3/#4 (closed).
  **Pictures** also carry a preview in the chat message (`previewOf`: a JPEG ≤ 800 px as a data: URL ≤ 100 KB, in `image`/`w`/`h`); both room servers keep it only if it is a `data:image/jpeg;base64,` URL under `PIC_MAX`, and only on the newest `PIC_KEEP` = 20 pictures per channel (worker: one `UPDATE … json_remove`; host.js: a loop), so a join stays small.
  **In a call** (either side: the receiver's `voice` flag in its ask, or ours), a file is paced like LEDBAT: the sender sends `ping:<time>` on the transfer's channel 4×/s, the receiver echoes it (`pings: true` in its ask), and `nextRate` slows ×0.7 when a ping comes back >25 ms later than the quickest seen (a queue is building: the one voice waits in), else speeds ×1.25 (16 KB/s … 4 MB/s,
  starting at 64 KB/s).
  At full speed SCTP fills the upload and voice queued behind it (the owner heard cuts); a fixed 300 KB/s (0.2.18) still cut voice (several downloads add up; slow uplinks), and stays only for receivers without pings.
  The page's CSP blocks `fetch` of `blob:` URLs, so tests read the Blob by wrapping `URL.createObjectURL`.
- **Riffs in chat** (`renderer/riff.js`, rules.js `RIFF`/`riffOf`/`riffChange`/`riffAdd`; owner's gap analysis #2): the 🎤 by the message box (desktop only: `.desktop-only`;
  the web app plays them) records up to 60 s of **your own mix** (what friends would hear: `rtc.hold('riff')` gets the running mix or builds it like voice, a **clone** of `rtc.mic`'s track (a second `MediaStreamSource` on the sent track starves both) into the `riff-rec.js` AudioWorklet, plus the guitar bus's output (`rtc.gbus.out`, a node: no source on its track) through a gain that follows Mute;
  muted = refused, "a riff records what friends would hear"; Mute while recording silences the clone too; a rebuild that swaps the sent track (direct ↔ mixed) stops the riff there with a notice, keeping what was recorded; a room switch reloads the page, so a pending take is gone), with a level meter and timer in `#riff-bar` (above the reply bar);
  Stop (or 60 s) releases the hold, main encodes MP3 192 in its worker (`jamFile('riff', {channels})` → export-file.js `encode`; mono when both channels are sample-identical, e.g. a lone mic), then the bar plays the take (the same player), **Send** or **Discard**.
  Send = a jam upload ticket of a new kind, `{t:'jam', do:'riff', channel, size, length, peaks}` (`riffChange`: a channel that exists, ≤ 2 MB `RIFF.FILE_MAX`, length 0–60 s to 0.1 s, ≤ 100 peaks clamped to 0–1 to 0.01; never Drive, never held up by the jam record lock; the same `LIMITS.jamUpload` ration and 4 open tickets), then `POST …/jam/<ticket>`;
  when the bytes land the server posts the chat message itself (`riffAdd`: `{…chat, text: '🎸 Riff (m:ss)', riff: {blob, ext: 'mp3', size, length, peaks}}`; worker `postChat`, host.js `postChat`), so a riff blob is never unlisted between upload and message.
  Older apps show the text.
  **Storage:** riff blobs are jam blobs (worker `jam_chunks`, host.js the jam folder), downloaded with the member key (`fetchBlob`), and **count in the jam caps** (`jamUsed`/`jamRoom` take `riffs`: [{blob, size, by: the sender's name}]; the worker lists them with the partial index `chat_riffs`, host.js `riffsIn(history)`), for riffs and takes alike.
  A riff's audio is freed with its message: a delete (`messageChange` returns `freed`), the history trim (worker: `DELETE … RETURNING`, after 1 message in 50 by chance; every 50th with the `CHAT_KEEP` var in tests), its channel deleted; edits and reactions keep it; the 90-day room deletion takes all.
  **The join's orphan cleanup lists every riff's blob** (room.test.js fails without it).
  **The player** (`audioPlayer`: play/pause, a waveform canvas from `peaks` with the played part in `--played`, the time; a click or ← → Home End seek; a `role=slider`) is used for riff messages (the text hidden unless edited) and for audio files shared in chat (in their file card; `AUDIO_FILE` names;
  downloaded from their sender over `downloadFile`'s data channel with a `done` callback, their peaks decoded once, at 3 kHz: a long file at 48 kHz stereo took ~1 GB; your own file after a rejoin says "Share the file again to play it here."); one `<audio>` plays at a time (`riffNow`), on the Play friends through output (re-routed on play if it changed), and Deafen pauses it;
  per-person mute doesn't apply (it's chat).
  Object URLs are kept per blob (`riffUrls`, `keepUrl`) up to ~200 MB, then the oldest are revoked (never the playing one; its player loads again on play).
  Tests: a member's own `riff` field is dropped from chat, a pinned riff outlives the trim (host and room server).
  An older room server answers a riff ticket with "Unknown jam change."
  (a notice; the app times out after 15 s) until the release deploys.
  Not verified: real interfaces through pf-host, phones playing riffs.
- **Admins** (`rules.js` is shared by both servers: chat limits, `adminError`, `channelChange`; `// ---------- admin commands` in admin.js): there are no accounts and names are free text, so admin is a secret key, not a name.
  The room server stores only hashes (`admins` table); the maker of a new room gets a key in `welcome`, a promoted member in `{t:'key'}`; the app keeps it per room (`localStorage['adminKey:<url>']`) and sends it with every join.
  Rooms from before this (or whose last admin unadmined themselves) have no admin until someone runs `/claim`. host.js: the host (a loopback socket) is admin; promotions last until that member reconnects; bans until the host closes.
  Requests are `{t:'admin', do, id|name|password}`; replies `{t:'notice'}`; kicked members get `{t:'error'}` and the app reloads to the join screen without retrying.
  Bans key on the lockout address (IPv6 /64); banning someone on your own connection is refused.
  Channels are dynamic (worker: storage `channels`; host: the keys of chat.json), pushed with `{t:'channels'}`.
  A room nobody joins for 90 days deletes itself (`alarm`, `ROOM_IDLE_MS` in tests).
  Chat is limited to 10 messages per 2 s per address on the room server (rules.js `LIMITS`: also message changes, jam edits, and with high limits voice/clip (`state`), a song's chat history on opening it (`open`: 10 a minute;
  past it the song still comes, its chat as `{t:'jamChat', rationed: true}`: the app keeps what it has, its box usable, and fetches the history on the next open) and relayed signals, those last two per member; a voice join writes the registry only when it goes from out of voice to in, with its time, and `/busy` forgets a room only if that time is unchanged).
  A welcome's history is capped by `fitHistory` (`WELCOME_MAX`, 8 M characters: whole when it fits, as a full default room's ~5.4 MiB does; else the smaller channels whole and the rest share what's left).
  Stopping a share or camera stops its transceivers (`stopSenders` in rtc.js): `removeTrack` left a dead slot per toggle in every later offer.
- **Your rooms** (`savedRooms` in app.js): after a `welcome`, the room and the password that worked go first in `localStorage.rooms` (10 kept; hosting's 127.0.0.1 is not saved; an admin's `/password` updates it).
  The join screen lists them (`#recent`: a row each with the rail's letter icon (`railLabel`, `colorOf`), so boot.js (loaded last) draws it first, before `.joining` comes off; tap joins with the name field as it is, × forgets) and fills the password for a saved room.
  The card reads: your picture beside your name, Your rooms, Room, Room password, Join, then (desktop) a quiet **Or host a server on this computer** (`#host-btn`).
  **Launch opens the last room** (owner: no login page every time): with a saved name and `localStorage.address` a saved room, boot.js starts it as a retry (`sessionStorage.retry`), so a server that's down is retried like a reconnect and a rejection (wrong password, banned, name taken) shows the join screen with the error and the fields filled.
  `#connect` starts with `.joining` in index.html (no flash of the form): while a join runs by itself (launch, reconnect, switch) the card shows only its status and **Cancel**; `stopRetry` removes it.
  **Leave this room** (`#leave-room`, by the gear), Cancel and being removed set `sessionStorage.left`: no auto-join until the app or tab closes or a join succeeds.
  Right-click (or Shift+F10) a room in the rail to forget it in the app (`forgetRoom`; forgetting the current room leaves it).
  Rename stays a click on your own name.
  Plain text on the device, like the admin key.
  `checkBuild` treats a saved password as not "half-typed".
- **Profile pictures** (`avatarFrom`/`setAvatar`/`paintAvatar` in people.js, `avatarOf` in rules.js): a 128 px center-cropped JPEG data URL in `localStorage.pic`, sent as `{t:'avatar', pic}` after each `welcome` (null removes it).
  Both servers broadcast `{t:'avatar', id, pic}` and give joiners `welcome.pics` (id -> pic).
  The room server keeps them in its `pics` table, not the attachment (2 KB max): deleted on close, and on each join for ids no longer connected (a deploy closes without `webSocketClose`).
  Shown with `<img>` (never CSS `url()`), on call tiles, the people list, the person dialog and your own circle.
  One change per address per 2 s (each is a write).
- **Profiles** (`// ---------- profiles` in people.js, `profileOf` in rules.js): a name color and font and an about me (190 characters), `{t:'profile', profile}` sent when the Profile dialog closes (click your own picture or name); both servers keep only keys of `NAME_COLORS`/`NAME_FONTS` and plain text, broadcast `{t:'profile', id, profile}` and give joiners `welcome.profiles`;
  the room server keeps them in its `profiles` table, cleaned up like `pics`, one change per address per 2 s except each member's first.
  Only the app's fixed lists reach CSS; the about me is `textContent`.
  No pronouns and no font size (owner's choice).
  The chat font (`localStorage.chatFont`) is only for you.
  Chat messages show the sender's picture and styled name (`byline`); `restyleNames` repaints every drawn name on roster, avatar and profile changes.
  An old message's sender is the member with its id and name, else its name (`whoIs`): host.js reuses ids after a restart.
- **Song chat** (owner: "Jam rooms should have an attached text chat too for convo about the jam";
  chat.js `// ---------- song chat`, rules.js `chatChannels`): every jam song has its own text chat, the channel `jam:<song id>` (the jam voice's name): ordinary chat messages (same table and chat.json key, limits, trim, `PIC_KEEP`, riffs, replies, reactions, edits, deletes, pins, search), taken only while that song is in the room (`chatChannels(channels, c, songIds)`: host.js `chats`,
  worker `chats` reads one `jam_songs` row, only for `jam:`), never in `channels` or `channelChange`.
  **Its history comes when the song is opened, never in the welcome**: the open's reply is `{t:'jamChat', channel, msgs}` (the last `SEND`, through `fitHistory` alone) **before** the `jamSong`; a song chat's worst case (200 × 4,000 characters plus 20 previews × 100 KB, ~3–5 MB) times 20 songs would pass `WELCOME_MAX` many times over and squeeze the real channels' share;
  an open is already rationed (`LIMITS.state`).
  An app that gets the song with no `jamChat` first (`songOpened`) says once in the panel "This room's server doesn't have song chat yet."
  (a just-made song opened with its own reply sends no open: not checked).
  Deleting the song deletes its chat (worker: `DELETE … RETURNING` its riffs' blobs, freed; host.js: the key and its riffs) on both servers; the join's orphan cleanup already lists every chat riff.
  **UI:** **Chat** (`#jam-chat-btn`, its unread count `#jam-chat-count`) next to Join jam voice opens `#jam-chat`, a side panel under the song's header (`--chat-top`), docked or in the song's own window (`$` finds it there); at phone sizes it takes the song's view with a back button (`#jam-chat-back`).
  It is drawn by chat.js's own code (`drawHistory(box, c)`, `appendMessage(m, box)`, `boxOf`, `redraw`, `jumpTo`, the reply bar by channel `takeReply(c)`, `enterSends`, `longPress`); its own bell (`#jam-chat-bell`, `cycleBell`) defaults to Only @mentions (`levelOf`);
  unread counts in the badge like a channel's and shows as a red dot on the song in the Jams list (`.jam-chat-dot`, `renderJams` from `paintUnread`); a notification opens the song with the panel.
  Share this spot posts there while the panel is open.
  Escape in the panel closes the reply, then the panel, not the song.
  Not in the panel: GIF, file and riff buttons, pins list, typing, @-suggestions (the servers take them all).
  Shortcut: a song chat's unread is lost on a reconnect's welcome (no per-song summary in it).
  Older apps get song chat messages live and throw on `state.history[c].push` (harmless, uncaught).
  Tests: host.test.js and room.test.js (`song chat: …`: a live song only, junk refused, not a channel, not in the welcome, history on open, limits, reply/reaction/pin/search, a riff freed with the song), web e2e (ann posts, bob's dot and count, reads, reply, reaction, Share this spot, history on reopening, 390 px, delete;
  `SHOTS`: `web-10j-jam-chat-computer.png`, `web-10k-jam-chat-phone.png`), e2e `jamPopChecks` (in the song's own window).
- **Notifications** (like Discord; `// ---------- notifications` in chat.js, the rules in `renderer/alerts.js`, unit-tested in host.test.js): each text channel's bell cycles **All / Only @mentions / Nothing** (`levelOf`, `localStorage['notify:<url>']`, default the old global `notify`; hidden in a DM: DMs always count).
  `raise(m, …)` for every live channel message (`noteChat`) and DM (`gotDm`) asks `alertOf`: a desktop **notification** (`toast`; silent when our sound plays) while away (`document.hidden || !document.hasFocus()`) for All, a mention or a DM;
  the **message sound** (`playCue('message')` → `msgCue` by `msgSoundKind` (`renderer/msg-sound.js`): **Uh-oh** (the default: our own two-syllable falling cue, ~350 ms, `uhoh()`: detuned saws through formant bandpasses, peak under -12 dBFS, no recording: ICQ's is copyrighted, so it is not that), **Classic** (two sine blips) or **Custom file** (User settings picks one: ≤ 200 KB and ≤ 3 s decoded,
  kept in IndexedDB `pf-sound`, this device only; a synced `custom` without the file plays Uh-oh; the ▶ previews), at most one a second, not deafened, off in User settings: `msgSound`) when that channel isn't the one on screen in a focused window; **attention** (taskbar flash / Dock bounce) while away for a mention or DM.
  Nothing suppresses all three even for mentions.
  A notification with the same tag (a channel, a DM, a song) within 3 s is skipped (`toastAt`).
  Chat counts as read only in a focused window (`chatInView` needs `document.hasFocus()`; `focus` runs `chatShown`), so the e2e stubs `hasFocus` true on both copies; an open DM needs the page visible (`dmVisible`; `visibilitychange` re-renders the DMs).
  An edited or deleted unread message recounts its channel (`recount`, in `messageUpdate`).
  Every cue (join/leave, Beth, the message ping) shares one idle timer in `playCue` (`cueIdle`: the cue context suspends 2 s after the last one when not in voice), so a ping can't cut the fanfare short.
  **User settings > Notifications** (like Discord; chat.js `SWITCHES`/`paintSwitches`, each a switch button like Do Not Disturb's with `aria-label` and `aria-pressed`, saved as `off` when off): **Desktop notifications** (`notifyToast`: `toast` shows nothing when off; its hint says how to allow them when the permission was refused;
  **Send a test notification** shows one), **Unread badge** (`notifyBadge`, desktop only: off sends main the none badge), **Flash the taskbar** (`notifyFlash`, desktop only: `attention`), **Sounds**: Message (`msgSound`), Someone joins or leaves voice (`soundJoin`: `playCue` join/leave), Soundboard sounds from friends (`soundBoard`: `gotSound` skips others' sounds, yours play);
  **Jam activity** (`jamAlerts`, desktop only); **Song chats** (`songLevel`, All by default: `levelOf` for a `jam:` channel with no level of its own; a text channel with none follows `notifyRoom:<url>`, then the old `notify`, then Only @mentions).
  The bell's chevron (`#notify-more`, and `#jam-chat-more` in a song's chat) opens `openMenu` (jam-timeline.js, which now also takes headings and checked items, and lives in `document.body` outside a dialog) to **mute this channel** or **this room** for 15 minutes, 1 hour, 8 hours, 24 hours or until turned back on, and set **This room's default**.
  A mute is a time (`mute:<url>`, `mute:<url>:<channel>`; `muteOn` in alerts.js: 0 = no end, else ahead of now: checked when used, no timer; ended ones are dropped when another mute is set), acts like Nothing in `alertOf` (a DM still counts), makes `badgeOf` count a dot instead of a number, dims the channel and the room's rail icon and shows Muted on the bell.
  All of these sync (sync.js: the keys, and `notifyRoom:`, `mute:` as prefixes).
  Beth's fanfare has no switch.
  **Do Not Disturb** (a switch, `#dnd-btn`, in User settings; while on, a red ring on your picture and "Do Not Disturb" under your name, `paintMe` in voice.js; `localStorage.dnd`, local only: others don't see it) suppresses all three; the badge stays.
  The **badge** (`paintUnread` → `badgeOf`): a number = unread mentions in channels not set to Nothing + unread DMs (`dms` `unread` is a count), else a dot for any other unread there; sent to main only on change.
  **Jam activity** (`jamActivity` in jam.js, User settings' switch, `jamAlerts`, on by default, not in DND, only while away): a `jamSong` from someone else that changed the song (`changed` past the list's) with a clip whose `ts` is that time (an upload) says "Sam added a take to Riff 3", else a track count past the list's "added a track".
  The e2e checks a mention while bob's `hasFocus` is stubbed false (badge 1, a flash, a toast through a stubbed `Notification`), Nothing (none), DND (badge 3 only).
  Not verified by hand: the overlay, Dock badge, tray dot and flash on real taskbars, start at login, the sound by ear.
- **Soundboard** (`// ---------- soundboard` in soundboard.js, `soundOf`/`boardChange`/`parseSounds`/`searchSounds` in rules.js): one shared board per room (max 48), **anyone** may add or remove.
  Sounds come from MyInstants: the servers scrape its search page (`{t:'sounds', q}`; the room server caches 30 min and allows 10 searches a minute per address; host.js neither) and build each URL themselves; only `https://www.myinstants.com/media/sounds/<≤200 chars>.mp3` passes.
  Each app plays the MP3 straight from myinstants.com in an `<audio>` (CSP `media-src` allows only that host; no CORS there, so no Web Audio, so on iPhone in a call it comes from the earpiece).
  Storage: the room server's `board` storage value (one write per edit, 5 edits per 10 s per address); host.js the `"!board"` key of chat.json (no channel name can start with `!`).
  A tap sends `{t:'sound', url}`; it must be on the board, and goes to the sender's voice channel only, one per 2 s per address, never stored.
  The app plays at most 3 at once (oldest stops), cuts each at 15 s, and skips sounds while deafened or from someone you muted; Leave and Deafen stop them.
  Nothing about sounds goes to chat (the owner disliked "x played y" lines).
  The dialog has two tabs: **Board** (a tile per sound, colored by name and pulsing while it plays; **Edit** shows each tile's remove button; Stop shows only while something plays) and **Add sounds** (the MyInstants search; ▶ previews only for you and turns ■ while playing).
  It opens on Add sounds while the board is empty.
- **Message tools** (`// ---------- messages` in chat.js, `isMessageChange`/`messageChange` in rules.js): each message gets an `id` from its server (worker: the chat row's `n`; host.js: a counter that survives restarts).
  Hover (or, on touch screens, a long press) shows React (6 emoji, keyed by name), Reply (`reply: {id, name, text}` quoted, click jumps), Edit (own messages from this visit only), Delete (own, or an admin; asks with the in-page `ask()` dialog; leaves a `{deleted: true}` tombstone so ids are never reused) and Pin (50 per channel; pinned messages outlive the history trim).
  Changes go out as `{t:'update', msg}`; the pin button in the chat header lists a channel's pins.
- **Direct messages and rename** (`// ---------- direct messages` and `// ---------- rename` in people.js, `dmEntry`/`renameError`/`LIMITS` in rules.js): DMs are **live only** (the owner's choice): the server passes `{t:'dm', to, text}` to the two of them and stores nothing;
  each app keeps its open conversations until it reloads, and a conversation with someone who left says so and turns its message box off.
  Message a person from their card.
  Click your own name to rename (`{t:'rename', name}`; not a name someone here already has, one per 5 s per address); everyone sees "a is now b", and saved volumes follow the new name.
- **Room settings and the in-page confirm** (`// ---------- room settings` in admin.js): the gear by the room name (admins only; on phones in the drawer) is a dialog for what the admin commands do: text and voice channels, admins, password, unban (each a `.set-section` card, rows with a hover band).
  The `/` button by the message box lists your commands.
  "Are you sure?" uses `ask(text, yes, then)` (`#confirm-dialog`), not `confirm()`, so tests can click it; `then` runs from the Yes button's click (the dialog's close event was sometimes missed).
  The room name is in the sidebar header and the window title (`<room> · Ping Floyd`).
- **Room switcher** (`// ---------- room switcher` in app.js): your saved rooms as a rail on the left like Discord's servers (on phones in the drawer), each a round icon with up to two words' first letters and the name's last digits (`railLabel`: "band" and "band2" are B and B2; the full name is the tooltip); "+" opens the join form as a dialog.
  Switching saves the target in `sessionStorage.retry` and reloads (one room per page), asking first if you're in a call or have an unsent riff or clip (`unsent`; Leave too); mid-take a switch or Leave only asks to stop the take (`closeSong`: it is kept and uploads), as the quick switcher does; a wrong saved password lands on the join screen with the error.
