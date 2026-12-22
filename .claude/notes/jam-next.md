# Jam room in Ping Floyd Next: design proposal

**Status:** a proposal from the design lead, 2026-12-16. Nothing here is built yet.
**Sources:** `.claude/notes/jam.md`, rewrite.md §5 M9, rewrite-adr.md (ADR-013/025/026/030/031/040), parity.md "The jam room", the code on `origin/rewrite` (`renderer/jam*.ts`, `shared/rules.ts` `jamChange`, `crates/pf-proto/src/jam.rs`), issue #947 (pf-engine), and the jam issues (#384, #465, #471, #474, #534/#538/#539/#553, #580, #583, #595, #643, #644, #679, #693, #697, #745, #868).

## 0. The constraint, and how this proposal keeps it

The **song format stays byte-compatible.** `pf-proto::jam::Song` already mirrors today's JSON, and the TypeScript server stays the only authority: it runs `jamChange` in `shared/rules.ts`, stores the song, and broadcasts the whole song as `jamSong` after every change.

That gives one useful fact. **A client never writes the song itself; it sends ops.** So:
- **New op types are safe.** The old app only ever sees the resulting song, which keeps today's shape. A new op needs a server PR on main, deployed before Next uses it.
- **New song fields are the real risk.** Nothing below needs one. Every improvement fits today's song shape. Two server *messages* gain an optional field (`req` echoed in `jamSong`); the old app ignores unknown fields.

Two things Next must get right, or friends lose access to their own takes:
- **The same `ownerKey`.** Delete rights follow `byKey`, the hash of the install's ownerKey. Next must send the account's ownerKey (account sync), or for guests the one in `next-import.json` (ADR-040). Without it, a friend can't delete their own takes from Next. Done in pf-core (`account/owner.rs`, #1482): every connect, lite too, asks the `Identity` for it, so the UI never handles it. One made while the account's was out of reach gives way to the account's (`sync::scan`).
- **Track locks in the new shape.** Next always sends `lock` with `tracks`. A lock without `tracks` holds the whole song, as an older app's does.

## 1. Architecture

### 1.1 Where things live

