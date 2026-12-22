# The room protocol: what a client must speak to both room servers

This is the spec the Rust core (`pf-proto`, `pf-core`, `pf-relay` in the rewrite plan, .claude/notes/rewrite.md) must follow to talk to the unchanged TypeScript servers. It was written from the code, not from memory: `shared/rules.ts` (every check and limit), `shared/room-core.ts` (the message handlers both servers share), `server/worker.ts` (the room server on Cloudflare), `server/accounts.ts` and `server/identity.ts` (accounts and signed identities), `desktop/host.ts` (a room hosted inside the app), `renderer/connect.ts`, `renderer/app.ts`, `renderer/rtc.ts`, `renderer/sdp.ts` and `renderer/files.ts` (what the app sends and expects). **When this file and the code disagree, the code wins**: fix this file.

Conventions:
- "Both" means the room server (`server/worker.ts`) and a hosted room (`desktop/host.ts`) answer the same way. Differences are marked **worker only** or **host only**, and collected in [Room server vs hosted room](#room-server-vs-hosted-room).
- Constants are cited by name (`LIMITS.message`, `JAM.TICKETS`, ...). Their values are given as of this writing; the source is `shared/rules.ts` unless another file is named.
- A "notice" is `{t:'notice', text}` to the sender only. Notices are human-readable English, and the app shows them as they are.
- Every field a server reads is untrusted: a wrong type is treated as missing (rules.ts `str`, `plain`), never `String()`-ed. A message that fails a check is ignored or answered with a notice, never with a closed socket (except the size limit). Tests: parity.test.js "junk in every field ... never throws", room.test.js "junk frames of every type".

## 1. Transport

### Addresses (renderer/app.ts `urlFor`)
| The user types | Socket URL |
|---|---|
| a room name (no `.` or `:`; `[a-z0-9-]{1,40}`, any case) | `wss://ping.shittydev.com/room/<name lowercased>` (desktop); the web app uses its own origin, so `wrangler dev` works too |
| an address with a dot (a friend's host over Tailscale or LAN) | `ws://<address>:7777` |
| an address with a colon | `ws://<address>` |
| a full `ws://` or `wss://` URL | as is (tests) |

- The hosted room listens on port 7777 (`hostPort`; a test copy adds `PF_PORT_OFFSET`, passed to the page as `?pfPort=`). Every network the host is on, not only Tailscale.
- The web app (https) can only reach the room server: a browser refuses `ws://` from an https page.
- HTTP for a room (jam audio, chat files, peek) is the socket URL with `ws` changed to `http` (`httpBase` in renderer/jam.ts): `https://ping.shittydev.com/room/<name>/...` or `http://<host>:7777/...`.
- Invite links (renderer/invite.ts): `https://ping.shittydev.com/#join=<room>&pw=<password>`; only a room server's room name, never an address; the password up to `INVITE_PW_MAX` (200) characters, in the fragment (never sent to a server). Next also makes and opens `#join=<room>&inv=<code>` where `welcome.links` is true (#545, pf-core `invite`): no password in it, works once, for 7 days. Today's app ignores `inv`: it fills the room with an empty password, and the link stays unused.

### Frames
- Text frames of JSON objects, one message each, `{t: <type>, ...fields}`.
- At most `MESSAGE_MAX` (256 KiB on the host; 384 KiB on the room server and pf-relay, for a room sticker, #623). **Worker:** a longer frame, or a binary one, closes the socket (1009 "too big"). **Host:** `ws`'s `maxPayload` closes it; binary frames are parsed as text.
- Not JSON, or not an object: dropped silently.
- Keepalive: the client sends the bare text `ping` every 30 s; the server answers `pong` (not JSON). Next gives the connection up after two unanswered pings (30 s, then 15 s more with nothing received) and resumes on a new one; before the room's first word it waits 3 minutes (a big welcome on a slow line). **Worker:** answered by Cloudflare without waking the room (`setWebSocketAutoResponse`). **Host:** a socket silent 75 s (`IDLE_MS` in host.ts) is terminated.
- **Host only:** the upgrade must carry no `Origin` header or `Origin: file://` (the desktop page). A website in the host's browser could otherwise reach `ws://127.0.0.1`, where loopback is admin. A native client must send no `Origin`.

### Before the join
- A socket must send `{t:'join'}` within `JOIN_WAIT_MS` (10 s). Every other message before it is ignored.
- At most `WAITING_MAX` (16) sockets per address may be waiting to join. **Worker:** the 17th upgrade gets HTTP 429; older waiting sockets past `JOIN_WAIT_MS` are closed (1008 "join first") when the next one arrives. **Host:** the 17th is terminated (loopback is exempt); at most 512 connections in all, and a request's headers must arrive within `JOIN_WAIT_MS`. **pf-relay** (#1448): 32 waiting per address (a house of devices coming back at once); 128 connections per address of 512 in all, loopback's counted apart; before it is let in a socket sends `ping`s and one message of at most 16 KB, and is closed if that isn't a join that works; one message of a socket is handled at a time (the rest wait in TCP); a socket with over 16 MB waiting to go out is dropped, and one write may take 10 s plus its size at 32 KB/s.
- "Address" everywhere means rules.ts `lockoutKey`: IPv4 as is (`::ffff:1.2.3.4` is `1.2.3.4`), a global IPv6 address (2000::/3) by its /64, other IPv6 (Tailscale's ULA, link-local) per address. The worker reads `CF-Connecting-IP`.

### Close codes (worker; host closes without a code)
| Code | Reason | When |
|---|---|---|
| 1000 | `resumed` / `replaced` | a seamless reconnect or the same install's new socket took this one's place |
| 1001 | `room deleted` | the idle alarm deleted the room |
| 1008 | `rejected` | after an `{t:'error'}` (a refused join, a kick or ban, the room deleted) |
| 1008 | `join first` | a socket that didn't join within `JOIN_WAIT_MS` |
| 1009 | `too big` | a frame over `MESSAGE_MAX`, or binary |

The app reads none of these: it acts on the `{t:'error'}` that comes before, and on any close while joined it reconnects (section 2).

### HTTP endpoints
**Room server** (`server/worker.ts` `fetch`; the web app's static files are served first, from `out/renderer`, at `/`):
| Method and path | What |
|---|---|
| `GET /room/<name>` with `Upgrade: websocket` | the room's socket; without the upgrade: 426 |
| `GET /room/<name>/peek?key=<peek>[&id=<identity>]` | another room's newest message times for the rail dot: `{latest: {channel: ts}, reads?, mentions?}` (`reads` and `mentions` only with a signed identity, #744). 403 `No.` for a wrong key, whether the room exists or not; 403 `Private.` on a private server without an allowed identity. Cached 60 s at Cloudflare's edge. The key comes in `{t:'peek'}` (section 3) |
| `POST /room/<name>/jam/<ticket>` | an upload's bytes (section 5); `OPTIONS` answers the preflight (chat files use an XHR with progress) |
| `GET /room/<name>/jam/blob/<id>?key=<jamKey>` | a stored blob (take, riff, chat file) or a Drive file streamed through (`Range` passed on); immutable, `ETag: "<id>"`. 403 without a member's `jamKey`, 404 when gone |
| `POST /room/<name>/jam/file/<message id>?key=<jamKey>` | keep a chat file in the room's Google Drive (its sender only, up to `FILE_KEEP_MAX`); `{drive: <file id>}`, and everyone gets the message as an `update` |
| `GET /update/<file>` | 302 to that file of the latest GitHub release (electron-updater's generic feed) |
| `GET /busy` | `{inVoice: n}`: people in voice in all rooms (deploys wait on it) |
| `GET /account/discord` | `{on, private}`: is Sign in with Discord set up; is this a private server |
| `GET /account/identity-key` | `{kid, key}`: the Ed25519 public key that signs identities |
| `POST /account/<action>` | the accounts API (section 8) |
| `GET /auth/discord`, `/oauth/discord`, `/auth/discord/done`, `/oauth/google` | OAuth callbacks (Discord sign-in, Google Drive link): browser pages, not for the core |

On the `*.workers.dev` host only `/busy`, `/update/*` and `/room/ci-health-*` answer (the deploy's health check); everything else is 404. Every room HTTP answer carries `Access-Control-Allow-Origin: *` (the desktop page is a `file:` page).

**Hosted room** (`desktop/host.ts` `jamHttp`, the same port as the socket): only `POST .../jam/<ticket>` and `GET .../jam/blob/<id>?key=<jamKey>` (matched on the path's end; a blob id is at most 40 characters); everything else is 404 `{error}`. No peek, no Drive, no chat files, no updates, no accounts.

## 2. The join and the welcome

### `{t:'join'}` (client to server, once per socket)
| Field | Type and limit | Meaning |
|---|---|---|
| `v` | `2` | the protocol the client speaks. **Worker:** only words the invite-only refusal (`v >= 2`: "Ask someone in it for an invite."; older: "... or update Ping Floyd.") |
| `name` | string, `nameFrom`: plain text (control and bidi characters become spaces), trimmed, at most 32 characters; empty becomes `anon` | the display name; unique in the room, case aside |
| `password` | string | the room password. **Worker:** the first join into a name nobody made sets it (must be non-empty) and makes the joiner admin. **Host:** compared in constant time with the host's |
| `key` | string | **worker only:** this room's admin key, kept per room URL (`adminKey:<url>` in localStorage) |
| `ownerKey` | string, `ownerKeyOf`: `[\w-]{22,64}` | this install's random key; the servers keep only its SHA-256 (hex) as the member's `byKey`, which decides who owns messages, songs, takes and events. For any origin but the room server's own, the app sends an HMAC of it per origin (renderer/sync.ts `roomOwnerKey`), so a host can't replay it elsewhere |
| `ownerKeysOld` | array of at most 2 `ownerKey`s (`ownerKeysOf`) | the install's keys from before an account's replaced them: what they made stays this member's (`byKeys`) |
| `identity` | string, at most 1000 characters | **worker only:** a signed identity (section 8) for this room's origin (`ws://` or `wss://` origin as dialled). Valid: `who` is `a:<account id>`. Junk or expired: a guest |
| `resume` | `{id: positive integer, secret: string of 16 to 64}` (`resumeOf`) | a seamless reconnect: this member id back (below) |
| `lite` | `{since: {<channel>: ts}}` (`liteOf`) | a lite join (#542) for a room the app isn't showing: no resume, no history but what's new. A `resume` with it is ignored |

### The server's checks, in order
**Worker** (`Room.join`):
1. A private server (`isPrivate`: the `ALLOWED_DISCORD` secret is set) refuses a join without an allowed signed identity: `{t:'error', msg: PRIVATE, code:'privateServer'}`.
2. A banned address or a banned `who` (#495; the server's own, never one the app sends), whatever else would let them in: "You are banned from this room." pf-relay does the same; today's host only by address.
3. The join ration, `LIMITS.join` (10 a minute per address and room, in memory; never for a valid `resume`).
4. The address's daily write budget (`ADDR_WRITES`, see section 6): "Slow down: your connection has saved a lot in this room today. ..."
5. A room nobody made: a lite join gets "No such room."; an empty password gets "Set a room password: the first person into a new room picks it."; past `ROOMS_MADE` (5) rooms per address in a room lifetime (90 days): "Too many new rooms from your address lately. ..." (loopback never).
6. Access (#544), in order: an admin key or an admin account (#749), a grant for `who`, the room open (#483), the password. Otherwise: no password stored means invite-only ("This room is invite-only. Ask someone in it for an invite."); a locked-out address gets "Too many wrong passwords. Wait a minute, then try again."; a wrong password gets "Wrong password" and counts toward `LOCKOUT` (5 tries, then 60 s), costing `WRONG_COST` (10) writes. **Invite link (#545, worker only):** a join with `inv` (22 characters) that none of those let in, or in an open room without a grant, redeems it: only its SHA-256 is compared, the link is used up and the grant written in one synchronous step. It works while its maker is still an admin, or has a grant with `invites` at `members`, and isn't banned; the redeemer needs a `who` that isn't banned. Any link that doesn't work (wrong, used, over 7 days, taken back) gets one same message and counts as a wrong password. Access already held leaves the link unused.
7. The name (rules.ts `joinName` through the core's `clash`): someone else's gets "Someone here is already called <name>."; this install's own older socket (same `byKey` or `byKeys`, or the same address) is dropped quietly (1000 `replaced`). One account is one person (#560): its other devices may share the name. A lite join is checked only against lite members and never replaces a full one.
8. Steps 3 and 7 run again after the waits (a resume another socket used meanwhile is a new join).

**Host** (host.ts `connection`): a ban, then the lockout (skipped while the room is open), then `LIMITS.join` (not loopback, not a valid resume), then the password (skipped while open; a wrong one counts toward `LOCKOUT`), then the name. Loopback (the host's own app) is admin. No identities, no grants, no invite-only, no write budget.

A refusal is `{t:'error', msg}` and the socket closes.

### `{t:'welcome'}` (server to client), then what follows it
A full welcome (`createRoom().welcome` in room-core.ts):
| Field | Type | Notes |
|---|---|---|
| `v` | `2` | the protocol: the roster carries `who` (#551) |
| `id` | positive integer | this member's id; never reused in the room (the worker keeps `nextId`; the host starts above every id in its stored chat) |
| `resume` | string (uuid) | a new secret each welcome; send it back as `resume: {id, secret}` |
| `resumed` | `true`, or absent | this welcome gave the asked id back |
| `channels` | string[] | the text channels in order (`CHANNELS` by default: general, random; at most `MAX_CHANNELS`, 20) |
| `topics` | `{channel: text}` | only channels with a topic |
| `voiceChannels` | string[] | `VOICE_CHANNELS` by default (lounge); at most `MAX_VOICE` (10) |
| `history` | `{channel: message[]}`, oldest first | each channel's newest `SEND` (200), deleted ones left out, fitted into `WELCOME_MAX` (8e6 characters) by `fitHistory` (older pictures' previews go first, then older messages). Song chats are not here (section 4, jam open) |
| `mine` | number[] | ids of this member's own messages in `history` (by `byKey`, else by `from`), for Edit and Delete |
| `pics` | `{id: jpeg data URL}` | the members' profile pictures |
| `profiles` | `{id: profile}` | the members' profiles |
| `board` | `{name, url}[]` | the soundboard |
| `emoji` | `{name, pic}[]` | the room emoji |
| `stickers` | `string[]` | the room stickers' names (#623); pictures are asked for. Room server and pf-relay only |
| `jams` | `jamList` items `{id, name, bpm, beats, by, ts, changed, trackCount}` | the jam room's songs |
| `jamKey` | string (uuid) | lets this socket download the room's audio over HTTP while it's connected |
| `open` | `true`, or absent | anyone may join without the password (#483) |
| `babytalk`, `babySeed` | `true` and a positive integer, or absent | baby talk is on (#683) |
| `roomName`, `roomPic` | string, or absent | the display name (#621, up to 40 characters) and picture (#622, a PNG or GIF data URL up to 64 KB). In a lite welcome too |
| `iceServers` | RTCIceServer[] | **worker only**, and only when someone else is here or the room is over a day old: Cloudflare TURN logins valid an hour. Without them the app uses its default STUN servers (`rtc.iceServers` in rtc.ts) |
| `offline` | `{who, name, pic?, seen}[]` | **worker only:** signed-in accounts not here, last seen first, at most `OFFLINE_MAX` (100) |
| `fileMax` | number | **worker only:** chat files up to this size (`CHAT_FILE.MAX`, 25 MiB) are stored in the room; without it every file goes peer to peer |
| `key` | string | **worker only:** a new admin key, for the member who just made the room |

Then, in this order: `{t:'members'}` (the roster, to everyone), `{t:'read', reads}` (this `who`'s read state, if any), `{t:'events', events, mine}` (scheduled jams), and **worker only** `{t:'peek', peek}` (the key for this room's peek URL).

A **lite welcome** has `v`, `id`, `lite: true`, `channels`, `voiceChannels`, `history` (each channel's messages after its `since`, at most `LITE_SEND`, 50), `mine`, `latest` (`{channel: newest ts}`), `open?` and **worker only** `key?`. No resume, TURN, `jamKey`, pictures, profiles, events or peek key; the roster marks the member `lite: true`. A lite join that drops just joins lite again.

### Seamless reconnect (resume) and the app's side of it
- A join with a valid `resume` (the secret's SHA-256 matches the one kept for that id; worker: the `resumes` table, the newest `RESUMES` (500) ids, so a restarted room still knows it; host: in memory, so a host that quit knows none) gets the same id back with `resumed: true`. It skips the join ration. The name it still has here is its own; if its entry is gone, or it asks for another name, the name is checked as in step 7, but not against lite members (room server and pf-relay, #1448; today's host never checks it), though no older socket is dropped for it. The old socket of that id, if the server hasn't seen it close, is dropped quietly (1000 `resumed`) and hands over its voice channel, click, play, clip flag, Mute and Deafen and record lock (`resumed` in room-core.ts), so friends never see it leave voice.
- A wrong, spent or junk secret, or a kicked id, is a new join with a new id.
- The client (renderer/connect.ts): on any close while joined, reconnect in the same page after 1, 2, 4 ... 60 s, joining with `resume`. A welcome that isn't `resumed` with our own id means the room forgot us (an older server, a restarted host): start clean (the app reloads and rejoins, re-entering voice, Mute, Deafen and Listen from sessionStorage). After a resumed welcome the client re-sends what the room may have forgotten: a take's record lock (before voice), `{t:'voice', joined:true, channel, click?}` with its running click on its grid at the bar nearest now (`clickNow`), `{t:'mic'}`, `{t:'clip', on:true}` if the buffer runs, `{t:'jam', do:'open'}` for an open song; out of voice it sends `{t:'voice', joined:false}`. After every welcome it also sends its picture (`{t:'avatar'}`, if it has one) and `{t:'status'}`.
- **Ghosts** (client only, `ghosted` in connect.ts): after our own reconnect everyone, and a call-mate who drops from the roster while the call is still connected, is kept as they were for up to `GHOST_MS` (20 s) or until back. Never someone named in a roster's `gone`.
- Failed connects (never joined) retry after 1, 2, 4 ... 60 s; an `{t:'error'}` stops retrying.
- Leaving (quit, switch room, reload) sends `{t:'voice', joined:false}` on `pagehide`, so friends hang up at once.

### Version and compatibility rules
- There is no negotiation. The client says `v: 2`; the server says `v: 2`. Compatibility is by optional fields: a new field is added, never renamed, and a client must ignore fields and message types it doesn't know. A server ignores unknown types and fields (an old app's raise hand is dropped without a word: parity.test.js).
- Older apps the servers still serve: `{t:'voice', joined:true}` with no channel means the first voice channel; a record lock with no `tracks` locks the whole song; a jam clip keeps its top-level `blob` and window so older apps play the right file.
- Older servers the client still handles: a welcome with no `resume` (reload on a drop), no `voiceChannels` (`['lounge']`), a roster `voice: true` (the first channel), no `mine`, no `offline`, no `fileMax`.
- A deploy restarts every room on the room server: clients reconnect with `resume`. The desktop app updates through `/update/<file>`; the web app checks the served page's `<meta name="build">` and reloads (`.claude/notes/web.md`).

## 3. Server to client messages that aren't replies

| `t` | Fields | When |
|---|---|---|
| `members` | `members: Member[]`, `gone?: id` | the roster, to everyone, after any change to it. `gone`: someone who left voice, or was kicked or banned: hang up at once, never keep them as a ghost |
| `error` | `msg`, `code?` (`privateServer`, `deleted`) | a refused join; or while joined: kicked, banned (the message says by whom) or the room deleted (`deleted`: forget the room). The socket closes after it |
| `notice` | `text`, `nonce?` | a refusal or an announcement; `nonce` echoes a refused `chat`, `dm` or forward's own tag |
| `key` | `key` | **worker only:** you were made admin: keep this admin key for the room |
| `peek` | `peek` (64 hex characters) | **worker only:** after each welcome, and when the old key ended (a password change, a kick or ban, open turned off, access removed) |
| `offline` | `who, name, pic?, seen` | **worker only:** a signed-in account's last device left (not by `leave`) |
| `moved` | `by?` | this socket is out of voice now, still in the room: your account joined voice on another device (#560), or, with `by`, an admin of that name disconnected you (#667) |
| `open` | `open: boolean` | an admin opened or closed the room |
| `roomLook` | `name?`, `pic?` | the display name or picture changed: both as they are now, an absent one unset. Older apps skip it |
| `system` | `msg` | a jam event as a line in the song chat `jam:<id>` (#637): a chat message with `system`: `song` (made or copied), `voice` (someone joined its jam voice; once per 10 minutes a song) or `take` (an upload that landed, not a bounce or a move). Never a `chat`, so older apps skip it; no react, edit, delete, pin or forward, and search leaves it out. A person can't send `system` |
| `babytalk` | `on`, `seed?` | baby talk turned on (a new seed each time) or off |
| `ee` | `ee: string[]` | the room's extra surprise phrases, to everyone after each change (`eeChange`); the answer to `admin ee` |
| `channels` | `channels, topics` | text channels or topics changed |
| `voiceChannels` | `voiceChannels` | voice channels changed; members of a deleted one are out of voice |
| `channelRenamed` | `from`, `to`, `voice?` | an admin renamed a channel (#667): sent before the new `channels`/`voiceChannels`, so apps move what they keep under `from`. Older apps skip it |
| `jams` | `jams` | the song list changed |
| `update` | `msg` | a stored message changed (reaction, edit, delete tombstone, pin, vote, a chat file's stored copy dropped or kept in the Drive) |

A roster `Member`: `{id, name, who?, device?, voice: string | false, admin: boolean, lite?, rec?, recTracks?, clip?, status?, emoji?, presence?, activity?, muted?, deafened?}`, sorted by id (join order).
- `who` (#551): `a:<account id>` (signed in, worker only) or `g:<16 hex>` (a guest: per room, from the `ownerKey`), absent without an `ownerKey`.
- `device`: **worker only**, the signed-in device's label (`dl` of the identity).
- `voice`: a voice channel, a song's jam voice `jam:<song id>`, or `false`.
- `rec`, `recTracks`: the song and tracks this member is recording on (`recOf`; a lock lasts at most `JAM.LOCK_MS`, 30 min).
- `clip`, `muted`, `deafened`: only while in voice.
- `status`, `emoji`, `presence`, `activity`: `statusOf`; `presence: 'invisible'` carries nothing else.

A stored chat message as clients get it (rules.ts `chatEntry`, `shown`: never its `byKey`): `{id, channel, from, name, text, ts, image?, w?, h?, reply?: {id, name, text}, poll?: {question, options, votes: {name: option}, ends?}, reactions?: {emoji: name[]}, edited?, pinned?, fwd?: {name, channel, ts}, riff?: {blob, ext, size, length, peaks}, file?: {blob, size}, drive?, driveSize?}`. A delete leaves a tombstone `{id, channel, deleted: true}`, so ids are never reused. `from` is the sender's member id at the time; ownership after a reconnect is by `byKey` (the welcome's `mine`).

## 4. Client to server messages

Every message below needs a joined socket. "Ration" names the rules.ts `LIMITS` entry, its key (per address, or per member id) and what an over-limit message gets. "Exempt" rations don't apply to the host's own loopback admin (room-core.ts `limit`); the rest apply to everyone.

### Chat
| `t` | Fields (checks) | Who | Reply or broadcast | Ration |
|---|---|---|---|---|
| `chat` | `channel` (a room channel or a live song's `jam:<id>`), `text` (non-blank, cut to `TEXT_MAX`, 4000), `image?` (a JPEG or GIF data URL up to `PIC_MAX`, 100k characters) with `w?`, `h?` (1 to 800), `reply?: {id, name, text}` (name to 32, text to 100), `poll?: {question, options, hours?}` (`POLL`: 2 to 10 options of 80, question 200, up to 168 hours), `nonce?` (`[\w-]{1,64}`) | anyone | `{t:'chat', msg, fx?}` to everyone (the sender's copy also has `nonce`); `fx`: up to 3 magic word markers (`magicFx`). Stored; each channel is trimmed to `KEEP` (1000) plus pins, and the newest `PIC_KEEP` (20) previews | `LIMITS.message` (10 per 2 s), per address, exempt; notice with `nonce` |
| `forward` | `channel`, `src: {channel, id}` (a message in a channel the sender sees; never a file) | anyone | as `chat`, with `fwd: {name, channel, ts}` of the first author; a riff is shared by reference | `LIMITS.message` (chat's), exempt |
| `react` | `channel, id, emoji` (one RGI emoji up to 32 UTF-16 units, or a room emoji `:name:`) | anyone | `{t:'update', msg}` to everyone; toggles the sender's name; at most `REACTION_KINDS` (20) kinds, 50 names each | `LIMITS.change` (10 per 2 s), per address, exempt |
| `edit` | `channel, id, text` (non-blank, to `TEXT_MAX`) | its sender (by `byKey`, else `from`); not a poll, file or forward | `update`, `edited: true` | `LIMITS.change` |
| `delete` | `channel, id` | its sender or an admin | `update` with the tombstone; a riff's or stored file's blob is freed when no other message lists it | `LIMITS.change` |
| `pin` | `channel, id, pinned: boolean` | anyone | `update`; at most `MAX_PINS` (50) a channel | `LIMITS.change` |
| `vote` | `channel, id, option` (an index, or `null` to take it back; the same option again takes it back) | anyone, by name; at most `POLL.VOTERS` (100); not after `ends` | `update` | `LIMITS.change` |
| `pins` | `channel` | anyone | `{t:'pins', channel, msgs}` (pinned, oldest first, without pictures) | `LIMITS.change` |
| `search` | `q` (2 to 100 characters, or empty with a filter), `from?` (40), `in?` (50), `has?` (`SEARCH_HAS`: link, file, image, riff), `before?`, `after?` (ms) | anyone | `{t:'search', q, results \| error}`; at most `SEARCH_MAX` (50) `{channel, name, text, ts}`, newest first, case aside (beyond ASCII) | `LIMITS.search` (10 a minute) per address, exempt; **worker:** also `LIMITS.roomSearch` (60 an hour per room) |
| `typing` | `channel` | anyone | `{t:'typing', id, channel}` to the others | `LIMITS.typing` (1 per `TYPING_GAP`, 2 s) per member, silent |
| `jamDrag` (#697) | `song`, `at?: [{track, start, length}]` (≤ 16; samples; absent or `[]`: let go) | a member who last `open`ed that song | `{t:'jamDrag', id, song, at}` to the others who did, never stored; anything bad drops the whole message (`dragOf`) | `LIMITS.jamDrag` (10 a second) per member, silent |
| `read` | `reads: {channel: ts}` (`readsOf`: at most `READS_MAX`, 100; whole ms, not in the future; known channels or live song chats) | a member with a `who` | silent; the same `who`'s other sockets get `{t:'read', reads}` with what was newer | **host:** `LIMITS.change`, exempt; **worker:** the write budget |
| `dm` | `to` (a member id, not yourself), `text` (non-blank, to `TEXT_MAX`), `image?`, `w?`, `h?`, `nonce?`; or `to` and `src: {channel, id}` (a forward) | anyone | `{t:'dm', msg: {from, to, name, text, ts, image?, w?, h?, fwd?}}` to the two of them (the sender's with `nonce`). Never stored. "They aren't in the room anymore." | `LIMITS.message` per address (never exempt); notice with `nonce` |

### People and presence
| `t` | Fields | Reply or broadcast | Ration |
|---|---|---|---|
| `rename` | `name` (`nameFrom`; unique, case aside; not the same) | roster, and the notice "<old> is now <new>." to everyone | `LIMITS.rename` (1 per 5 s) per address |
| `avatar` | `pic`: a JPEG data URL up to `AVATAR_MAX` (40000), or `null` | `{t:'avatar', id, pic}` to everyone; kept for later joiners while the member is here | `LIMITS.avatar` (1 per 2 s), exempt, silent |
| `profile` | `profile: {color?, font?, about?}` (`NAME_COLORS`, `NAME_FONTS`, about plain to `ABOUT_MAX`, 190) | `{t:'profile', id, profile}` to everyone | `LIMITS.profile` (1 per 2 s), exempt, silent; a member's first is free |
| `status` | `status?` (plain, `STATUS_MAX`, 128), `emoji?`, `presence?` (`PRESENCES`: idle, dnd, invisible), `activity?` (`DAW_NAMES`) | roster (only when it changed) | `LIMITS.state` (30 per 10 s), exempt |
| `leave` | | **worker:** the account is forgotten here (not listed as Offline, read state gone); the app closes the socket after it. **Host:** ignored | |

### Voice and calls
| `t` | Fields | Who | Reply or broadcast | Ration |
|---|---|---|---|---|
| `voice` | `joined: boolean`, `channel?` (a voice channel, or `jam:<id>` of a song in the room; absent with `joined: true`: the first), `click?` (a reconnect's running click, `clickBack`) | anyone | the sender gets the channel's running click (`{t:'click', ...}`, or a bare `{t:'click'}` for none) and a jam voice's `play`; roster (`gone: <id>` when leaving). Leaving ends clip, Mute and Deafen. Joining with a signed-in account moves its other device out of voice (`{t:'moved'}`) | `LIMITS.state`, exempt |
| `mic` | `muted: boolean, deafened: boolean` | in voice | roster | `LIMITS.state`, exempt |
| `clip` | `on: boolean` | in voice | roster; turning on tells that voice channel `clipNotice` | `LIMITS.state`, exempt |
| `signal` | `to` (member id), `data` (any JSON; section 7) | anyone | `{t:'signal', from, data}` to `to` only; an unknown `to` is dropped | `LIMITS.signal` (1000 per 10 s) per member, exempt, silent |
| `ring` | `to` (member id) | in voice; not someone already in your channel | `{t:'ring', from, channel}` to `to` only | `LIMITS.rings` (5 a minute) per address and `LIMITS.ring` (1 per 30 s) per address and callee; notice |
| `sound` | `url` (a sound on the board) | in voice | `{t:'sound', from, name, url}` to that voice channel, the sender too | `LIMITS.sound` (1 per 2 s) per address; notice |

### Playing together (the room clock)
| `t` | Fields | Reply or broadcast | Ration |
|---|---|---|---|
| `time` | `c` (the client's clock, a number) | `{t:'time', c, s: server ms}` | `LIMITS.time` (20 per 10 s) per member, silent |
| `click` | `bpm` (20 to 300), `beats` (1 to 12), `at` (room ms, within 10 s of the server's now); none of them: stop | `{t:'click', bpm, beats, at, id}` to the sender's voice channel, the sender too; kept on those members for latecomers | `LIMITS.together` (10 per 10 s) per address; needs voice |
| `play` | `song` (`[\w-]{1,64}`), `from` (samples), `at`, `loop?: {from, to}` (bars 1 to 9999, to > from); no `song`: stop | as `click`; kept only in a song's jam voice, and only for its own song | `LIMITS.together` |

### Soundboard, emoji, scheduled jams
| `t` | Fields | Who | Reply or broadcast | Ration |
|---|---|---|---|---|
| `sounds` | `q` (plain, 50) | anyone | `{t:'sounds', q, results \| error}` (MyInstants, `searchSounds`; cached 30 min) | `LIMITS.sounds` (10 a minute) per address and `LIMITS.roomSearch` per room, exempt |
| `board` | `do: 'add' \| 'remove'`, `name` (1 to 40), `url` (a MyInstants MP3, `soundOf`) | anyone | `{t:'board', sounds}` to everyone; at most `BOARD_MAX` (48) | `LIMITS.board` (5 per 10 s), exempt |
| `emoji` | `do: 'add' \| 'remove'`, `name` (`[a-z0-9_]{2,32}`), `pic` (a PNG or GIF data URL up to `EMOJI_PIC_MAX`, 8192) | admins | `{t:'emoji', emoji}` to everyone; at most `EMOJI_MAX` (50) | `LIMITS.emoji` (5 per 10 s), exempt |
| `sticker` | `do: 'add' \| 'remove' \| 'get'`, `name` (`[a-z0-9_]{2,32}`), `pic` (add: a PNG, WebP or GIF data URL, at most 320 px a side and 256 KB) | add, remove: admins; get: anyone | add, remove: `{t:'stickers', stickers}` to everyone (at most 30); get: `{t:'sticker', name, pic}` to the asker. A sticker message is plain text `[sticker: name]`, or a KLIPY link with `st=1` (#623) | add, remove: `LIMITS.emoji`; get: `LIMITS.stickerGet` (120 a minute, over it dropped) |
| `event` | `do: 'add'` with `title` (plain, `EVENTS.TITLE`, 80), `when` (ms, within a year), `voice?`; `do: 'rsvp'` with `id, going: boolean`; `do: 'delete'` with `id` | anyone; delete: its maker or an admin | `{t:'events', events, mine}` to each member (its own `mine`; never a `byKey`); at most `EVENTS.MAX` (20), `EVENTS.GOING` (50) going | `LIMITS.event` (10 per 10 s), exempt |

### Room server extras
| `t` | Fields | Reply |
|---|---|---|
| `gifs` | `q` (plain, 50), `pos?` (plain, 200), `stickers?` (true: KLIPY stickers; the answer says `stickers: true`) | **worker:** `{t:'gifs', q, pos, results ...}` or `{t:'gifs', q, pos, error}` (KLIPY, server/previews.js `searchGifs`; `LIMITS.gifs` per address and `LIMITS.roomSearch`). **Host:** `{t:'gifs', q, error}` "GIF search works in rooms on the room server. ..." |
| `preview` | `url` (at most 500) | **worker:** `{t:'preview', url, ...}` (server/previews.js `fetchPreview`; `PREVIEW_PER_MINUTE` per address, `GIF_PAGES_ROOM` per room) or `{t:'preview', url, error}`. **Host:** `{t:'preview', url, error: 'Link previews work in rooms on the room server.'}` |
| `grant` | `who` (`a:<id>` or `g:<16 hex>`), `later?` | **worker:** an admin, or (while `invites` is `members`) a member with a grant, gives that `who` access (#544); `GRANTS` (20) a day per giver; the giver alone gets `{t:'grant', who, error?}` (someone who has access already is no error and writes nothing). `later: true` (#548, accounts on both sides): the account isn't here to be told, so an invite also waits for it on the account server; counts toward `INVITES`; the answer never says whether that account exists or what became of the invite, only that it couldn't be left (an older account server). **Host:** notice "A hosted room uses its password: share it to invite someone." |
| `invite` | `who` (`a:<id>`), `room` (a room name, `[a-z0-9-]{1,40}`) | **worker (#547):** tells each of that account's devices here `{t:'invite', from: <member id>, room}`; the sender alone gets `{t:'invited', who, error?}`. Never stored, never in chat. The sender's app sends it over a room both are in, after `grant` in the room it names; it gives nothing by itself. `INVITES` (20) a day per sender. No address: the room opens on the invited app's own server. **Host:** unknown message, ignored |
| `link` | | **worker:** whoever may `grant` gets `{t:'link', code}`, anyone else `{t:'link', error}`; to the asker only, never to other members (#545). `GRANTS` (20) links a day per maker. **Host:** unknown message, ignored (its welcome has no `links`) |
| `drive` | `do: 'status'` (anyone), `'link' \| 'unlink'` (admins) | **worker:** `{t:'drive', linked, email?, error?, used, max, driveUsed?, driveMax?, unset?}` (#644: bytes of the room's own storage, and of a linked Drive's budget; `unset`: no Drive can be linked. Also sent to admins when the room passes 80% or drops back), or for link `{t:'drive', url}` (Google's consent page: open it only after the user asked). **Host:** no answer |

### Admin commands: `{t:'admin', do, ...}`
Unknown `do`: notice "Unknown command." Not an admin: "Only room admins can do that." (`adminError`). Kick, ban, admin and unadmin need `id` of a member here; not yourself (but unadmin); kick and ban not an admin, and ban not your own address.
| `do` | Fields | Effect |
|---|---|---|
| `kick`, `ban` | `id` | the member gets `{t:'error', msg: '<admin> removed you from the room.'}` and is closed, its resume forgotten; roster with `gone`; notice to everyone. A ban keeps the address and the person (their `who`, where they have one) out until `unban` (worker: also ends their grant). **Worker:** a new peek key for everyone else |
| `unban` | | everyone banned can join again |
| `admin`, `unadmin` | `id` | roster and notice to everyone. **Worker:** admin follows the account and its keys (#749); a promoted member gets `{t:'key'}`. **Host:** only while connected |
| `newchannel`, `deletechannel` | `name` (`channelName`: `[a-z0-9][a-z0-9_-]{0,23}`, `#` and spaces taken) | `{t:'channels', channels, topics}` and a notice; deleting drops the channel's messages, audio and topic; at least one channel |
| `newvoice`, `deletevoice` | `name` | `{t:'voiceChannels'}`, roster for a delete (its members are out of voice), notice |
| `renamechannel`, `renamevoice` | `name`, `to` | `{t:'channelRenamed'}`, then the list, a notice; 5 per 10 s. On the room server a text rename costs the rows it rewrites (at least half a day's budget left for a big channel; 10,000 rows a room a day). A text channel's history, pins, topic and read places move (links keep the old name); a hosted room in today's app answers that it can't. People in a voice channel stay in it and its scheduled jams follow |
| `disconnect` | `id` | that member is out of voice: `{t:'moved', by}` to them, the roster, a notice. Admins too, never yourself |
| `topic` | `name`, `text` (plain, `TOPIC_MAX`, 200; empty clears) | `channels` and a notice |
| `open` | `open: boolean` | `{t:'open'}` and a notice; **worker:** closing ends strangers' peek keys. **Host:** open lives in memory (a restarted host starts locked) |
| `deleteroom` | | everything the room keeps goes; everyone gets `{t:'error', msg, code:'deleted'}`. **Host:** only the host's own app ("Only the host can delete a hosted room.") |
| `magic` | `op: 'get' \| 'toggle' \| 'all' \| 'save' \| 'remove'` (`magicChange`) | the list `{t:'magic', magic}` goes to admins only; `LIMITS.magic` (10 per 10 s), exempt |
| `babytalk` | `on: boolean` | `{t:'babytalk'}` and a notice to everyone; `LIMITS.babytalk` (5 per 10 s), exempt |
| `ee` | `op: 'add' \| 'remove'`, `phrase` (2 to 60 letters, numbers and spaces) | `{t:'ee', ee}` to everyone and a notice to the sender; `LIMITS.ee` (`room-core.ts` `ee`) |
| `roomname` | `name` (cleaned, cut to 40 characters; empty clears) | `{t:'roomLook'}` to everyone and a "renamed the room" notice; `LIMITS.roomLook` (5 per 10 s), exempt |
| `roompic` | `pic` (a PNG or GIF data URL up to `ROOM_PIC_MAX`, 65536; `null` removes) | `{t:'roomLook'}` to everyone; `LIMITS.roomLook` |
| `claim` | | **worker:** a room with no admin makes a member who joined by password (not only through open) its admin. **Host:** "The host is the admin here." |
| `password` | `password` (`''` removes it: invite-only) | **worker:** stored hashed; everyone gets a new `peek`. **Host:** "Change a hosted room's password in the host's app." |
| `access` | | **worker:** `{t:'access', grants: {who, by, at}[], invites}`. **Host:** notice |
| `invites` | `invites: 'members' \| 'admins'` | **worker:** who may grant access |
| `revoke` | `who` | **worker:** that grant goes; a new peek key for everyone else |
| `revokeall` | | **worker:** every grant goes, and every open invite link, admins' too (#545) |

## 5. The jam room: `{t:'jam', do, ...}`

The song document and every change are decided by rules.ts (`jamChange`, `jamAdd`, `jamMove`, `riffChange`, `fileChange`): servers only store what those return. The Rust core should port them, or better, check against the same JSON fixtures in CI (rewrite.md). The song format is described at the top of rules.ts's jam section (songs, tracks, clips, lanes, comps, markers, notes; positions in 48 kHz samples, `JAM.RATE`).

| `do` | Fields | Who |
|---|---|---|
| `open` | `song` | anyone: `{t:'jamChat', channel: 'jam:<id>', msgs, mine}` (the song chat's newest `SEND`; its system lines come beside them in `system`, which older apps ignore) then `{t:'jamSong', song}` (`jamSongFor`: no `byKey`, with `mine`); an unknown song gets `{t:'jamSong', song: {id, deleted: true}}`. `LIMITS.open` (10 a minute per member): over it the chat comes as `{t:'jamChat', channel, rationed: true}` |
| `new` | `name?` (40), `bpm?` (30 to 300), `beats?` (1 to 12) | anyone; at most `JAM.SONGS` (20) |
| `dupsong`, `edit` (`name, bpm, beats, text, key, countIn, loop, editors`), `delsong` | `song` | anyone who may edit the song (below); `delsong` its maker or an admin |
| song settings (#629) | | `key` (display only, 12 characters, `''` clears), `countIn` (0 to 2 bars, `null` clears), `loop` (`{from, to}` bars from 0, `null` clears), `editors` (`creator` or `everyone`; changed by the song's maker or an admin). All wait while someone else records. With `editors: 'creator'` every change, lock and upload from anyone but the maker and admins is refused, also when a ticketed take lands; `comment`, `dupsong` (the copy is open) and the song chat stay open |
| `duptrack` | `song`, `track` | anyone: a copy right after the track, the sender's, its regions on the same files; comments stay behind (#667) |
| `addtrack` (`name, sound?`), `track` (`track, name, gain, pan, stereo, mute, color, eq, sound`), `deltrack`, `order` (`tracks`) | `song` | anyone; `deltrack` an empty track, or its recorder, or an admin. At most `JAM.TRACKS` (16) |
| `group` (`group?, name?, color?, tracks?, order?`) | `song` | anyone. No `group`: a new one of `tracks`. `tracks` `[]` ungroups; `order` moves tracks in the same step. `song.groups` is `[{id, name, color, tracks}]`: no nesting, members kept next to each other in `tracks`, empty groups dropped, a duplicated track joins its source's |
| `clip` (`start, in, length, lane, comp, gain, fadeIn, fadeOut, notes`, `to`: another track of the song, same kind, the region moves there), `copy` (`start`, `to`?: a new region on the same file, no upload), `split` (`at`), `join` (`with`), `delclip`, `dellane` (`lane`), `midi` (`track, start, length, name, notes, sound`) | `song, track, clip` | anyone; deletes by the recorder or an admin. Caps: `JAM.CLIPS`, `JAM.LANES`, `JAM.SEGMENTS`, `JAM.NOTES`, `JAM.SONG_NOTES` |
| `marker` (`marker?, at, name, del?`), `comment` (`comment?, at, len, track, clip, text, color, reply, done, del`) | `song` | anyone; editing or deleting a note: its writer or an admin. `JAM.MARKERS` |
| `lock` | `song, tracks?, takes?` | the record lock: roster `rec`/`recTracks`; others can't touch those tracks' takes, the tempo or the song while it's held |
| `unlock` | | releases it |
| `upload` | `song, track?, name, ext` (`JAM.EXTS`), `size` (up to `JAM.FILE_MAX`, 50 MiB; to a Drive `JAM.DRIVE_MAX`), `start, in, length`, `lanes?, lane?, into?, dry?`; or `bounce` (a MIDI region's render: `pre, tail, end, v`); or `clip` + `blob` (move a take to the Drive), `req` | anyone |
| `dry` | `song, key, size, ext` (`flac` or `wav`), `req`: upload a take's dry copy (#476). `jamTicket` as `upload`, the same size and room/Drive caps | the maker only, once. On landing, `dry: {key, blob, ext, size, by, drive?}` is set on every clip and lane with that key, in every song that has one (each saved and sent as `jamSong`; `changed` stays). The blob counts in `by`'s caps once and is freed with the last clip or lane naming it; an `upload` naming an uploaded key (anyone's rebounce) gets the stored `dry` whole. Older apps ignore the extra fields |
| `riff` | `channel, size` (up to `RIFF.FILE_MAX`, 2 MiB), `length` (up to `RIFF.SECONDS`, 60), `peaks` (up to `RIFF.PEAKS`, 100, each 0 to 1), `req` | anyone; a voice clip in chat |
| `file` | `channel, size` (up to `CHAT_FILE.MAX`), `text` (files.ts's `📎 name (size)\n[file:id]`), `image?, w?, h?`, `req` | **worker only:** a chat file stored in the room |
| `uploaded` | `ticket, file, req` | **worker only:** a Drive upload finished |

Every change (not `open`, `lock`, `unlock` or an upload) is stored, then each member gets `{t:'jamSong', song, from, created?}` (each its own `mine`; `created: true` after a `new` or `dupsong`: the app whose id is `from` opens it) or `{t:'jamSong', song: {id, deleted: true}, from}`, then everyone `{t:'jams', jams}`. A deleted song's jam voice members are out of voice. A refusal is a notice. **`req`** (a positive integer ≤ 2^31, else ignored) on any edit is echoed in the `jamSong` it caused (only the sender's copy) and in its refusal `{t:'notice', text, req}`; uploads keep their own `req` on `jamTicket`. **`{do:'batch', song, ops:[1–16 edit ops], req?}`** applies the ops in order, all or none (`jamBatch` in rules.ts, run by `jamChange`): the first error refuses all with its text; one store, one `jamSong`, one `LIMITS.jamEdit` unit; no `batch`, `upload`, `lock`, `unlock`, `new`, `dupsong`, `delsong`, `open`, `riff`, `file` or `uploaded` inside. An older server answers "Unknown jam change.": the client falls back to single edits.

**Uploads** (takes, bounces, riffs, chat files): the socket only hands out a one-time ticket; the bytes go over HTTP.
1. `{t:'jam', do:'upload' | 'dry' | 'riff' | 'file', req, ...}`: `req` is the client's own integer for this upload. The server answers `{t:'jamTicket', req, ticket, drive?}` or `{t:'jamTicket', req, error}`. At most `JAM.TICKETS` (4) open per member; a ticket lasts `JAM.TICKET_MS` (5 min; a Drive one `JAM.DRIVE_TICKET_MS`, a day). pf-relay counts uploads under way in those 4 and in the room's size too, and ends one that takes over 60 s plus its size at 8 KB/s. Ration: `LIMITS.jamUpload` (10 a minute) per address, never exempt. Edits: `LIMITS.jamEdit` (20 per 10 s), exempt.
2. Without `drive`: `POST <room>/jam/<ticket>` with exactly `size` bytes (`Content-Length` no bigger). The first MiB must be that format's audio (`audioOk`). Answer `{blob}` or `{error}` with 403 (used, unknown or expired ticket), 413 (bigger than announced), 400 (cut short), 415 (not audio), 409 (the change no longer fits), **worker only** 507 (the server's storage is full), **host only** 500 (couldn't save) and 410 (the room was deleted meanwhile). On success the take lands in its song (`jamSong` + `jams`), or a riff or file posts its chat message.
3. With `drive` (**worker only**): `drive` is Google's resumable upload session; the client PUTs the bytes there, then sends `{t:'jam', do:'uploaded', req, ticket, file}`, answered `{t:'jamTicket', req, blob}` or `{t:'jamTicket', req, error}`.
4. Downloads: `GET <room>/jam/blob/<blob>?key=<jamKey>`.

Caps (rules.ts `jamRoom`): `JAM.ROOM_MAX` (200 MiB a room; worker: 1 GiB while the server is private), `JAM.MEMBER_MAX` (100 MiB per name), a linked Drive's `JAM.DRIVE_ROOM_MAX`; **worker** account-wide: `ACCOUNT_MAX` (3.5 GiB), per address `JAM.ADDR_HELD` held and `JAM.ADDR_DAY` a day. A full room drops its oldest unpinned chat files to make room (never takes or riffs).

## 6. Rate limits, lockouts and budgets

`limited` in rules.ts counts per key in memory: a room server that sleeps, or a host that restarts, forgets them. Over a limit, the message is refused with the limit's `error` as a notice, unless marked silent. The per-message rations are in section 4; the rest:
| Limit | Value | Key | Where |
|---|---|---|---|
| `LIMITS.join` | 10 a minute | address, per room | both (worker: `JOIN_LIMIT` var in tests); never a valid resume; host: not loopback |
| `LOCKOUT` | 5 wrong passwords, then 60 s | address | both; a right password clears it; the open room skips it |
| `WAITING_MAX` | 16 unjoined sockets | address | both |
| `ADDR_WRITES` | 1000 writes a UTC day | address, per room | **worker:** each message in its `WRITES` list costs one (not `jam` open, kick or ban); a join costs one, a wrong password `WRONG_COST` (10), a chat file one per MiB, a `read` one per channel. Over it: the `WRITES_FULL` notice (a `jamTicket` error for uploads; nothing for `read`); voice still works |
| `ROOMS_MADE` | 5 new rooms in 90 days | address | **worker** |
| `GRANTS` | 20 grants a day, and 20 invite links a day (counted from `links`) | giver, per room | **worker** |
| `INVITES` | 20 a day, `invite` and `grant` with `later` together | sender (a guest: their address), per room it is sent through | **worker** |
| `LIMITS.roomSearch` | 60 an hour | room, per kind (gifs, sounds, chat) | **worker** (chat search); sounds on both |
| idle | 75 s silent, or not joined in 10 s | socket | **host** (`IDLE_MS`, `JOIN_WAIT_MS`) |
| accounts | see section 8 | address, account | **worker** |

Exemption: on the host, the loopback admin (the host's own app) skips every ration that goes through room-core.ts `limit` and `searchOnce` (and `signal`). Never on the room server.

## 7. WebRTC signaling (peer to peer; the servers only relay)

Voice, video and files never pass through either server. `{t:'signal', to, data}` is relayed as `{t:'signal', from, data}`; neither server reads `data`. The client accepts a signal only from a member the raw roster has in its own voice channel, while the roster also has itself there (never a ghost): anyone else must not get our microphone by sending an offer.

`data` is one of (renderer/rtc.ts `Signal`, renderer/files.ts):
| `data` | Meaning |
|---|---|
| `{description: {type, sdp}}` | an offer or answer |
| `{candidate}` | a trickled ICE candidate |
| `{reset: true}` | drop your end: a new offer follows (the watchdog) |
| `{label: {stream, kind: 'camera' \| 'guitar'}}` | the next offer's stream with that id is the camera or the guitar track (sent before the offer). Unlabelled video is a screen share; unlabelled audio is the voice or share sound |
| `{watch: boolean}` | the sender watches our screen share or stops: our share's senders are turned on or off for them (no renegotiation). Never said: still sent |
| `{file: {...}}` | a peer-to-peer file download (below) |

Who calls whom (rtc.ts `syncPeers`, `createPeer`, `handleSignal`):
- **Only the lower member id starts a call**: on each roster, for every member in the same voice channel with a higher id than ours, create a peer connection (which offers through `onnegotiationneeded`). The higher id waits and creates its end when an offer arrives; a non-offer from an unknown peer is dropped.
- "Perfect negotiation": the higher id is polite (`polite: myId > id`). On a collision the impolite side ignores the incoming offer; the polite side rolls back and answers.
- The watchdog: the side that started (the impolite, lower id) sends `{reset: true}` and rebuilds both ends if the connection isn't `connected` within 10 s. `failed` calls `restartIce()`.
- Peers not in our voice channel any more are closed. A roster's `gone` hangs up at once.
- Track order: the microphone first (its mid is the lowest: the latency estimate reads it), then the guitar, share and camera.
- ICE servers: the welcome's `iceServers`, else STUN only (`stun.l.google.com:19302`, `stun.cloudflare.com:3478`).

SDP munging (renderer/sdp.ts `mungeOpus`), on **every** Opus `a=fmtp` line of both the remote description (before `setRemoteDescription`) and our own (before `setLocalDescription`; Chrome takes the decoder's channel count from the local `stereo=1`): set `useinbandfec=1`, `stereo=1`, `sprop-stereo=1`, `maxaveragebitrate=510000`, `cbr=1`, keep the other parameters, remove every `a=ptime` line and add `a=ptime:10` after the fmtp line. Idempotent. If the browser refuses our munged local SDP (not glare), set the plain one (mono). Bitrates come from `QUALITY` per sender through `setParameters`, not the SDP. A screen share's sender uses `degradationPreference: 'maintain-resolution'`.

Peer-to-peer files (renderer/files.ts; used whenever the room has no `fileMax`, or the file is bigger): a chat message's text names the file (`📎 name (size)\n[file:<id>]`) and its sender's member id. The downloader makes a new RTCPeerConnection with a data channel and sends `{file: {want: <id>, xfer, description, voice, pings: true, ready: true}}` (a full, non-trickled offer). The sender answers `{file: {xfer, description}}`, or `{file: {xfer, error: 'gone' | 'busy' | 'failed'}}` (at most 8 served at once). Over the channel: one JSON line `{name, size, type}`, then the bytes; the receiver echoes `ping:<ms>` strings so the sender paces itself during a call. **Ranges (additive, #1125):** an asker that can pull ranges adds `ranged: true` to its ask. A sender that serves them sends the name line, then the text `ranged`, and then sends only the bytes of each text `range:<start>-<end>` it is sent (bytes `start..end`, end exclusive, inside the file, at most 16 MB, one at a time), keeping the channel open until the asker leaves or sits idle 30 seconds (the asker opens a new connection when it pulls again). A sender that doesn't know `ranged` sends the whole file after the name line, which is how the asker knows to take it whole.

## 8. Accounts and signed identities (room server only)

`POST /account/<action>` with a JSON body sent as `text/plain` (no CORS preflight), the session `token` in the body, never in a URL. Answers are JSON with an HTTP status; errors are `{error}` (401 means signed out; 429 a ration; `code: 'privateServer'` on a private server's sign-up).
| Action | Body | Answer |
|---|---|---|
| `signup` | `user` (`[a-z0-9_.-]{3,32}`), `password` (10 to 256), `device?` | `{token, user, recovery, ksalt}` |
| `login` | `user, password, device?` | `{token, user, ksalt}` |
| `recover` | `user, code` (the recovery code), `password` (new), `device?` | `{token, user, recovery, ksalt}` |
| `refresh` | `token` | `{user, device, discord}`; the session lasts 30 more days |
| `logout` | `token`, `all?: true` or `device?` | `{ok}` |
| `devices` | `token` | `{devices, pass, discord, access?}` |
| `settings` | `token`, `set?: {key: {v, t}}`, `enc?: 'v1'` | `{settings, ksalt}` (last write wins per key; renderer/sync.ts says which keys; secrets are encrypted on the device) |
| `password` | `token, password, next, set?` | `{ok, ksalt, recovery?}` |
| `recovery` | `token, password` | `{recovery}` |
| `unlock` | `token, password` | `{ok}` |
| `discord/start`, `discord/finish`, `discord/unlink` | see accounts.ts | Sign in with Discord (`{url, flow}`, then a code or the callback's cookie) |
| `identity` | `token, aud` (a room's `ws:` or `wss:` origin) | `{identity, exp, relink?}` |
| `invites` | `token, answered?` (`{room, by?}[]`, removed first: everyone's to that room, or one sender's) | `{invites: {room, by, name}[]}`, oldest first: the ones waiting for this account (#548), of this site only (the Worker says which it is, never the app). Asking writes nothing |
| `access` | `token, add? \| remove?` | a private server's allowed Discord names |

Rations: 60 calls a minute per address (`discord/finish` 90, `identity` 60 of its own); `LIMITS.signup` (5 a day per address, 200 in all); 10 sign-ins an hour per address; 5 wrong passwords lock an address a minute, 10 lock a username 15 minutes.

**A signed identity** (server/identity.ts): `base64url(JSON payload) + '.' + base64url(Ed25519 signature over the first part)`. Payload `{sub: account id, aud: the room's ws origin, exp: ms (IDENTITY_MS, an hour), kid, dev?, dl?, ok?}`. The room server checks it against `GET /account/identity-key` (kept per room) and the origin the socket was dialled at. `ok: true` means a private server allows that account. The app asks for a new one per room origin and sends it in `join` and the peek URL.

## 9. Room server vs hosted room

`server/parity.test.js` runs every protocol case against both and lists the intended differences in its `DIFFERENT` table; any other drift fails it. `test/shared.test.js` checks both handle the same message types, but for the declared differences. The differences:
- **Admins:** host: the host's own loopback socket is admin, and anyone it promotes while connected; no keys. Room server: admin keys per room (`key` in the welcome or `{t:'key'}`) and admin accounts (#749); `claim` for a room with no admin.
- **Password:** host: set in the host's app only; required to host. Room server: the first join sets it; admins change or remove it (invite-only).
- **Access by who (#544):** room server only (grants, invites, revoke, invite links #545: `welcome.links`, and invites by who #547: `welcome.mayInvite`, true for someone who could `grant` as they joined; the room checks again each time). The host keeps its password, since it listens on every network.
- **Identities, accounts, Offline, private server:** room server only. On a host a signed-in user is a guest (`who` is always `g:`), no `offline`, no `device`.
- **TURN:** room server only (`iceServers`).
- **Chat files stored in the room** (`fileMax`, `jam` do `file`, `/jam/file/`): room server only.
- **Google Drive** (`drive`, `jam` do `uploaded`, Drive tickets): room server only; the host doesn't answer `drive`.
- **GIF search and link previews:** fetched by the room server; the host answers each with an error.
- **Peek** (`{t:'peek'}`, `/peek`): room server only.
- **Write budget, rooms made, the account-wide jam ledger, the per-room search cap:** room server only.
- **Rations:** the host exempts its own loopback admin from `limit` rations (`exempt` in its port).
- **`read`:** host: rationed as a change; room server: the write budget.
- **`leave`:** room server only (the host ignores it).
- **Resume secrets:** room server: stored, survive a restart; host: in memory.
- **The room open:** host: in memory (starts locked).
- **Delete room:** host: only the host's own app.
- **Storage:** room server: Durable Object SQLite (`.claude/notes/data.md`); host: chat.db next to the app's data, audio in a `jam` folder.
- **Transport:** worker closes with codes, rejects binary frames, sleeps between messages (ping answered without waking), 429 for too many unjoined sockets; host checks `Origin`, terminates idle sockets, blob ids up to 40 characters (worker 100).

## 10. Existing tests to reuse as conformance tests

| Part | Tests |
|---|---|
| Join, password, lockout, welcome fields, lite join, `who`, names, roster, ping | parity.test.js (the join, lite join, who, lockout, open room, name and roster cases); room.test.js (the first join, joins a minute, sockets waiting, lockout keys, the welcome full to the brim, lite join rows, the write budget, rooms made, private server in accounts.test.js); host.test.js (join, Origin, hosting needs a password, lockout addresses, sockets waiting, keepalive and idle) |
| Resume and reconnect | parity.test.js (seamless reconnect; two reconnects with one secret); room.test.js and host.test.js (resume cases, a real workerd restart); `scripts/web-e2e.js` (the room server restarted mid-call); `scripts/e2e.js` (the fallback reload) |
| Chat, nonce, message tools, search, forward, DMs, typing, read state, pins, polls | parity.test.js (chat, nonce, message tools, search, forward, DMs, typing, read state); room.test.js (rate limits, picture previews, search filters and rows read, forward and riff blobs, topics and polls, peek summary) |
| People: rename, avatar, profile, status, mute and deafen, clip | parity.test.js (rename, avatar, profile, mute and status, statuses, clip flag); room.test.js (status and clip limits) |
| Voice channels, ring, soundboard, emoji, events, magic, baby talk | parity.test.js (voice, ring, soundboard, room emoji, scheduled jams, babytalk); test/shared.test.js (magic words, babyTalk, statusOf, nonceOf, readsOf) |
| Admin commands and access | parity.test.js (kick and ban, admin and unadmin, unknown command, text channels, topics, open room, delete the room, claim and password, access, grant, invite links); room.test.js (admins, claim, ban, access by who, invite links, admin by account, one account is one person) |
| Playing together | parity.test.js (playing together); room.test.js and host.test.js (the room clock, jam voice) |
| Jam room, uploads, riffs, chat files, Drive | parity.test.js (jam songs, song notes, riff tickets, riff audio over HTTP); room.test.js (the timeline doc, tickets, the ledger, locks, take folders, MIDI, the attachment size); host.test.js (jam rules: every `do`, locks, markers, take folders, dry takes, MIDI; a dry take's upload is in parity.test.js too; jam room and riffs on the host); server/drive.test.js (Drive) |
| Transport and junk | parity.test.js (junk in every field); room.test.js (oversized and junk messages, workers.dev paths, `/update`, the web app at `/`); host.test.js (oversized before login, fields that throw) |
| Accounts and identities | server/accounts.test.js |
| Signaling and SDP | host.test.js (`mungeOpus`, `setLocal`); test/rtc-queue.test.js, rtc-hint.test.js, rtc-share.test.js; the two-copy call in `scripts/e2e.js` and the web e2e (real calls, lower id offers, share, files) |

The test client both server suites use is `server/test-client.js`. parity.test.js starts host.ts on a free port and the Worker in local workerd (`unstable_dev`), so a Rust `pf-relay` can join it as a third backend, and a Rust client can be driven against both.

## 11. Gaps

- **No schema.** Message shapes live only in the validators of rules.ts and the handlers; nothing machine-readable says which fields a message has. `pf-proto` with ts-rs and shared JSON fixtures (rewrite.md) would be the first one.
- **Notice text is API.** The app acts on some notice strings (admin.ts `passwordNotice` matches "Password changed."; a refused message is matched by its `nonce`, not text, which is better). Error codes exist only for `privateServer` and `deleted`. A Rust client must keep these strings until they become codes.
- **No version negotiation.** `v: 2` is sent and received but barely read; there is no server version in the welcome and no way to refuse a too-old client except by message text.
- **`signal` data is unchecked** by both servers (any JSON up to `MESSAGE_MAX`); only the client validates it.
- **The host checks no signed identities** (#549): `who` there is always a guest's, so per-account features (admin by account, Offline, read state across devices) don't exist on a host.
- **Close codes differ** (the host sends none), and binary frames are handled differently. Nothing depends on them today; a Rust relay should match the worker's.
- **Rations are in memory:** a sleeping room server forgets them (a few more get through). Not a protocol rule a client can rely on.
- **parity.test.js runs without identities, TURN logins or a Drive** (both servers agree there by construction); accounts.test.js and drive.test.js cover those on the room server only.
- **The jam document has no separate spec**: rules.ts's jam section is it, and host.test.js and room.test.js are its tests. Porting it means porting those cases.
- **The file transfer and share labels ride inside `signal`**: they are a peer protocol between apps, versioned only by optional fields (`pings`, `ready`, `watch`).