| Piece | Where | Notes |
|---|---|---|
| Song model and rules | `pf-core::jam` (`jam/model.rs`, `jam/rules.rs`, `jam/edit.rs`, `jam/files.rs`, `jam/take.rs`) | Song types are pf-proto's. `rules.rs` ports `jamChange` and the pure helpers in `jam-pass.ts`: `playable`, `swipeComp`, `takePlace`/`passesOf`, `trimmed`, `clipEdit`/`editStep`/`remapPart`, `dropStart`, `tickSamples`, `notesHeard`, `bounceDue`. Compiles to wasm (the web player uses `playable`). |
| Jam state | a `JamState` field of the one `Store` task (ADR-025), not a task of its own | It holds the list, the open song, pending ops, undo/redo, locks, transfers, takes and the layout model. One owner, as the ADR says. Heavy work (decode, peaks, export) never runs in the Store. |
| Persistence | Next's SQLite, three tables | `jam_song (room, id, json, seen_json)`: the last song we got, and the song as it was when we last closed it. `jam_take (id, room, song, track, start, punch, passes, state, err)`: the take journal. `jam_outbox (id, room, kind, payload, tries, next_at)`. |
| View model | `JamVm` (ADR-026) | Layout (open panes, sizes, focus), tracks, regions, folders, locks, the problem line and transfers. The playhead, meters and peaks use their own feeds: the playhead and meters from shm atomics, peaks as `Arc<[i8]>` mip levels. |
| Audio | `pf-engine` (#947) | Playback, recording, the click, offline renders, peaks, the loopback Measure. All jam file reads and writes on the audio side. |
| Network | the app (`pf-core` over the `Socket`/`Http` traits) | Ops, tickets, uploads, downloads, Drive PUTs, the room clock. |

### 1.2 How edits sync: today's ops, applied at once

**Today.** An edit is sent, then the app waits for the room's `jamSong` before the next one (`jam.editWait`, jam-regions.ts:347). Undo waits for the reply too. Every change re-renders and, in pf-host, reloads the whole song: any change to `engKey` sends `jam.load`, which resets the FIFO and drops a block (jam-play.ts:458–485).

**Next: predict, send, reconcile.**
1. A `Command` (say `MoveRegion`) becomes the same op today's app sends (`{t:'jam', do:'clip', …}`).
2. `rules::apply` runs it locally on `confirmed ⊕ pending` and shows the result at once. These are the same rules the server runs.
3. Ops go out **one at a time** (today's ordering and the rate limit, `LIMITS.jamEdit` 20 per 10 s). Ops queued behind it coalesce: five arrow-key nudges on one clip become one `clip {start}`.
4. When `jamSong` arrives: if `from == me` and the server has its `req` (below), the head op is acked. Without `req`, a `from == me` song after our send counts as the ack, which is today's assumption. `confirmed` becomes the server's song, and the remaining pending ops are re-applied on top of it (a rebase). A `notice` refusal drops the head op and shows the server's words in the status line, as today.
5. **Conflicts** stay last-writer-wins per op, which is right for a handful of async friends. What changes is that they're visible. If a rebase finds that a pending op no longer applies (the clip is gone, or locked by a new take), it's dropped and the status line says "Sam deleted that take." Undo keeps today's rule (`editStep`: undo only while the take still reads `after`).

**The port's fixtures.** A node script runs today's `jamChange` over generated cases: every op kind, refusals, take folders, MIDI, locks and caps. It writes `crates/pf-core/tests/fixtures/jam-rules/*.json`, and the Rust port must give the same song or the same error text. CI regenerates the fixtures on main changes, so a rules change on main fails Next's tests until the port follows. This is how "a song made in either app opens in the other" stays true over time.

**Server additions (one small PR on main).** All are additive; an old app never notices.
- `req` on any `jam` op, echoed in the `jamSong` it caused (and in the refusal notice). That makes acks exact, and lets Next pipeline 2–3 ops instead of 1.
- `do:'batch', ops:[…]` (≤ 16): applied to a copy in order, all or none, one broadcast, one unit of the edit ration. It's for multi-region moves and deletes, paste, and undoing a multi-region step. An older server answers "Unknown jam change.", so Next falls back to one op at a time.

### 1.3 Engine API over #947's IPC

All of this is wire types in `pf-engine` (serde, length-prefixed), mapped onto pf-audio commands. Audio paths are the app's cache paths: both processes are ours, and the engine checks they sit under the jam folders, as `jamRun` does today.

**Commands, app → engine**
- `SongLoad { key, tracks: [TrackPlan] }`: each `TrackPlan` is `{ id, gain, pan, mono, mute, solo, eq, rack?, pieces: [Piece] }`, and each `Piece` is `{ id, path, start, in, len, gain, fade_in, fade_out, seam_in, seam_out }`. This is what `playable()` gives, as pf-host's `jam.load` takes today. ≤ 512 pieces, 16 tracks.
- `SongPatch { upsert: [(track, Piece)], remove: [piece id], mix: [(track, Mix)] }`: **applied without resetting the stream.** The streaming thread refills only the windows the patch touched, on the next read-ahead. A move during a loop is heard on the next pass, with no gap.
- `Transport`: `Play { from, at: Option<EngineSample> }`, `Stop`, `Seek`, `Loop(Option<(from, to)>)`, `Tempo { bpm, beats }`, `Click { on, level }`, `CountIn(bars)`, `Punch(Option<(in, out)>)`.
- `Arm { takes: [{ strip, path, dry_path? }], adjust }`, `Record { on }`. The engine stops at the punch-out itself (today the page polls `punchOut` every 100 ms).
- `Render { id, job }`, with `job` one of `Mixdown { range, format, normalize }`, `Stem { track, … }`, `Region { clip }` (drag out), `Midi { notes, sound, pre, tail }` or `Rebounce { … }`. Writes the file and returns progress events.
- `Peaks { path, out }`: decode once, write the peak file (§2.5).
- `Measure { strip }`: loopback impulses and the round trip (§2.2).
- `GroupClick { at, bpm, beats } | None`: click for everyone (§2.8).

**Events, engine → app**
- `TakeProgress { take, bytes, passes }`
- `TakeDone { takes: [{ strip, path, latency, passes, dropped, underruns }] }`
- `RenderProgress`, `RenderDone`, `RenderError`
- `PeaksDone`
- `MeasureDone { round_trip, reported }`
- `Faulted`

**Shared memory:** `(sample_pos, host_mono_ns)` written each callback, so the app has the playhead and a clock map with no messages; the transport state; the per-track meters.

**Restart (#947's supervisor).** The client resends the song key, mix, tempo and loop. A take in progress is not resumed: its WAV and sidecar make it a crashed take (§2.1).

**MIDI with a VST3 instrument** renders in a second `pf-engine --render` process, as `renderApart` does today, so a bad instrument can't take the live engine down.

### 1.4 File cache

- `jam/cache/<blob>.<ext>`: immutable, because blob ids are never reused. Downloads go through `Http` straight to disk. A partial download is a `.part` file, resumed with `Range` if the room server honours it (to check), else restarted.
- `jam/peaks/<blob>.pk`: §2.5.
- `jam/takes/<uuid>.{flac,wav,json}` and `jam/dry/<uuid>.<ext>`, as today, plus the JSON sidecar (§2.1).
- **An LRU cap** (default 10 GB, in Settings > Jam room). It evicts cache and peak files of songs not opened in the longest time. It never evicts files of the open song, anything in the outbox, takes, or dry copies.
- **First launch:** today's `jam-cache/` is imported read-only (ADR-040) by hard copy, or by pointing at it if same-volume renames are refused.

### 1.5 Latency compensation of takes

The engine places takes exactly as pf-host does:

> start = playhead at record − (driver in + out + the strip's plug-in latency + adjust)

Loop passes start `latency` after each wrap. That's what pf-host's tests check, and they're ported (§3, PR B).

What changes is that **every input is an engine input** (§2.2), so there's one formula for every strip and no browser path. The `adjust` per device stays (today's Recording offset) and is set by Measure instead of by hand.

## 2. Improvements, ranked by value to these users

Each item gives the problem, the change, its cost, and its effect on the song format.

### 2.1 Never lose a take: a take journal and an automatic outbox

**Problem.** A take's placement lives in `localStorage['jamTake:<id>']` (jam-take.ts:174), and Next has no localStorage.

Recovery is manual. The song shows **Upload your last take** "(and N more)" one at a time (jam-take.ts:573–583), and only in that song.

Uploads die with a room switch (#580), an engine idle quit (#465), an engine stop before arming (#471), an unplugged interface (#595), or a cap reached mid-take (#384). Each was patched case by case.

Tickets wait at most 60 s for a reconnect (`roomAsk`), and the upload is one bare POST: a dropped connection restarts it from zero.

**Change.**
- **At arm time**, the app writes `<take>.json` next to the take file: song, track, record point, punch, strip, dry key. The engine appends each pass as it closes. That sidecar is the take's truth, and the SQLite `jam_take` row mirrors it.
- **The outbox.** A finished take is an outbox entry, not a button. The Store uploads entries in order, whatever song is open:
  - retries with backoff (10 s, 30 s, 2 min, then 10 min);
  - after a reconnect, a restart or a room switch back;
  - and waits out "Slow down" as today.
- **Only a refusal that a retry can't fix shows UI**: over a cap, song deleted, track gone. Over a cap gives "Save to a file" and "Link Drive". Song gone gives "Save to a file". A gone track lands on a new track, as today.
- **On launch** the journal is scanned: crashed takes (WAV with no `done`) are placed from their sidecar and queued.
- **Every in-flight item shows in one place**: a transfers chip in the control bar ("2 takes uploading"). Clicking it opens the list. #643's in-place ghosts and rings stay.
- **Leaving a room mid-upload no longer needs to ask** (#580): the upload just continues later. Leaving mid-*take* still asks.

**Upload takes: ask each time** (#1515, Song settings > Yours, `rec.json`):
- The setting when Record starts marks the sidecar with `ask` (the recording's id). Its outbox row is **held**: `ask` in the payload and a `next_at` that never comes (`transfer/ask.rs`), so no build sends it, older ones included.
- One box per room lists every recording that waits: Upload, Discard (asks again) or Not now. Only Discard deletes. Changing the setting back leaves waiting takes waiting.
- Uploaded, its dry copy follows it (`dry` row, once the take lands). Discarded, the dry copy goes too.
- The take folder it lands in (`into`) is settled when it finishes, so what others record there meanwhile never takes it in. Track or folder gone by then: a new track or its own region. Song gone: kept, with Save to a file and Discard.

**Cost.** Medium. It's mostly `pf-core::jam::take` plus two tables; the engine writes the sidecar's passes.

**Format:** none.

### 2.2 One recorder for every input, sample-exact, and Measure that works on interfaces

**Problem.** Today has two recorders:
- **pf-host, for Low latency strips.** Exact.
- **A browser worklet, for everything else.** It places takes from Chromium's reported latencies (±10 ms), stitched to pf-host's clock through `pfOffset` and `getOutputTimestamp` at the take's end. It records WAV, so ~3 minutes fills 50 MB, and drift is fixed with an odd WAV rate (`fileRate`).

Then there's Measure. It works only for browser strips on a cable, and "Low latency and app strips keep the manual offset" (jam.md). That leaves the owner's intended setup, an interface with wired headphones, depending on drivers that under-report converter delay. That's the cross-machine misalignment #534 was really about: each friend's takes sit a few ms off by their own interface's unreported delay. #538, #539 and #553 were closed because the intended setup is "exact", which is only true when the driver reports honestly.

**Change.**
- **Every strip is an engine strip** (pf-engine owns every device), so one recorder records every armed strip from the same sample, placed by one formula. The browser recorder, `pfOffset`, `placeWeb`, `fileRate` and the two-context drift caveat are deleted, not ported.
- **Every take is FLAC**, encoded live with a WAV crash file, as pf-host does (licence check: a permissive FLAC encoder crate, or our own; to verify in deny.toml).
- **Measure in the engine** for any strip whose device has an output the user can loop back, either with a cable or through the interface's own loopback channel. It plays 3 impulses out, records them in, and takes the median round trip minus what the driver reports. The result is the device's `adjust`, saved per device and shown as "Measured: +2.4 ms beyond what the driver reports".
- **Prompt for it** once per interface on the first Record, as a one-line hint with a Measure button. Never blocking.
- **Built-in mics** in WASAPI shared or CoreAudio still use reported latency, which is better than Chromium's. The owner's "supported setups" rule stands: no Bluetooth work and no timecode.

**Cost.** Medium. Most of it is in PR B. It also removes ~1,000 lines of today's placement code from scope.

**Format:** none.

### 2.3 Instant editing: predicted ops, a queue, batch and req

**Problem.** Every edit waits a round trip (`editWait`). Undo is blocked while one is in flight. A key-repeat nudge is throttled to one send per 300 ms rest. A multi-region move is N ops against a 20 per 10 s ration.

**Change.** §1.2: the Rust port of `jamChange` predicts every edit locally, ops queue and coalesce, and the server's `jamSong` rebases. The server gains `req` and `batch`. The Logic key commands (ADR-031) run on predicted state, so Cmd/Ctrl+T on 6 selected regions is one batch and paints in one frame. Undo/redo works through the queue: an undo of a pending op cancels it locally if it hasn't been sent yet.

**Cost.** Medium-high. The port is ~1,500 lines of rules, but the fixtures make it mechanical. The main PR is ~80 lines in `jamChange`'s caller plus room tests.

**Format:** none. New ops only.

### 2.4 Edit while it plays: incremental engine patches

**Problem.** Any edit changes `engKey`, which sends a full `jam.load`. That resets pf-host's FIFO and drops a block: a click on every edit during playback. Others' edits wait during your take (`jam.stale`), and some changes restart Web Audio.

Logic's core workflow is loop the cycle and edit while it plays. Today that glitches.

**Change.** `SongPatch` (§1.3): the engine diffs pieces by id and refills only what changed. A tempo or loop change keeps the stream. During your own take, others' edits still wait (the timeline is locked under a take, rightly) and apply at `TakeDone`.

**Cost.** Medium, in PR B. The test is an offline render of a loop with a move mid-pass: no discontinuity, and the moved piece is heard on the next pass.

**Format:** none.

### 2.5 Big songs open instantly: a peak cache and prefetch

**Problem.** On every open, the page decodes every file in full into memory to draw waveforms (`bufferOf` → `decodeAudioData`, jam-audio.ts:60). That's ~23 MB a stereo minute in RAM, and songs with 30+ takes take seconds to paint. Files download only when you open the song.

**Change.**
- **Peak files.** The engine writes `peaks/<blob>.pk` once per blob: 8-bit min/max at 256-sample and 4096-sample levels, ~0.4% of a 24-bit stereo file. That happens when a take is recorded, an import lands or a download finishes. Blobs are immutable, so it never goes stale. The UI draws from the levels that suit the zoom, on GPUI's GPU path, only for regions in view (today's IntersectionObserver rule).
- **Prefetch.** When a `jamSong` for a song you have opened before adds files, they download in the background, throttled to one at a time and paused during a call's share or a take. Opening it later is instant, and works offline (§2.7).
- **Render only what changed.** The UI diffs regions by id, so a `jamSong` repaints only what changed.

**Cost.** Low-medium.

**Format:** none.

### 2.6 "What's new since you were here"

**Problem.** Friends record asynchronously. The list shows a dot when a song changed (`jamSeen`), and notifications say "Sam added a take" (#630). Inside the song nothing says *what* changed, so you hunt for the new take.

**Change.** At close, the app keeps `seen_json`. On open, it diffs the song against it by id:
- new regions and lanes get a small "new · Sam" tag in their name strip;
- moved or edited ones get a dot;
- deleted ones show once in the status line ("Sam removed 2 takes").

A **"3 changes since Tuesday"** button in the header steps through them: N for next, which jumps the playhead and selects the region. The tags clear when you play over a region or select it.

**Cost.** Low. It's a pure diff in `pf-core` plus VM fields.

**Format:** none (local).

### 2.7 Offline and reconnect

**Problem.** Nothing jam-specific exists. Without the room you can't open a song, so you can't record over it.

**Change.**
- **Songs open from SQLite** with their cached files, read-only for edits, marked "Offline: edits wait for the room".
- **You can record offline**: the take goes to the outbox with its target song and track, and lands when the room comes back. No lock can be taken offline, so it's said: "Recorded offline: it lands as its own take." If its track was taken meanwhile it goes onto a new track, today's fallback.
- **Edits are not queued offline.** Replaying minutes of blind edits over friends' changes is the conflict source we don't need for async friends.
- **On reconnect**, the open song re-opens (`do:'open'`) and the pending ops rebase.

**Cost.** Low, given 2.1 and 2.5.

**Format:** none.

### 2.8 Play together and the click: one scheduler in the engine

**Problem.**
- Click for everyone plays on a Web Audio context, scheduled 200 ms ahead every 50 ms.
- Play for everyone makes pf-host "wait until `at` and play (shortcut: a few ms late from IPC and a block; seeks on if over 20 ms late)".
- "One metronome" takes a set of rules across three places (together.ts, jam-play, pf-host's click).
- None of it is verified by ear across networks.

**Change.**
- **The core maps room time to an engine sample** through the room clock offset and the shm clock map. It sends `Play { at: sample }` / `GroupClick { at, bpm, beats }`, and the engine starts **mid-block at that exact sample**, output latency included.
- **One click generator in the engine**, monitor-only (never the call or a take), driven by either the song grid or the group click. "One metronome" is just one owner.
- **Latecomers** start at `(now − at) mod loop` exactly.
- **The room clock re-syncs** every 2 min during a group play, as today, and the engine is nudged by sample skips of ≤ 1 ms at bar lines, never mid-note.

The messages are unchanged (`click`, `play`), so a group play mixes apps freely.

**Cost.** Low-medium (PR B plus D).

**Format:** none.

### 2.9 Storage the friends can see and manage

**Problem.** The caps are 50 MB a file, 100 MB a person, 200 MB a room and 3.5 GB across the account. People meet them only as refusals at upload time. #644 plans a banner at 80%. Old unused takes (lanes that no comp plays, takes on muted tracks) keep counting, and nothing helps find them.

**Change.**
- **A storage meter in the song header**: "You: 61 of 100 MB · Room: 143 of 200 MB". It's computed client-side by the ported `jamUsed`, which is exact because the song lists sizes. Riffs come from chat.
- **#644's 80% banner**, with **Link Google Drive** for admins.
- **"Free up space"** lists *your* takes that nothing plays (folder lanes outside every comp and pick, clips on tracks muted for 30+ days) with sizes, and deletes the ones you tick. One batch op, asked once.
- **All takes FLAC** (2.2): browser WAV takes were ~2× the size.

**Cost.** Low.

**Format:** none.

### 2.10 Discoverable for friends who don't use a DAW

**Problem.** The Logic layout (ADR-031) is familiar to the owner. Two things are not:
- **Arming is unclear.** The owner didn't know browser strips record (#645), and track Input/R needed a hint (`armHint`).
- **The Jam/Mix switch isn't obvious** (#693).

**Change.**
- **Defaults for a first open:** Inspector closed, bottom panes closed, the tracks area big. Panes remember per user (ADR-031).
- **An empty song** shows three big actions: **Record a part** (arms your first input on a new track, a bar of count-in, go), **Import audio**, **Add an instrument**.
- **Record never needs setup.** With nothing armed it records the first input onto a new track, as today, and the LCD says where: "Recording Guitar → new track".
- **Every control's tooltip carries its key** (Logic's), and `?` opens a one-page key list grouped by task: Play and record, Edit, Takes and comping, View.
- **Mix lives in the bottom pane (X)**: today's separate Jam/Mix mode becomes Logic's "show the mixer", which is what #693 asked for. Re-amp and Dry flips stay in each strip.

**Cost.** Low (PR C).

**Format:** none.

### Considered and not done

| Idea | Why not |
|---|---|
| Live presence or cursors | Friends work async; low value per cost. (#697's drag outlines are built: `views/jam/others.rs`.) |
| A 7-day trash for deleted takes | It costs room storage against tight caps; deletes are already asked and owner-checked. |
| A timecode or chirp for mic takes (#534/#538) | Closed by the owner's supported-setups rule; 2.2 fixes the supported setup. |
| Mono files for mono inputs | FLAC's side channel already makes identical channels nearly free. |
| Resumable room uploads | Needs a chunked ticket on the server; 2.1's retry covers what friends hit (takes are < 50 MB without Drive, and Drive is already resumable). |
| CRDT or offline edit merge | The server is authoritative; ops plus rebase are enough for a handful of people. |

## 3. Build plan: four big PRs, one area each

Plus the small server PR on main (`req` and `batch`). It can merge and deploy any time before PR A's pipelining is switched on. Its deploy waits for an empty voice channel, as usual.

### PR A: Jam core (`pf-core::jam`)

**Scope:**
- the rules port with the TS-generated fixtures;
- `JamState` in the Store: list, open/close, locks, markers, comments, song text, dup/delete;
- predicted ops, the queue, coalescing and rebase;
- undo/redo (`clipEdit`, `editStep`, `remapPart`);
- the SQLite tables;
- the take journal and the outbox (2.1);
- the file cache with LRU and prefetch (2.5, network side);
- offline open and offline takes (2.7);
- the what's-new diff (2.6);
- the storage meter and "Free up space" logic (2.9);
- `JamVm` with the layout model;
- the `AudioEngine` trait's jam commands, against a fake engine.

**Depends on:** the current Store (merged).

**Done when:**
1. The Rust rules match every TS fixture: song or error text, ≥ 2,000 cases across every op.
2. A headless Next client on `wrangler dev` creates a song, imports, edits, comps and undoes. Today's app opens it and sees the same song JSON. The reverse (today's TS rules editing, Next reading) also holds.
3. Killing the core mid-upload and restarting uploads the take without a click.
4. The ported host.test.js jam cases pass.

**Machine:** Windows.

### PR B: Jam engine (`pf-engine` + `pf-audio`)

**Scope:**
- the streaming player with `SongLoad`/`SongPatch`;
- gain, fades and 5 ms comp seams, sample-exact;
- the per-track mix: pan as balance, mono, EQ, racks in Mix;
- the loop seam, the click, count-in, punch with self punch-out;
- multi-strip recording with live FLAC, the WAV crash file and sidecar passes;
- the scheduled start and group click (2.8);
- offline renders: mixdown, stems, region, MIDI with a PfSynth-equivalent written fresh, and rebounce;
- the MP3/WAV encoders from pf-dsp;
- peaks (2.5);
- Measure (2.2);
- the wire types and the client half.

**Depends on:** #947 merged.

**Done when:** pf-host.test.js's jam cases are ported and pass on the null device on both OSes:
- takes placed exactly (0 samples) at 64 and 256, every loop pass, and punch;
- the click on exact beat samples, absent from takes and the call;
- the count-in length exact;
- kill mid-take leaves a readable WAV with all but ≤ 1 s, which the journal recovers;
- 16 strips recording 5 s with none dropped;
- a mid-loop `SongPatch` gives no discontinuity;
- a scheduled start within 1 sample of the asked sample;
- `assert_no_alloc` clean;
- renders bit-identical twice.

**Machines:**
- **Windows** leads the engine code and the WASAPI/ASIO latency reporting.
- **Mac** in parallel takes:
  - CoreAudio latency reporting for placement (device + stream latency + safety offset);
  - Measure on a real interface;
  - AIFF/FLAC import checks;
  - the `pf-engine --render` helper inside the bundle;
  - the Mac half of the kill-mid-take test.

### PR C: Jam room UI (GPUI, ADR-031)

**Scope:**
- the control bar: transport, LCD, tempo, signature, count-in, metronome, pane toggles, transfers chip, storage meter;
- the Inspector;
- the tracks area: headers with Input/R/meter, regions from peaks, take folders, swipe comping, trims and fades, gain, markers, cycle and punch braces, note flags and bands, what's-new tags;
- the bottom panes: the Mixer (the shared strip component, ADR-030) and the region editor; the piano roll is #676 (built: `views/jam/roll/`, maths in pf-core `jam/roll.rs`; an edit is one `clip` op with `ifv`, the version it was made on; an older server ignores `ifv`, so last write wins there);
- the right side: notes and the file browser;
- every Logic key command, with today's parity rows updated where the key changes;
- drag in and out, the pop-out window, and discoverability (2.10).

**Depends on:** A's `JamVm`. It can start on a fake VM the day A's VM types land. It needs B to play.

**Done when:**
- every desktop row of parity.md "The jam room" ticks with a Next test named;
- the 1440×900 and 1920×1080 screenshot set exists per pane (the owner compares it with Logic);
- there's a UI test per key command;
- input-to-paint p95 ≤ 33 ms dragging a region in a 16-track, 128-clip song.

**Machines:** Windows builds it; Mac checks ⌘ keys, VoiceOver and the pop-out window on Mac.

### PR D: Together and the room

**Scope:**
- play for everyone and click for everyone through the engine scheduler;
- one metronome;
- jam voice and song chat;
- scheduled jams;
- Drive: link status, Move N takes, Drive uploads from disk;
- the transfers list UI;
- #644's banner;
- notifications for jam activity;
- the outbox's user-facing states (cap refusals with Save to a file or Link Drive).

**Depends on:** A and B. It runs beside C.

**Done when:**
- the web e2e's "together" checks are ported;
- two Next clients and one Electron app start a group play, each scheduled within 2 ms of the room time by their logs;
- the click is refused during a group play;
- a Drive move works against the fake Google;
- an offline take lands after reconnect, with nothing clicked.

**Machines:** Windows. Mac runs the by-ear check, two machines in voice.

### Order and parallelism

```
main: server PR (req, batch) ─────────────────────────────▶ deploy
PR A (core) ──┬───────────────▶ merge
PR B (engine, after #947) ──┬─▶ merge      (Mac: CoreAudio half in parallel)
              └─ PR C (UI, from A's VM types) ──▶ merge
                 PR D (after A+B) ───────────────▶ merge
```

A and B start together. They agree on the wire types first: B's first commit is just `pf-engine/src/wire/jam.rs`, reviewed before the rest.

## 4. Decisions, and the question still open

**Lead decisions (#958; taste calls delegated to the lead).** They override §2.10 where it differs.
1. **First-open layout:** the Inspector opens by default, as in Logic, and its open/closed state is remembered per user.
2. **Record with nothing armed** goes to a new track, as today: you can't record over a friend's part by accident.

**Still open (owner): money, storage for jam audio.** Today's caps are 100 MB a person and 200 MB a room. They exist because Durable Object storage is 5 GB for the whole free account. Cloudflare R2's free tier would hold 10 GB more with no egress fees, and moving blobs there changes no song format. But R2 needs a payment method on the account, even at $0. Is adding a card acceptable, if usage stays free? If not, Drive stays the way to grow (#644's banner). Until it's answered, nothing uses R2.

Everything else above is decided under the delegated-decisions rule.
