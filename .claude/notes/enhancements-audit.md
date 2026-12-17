# Enhancements audit (2026-12-16)

Asked by the owner: "Make sure you've looked through enhancements too that's been asked to make sure we didn't lose anything or forget to build." Method: every open non-`rewrite` issue, enhancement issues closed in the last 30 days, the owner's decisions on #869/#959/#991, the MASTER CHECKLIST in `lean-and-mixer-ui.md`, and CHANGELOG 0.5.7 to 0.12.1, each checked against `.claude/notes/parity.md` and the code on `origin/rewrite`. Related rows are grouped, so a row is one ask or a bundle of them.

**Counts (rows):** in Next 25, planned 21, missing (issue filed) 14, cut by owner 5, on hold 2, parked after-rewrite 17, n/a 6.

**New `rewrite` issues filed:**
- #1133 jam together and the room: play/click for everyone, jam voice, song chat, scheduled jams, notes, notifications
- #1134 jam Mix mode, instrument tracks and MIDI, backing track, pop-out
- #1135 mixer rows #957 doesn't name: free effects installer, Strong noise suppression, DAW hookup, Add app
- #1136 small leftovers: sign-in hint, Windows uninstall removes autostart

Comments linking the new issues were added on #267, #630, #708, #478, #479, #514, #693.

**Caveats:** "in Next" means built on `origin/rewrite` or a ticked parity row; "planned" means an open `rewrite` issue or a parity row under an open area issue (#957, #997, #998, #999, #1003, #1007). parity.md's tick state lags the code, so I trusted code greps where they disagreed. Not all 137 closed enhancements are one row each: UI polish batches (#291-#310) are Electron look work with no Next counterpart. Nothing was run; this is a read of issues, notes and code.

| Source | Ask (plain words) | Status | Where |
|---|---|---|---|
| #1112 | Leftovers from the first Windows build polish (meters at -inf in a call, jam focus accessibility node, UIA SetValue) | planned | #1112 itself is a Next issue but lacks the `rewrite` label; add it |
| #1078 | Jam room limits left by the jam sound work (peaks for old cache files, whole files in memory, transfer timeouts) | planned | #1078 itself (Next issue, no `rewrite` label) |
| #869 | Rewrite plan: lift and shift, Logic-style 15 insert slots, Logic-like jam room, phones keep the web app | planned | #957, #958, #1003, parity.md |
| #869 | Owner: jam room is the centerpiece, improve freely, keep today's song format | in Next | #958, #1000, #1028 (jam core, UI, recording) |
| #869 | Owner: engine is its own process (pf-engine) | in Next | crates/pf-engine, #979 |
| #869 | Owner: no NAM inside the app, TONE3000 handles it | in Next | crates/pf-plugins (TONE3000 VST3 hosted), parity row 174 |
| #869 | Owner: our own libwebrtc build, no H.264/FFmpeg | planned | #983 |
| #869 | Owner: own ASIO bindings | in Next | #933 / PR #1008 |
| #869 | Owner: Clip that / the clip buffer is cut | cut by owner | no issue; parity rows 53-57 struck through. Check Next has no leftover clip hooks (`call.rs` Taps may be shared with the engine, I did not confirm) |
| #869 | Owner: built-in Reverb, Delay, EQ, Compressor are cut (Gate, Protect stay) | cut by owner | #993. NOTE: #869 says the slot opens "unavailable, named, bypassed, never silently removed"; #993 says "drop on import with a note". They disagree |
| #869 | Linux desktop app dropped | cut by owner | #236 closed; parity row 507 |
| #869 | Web OAuth TONE3000 picker removed | cut by owner | parity row 174: the app hosts the official VST3 |
| #959 | Hands-on batch: VoiceOver/Narrator, IME, trackpad, Quad Cortex, ASIO, TONE3000 in engine, plug-in editors, Mac install, capture, jam UI | planned | #959 (checks, not features) |
| #991 | Board: owners per area; no CI for rewrite PRs | planned | #991 (process). No area on the board owns "jam together", "jam Mix/MIDI", or the mixer extras: filed below |
| #763, #235 | Windows and Mac hands-on checks of today's app (MIDI auto-bounce with a real VST3, aux mic 5+ min drift, Dock recents) | on hold | read only: checks on Electron; the Next versions live in #959 |
| #231 | Folder layout + TypeScript migration | n/a | done in 0.12 (Phase 2); obsolete |
| #877 | Release failed | n/a | not an ask |
| #509 | YouTube embeds in the app, SponsorBlock, ad blocking | on hold | parked by the owner; not planned |
| #868 | Phones/web: basic recording in the jam room | after-rewrite | parity.md "Parked" |
| #867 | Jam room opens in its own window by default | after-rewrite | parity.md "Parked" |
| #866 | Output device not only on the mixer's Friends tab | after-rewrite | parity.md "Parked" |
| #836 | Jam notes pinned to a track at a point in its waveform | after-rewrite | parity.md "Parked" |
| #785, #772, #720 | Mobile web audit, UI audit, remove redundant UI | after-rewrite | parity.md "Parked" |
| #697 | Expressive drag part 2 (regions, shared outlines, phones) | after-rewrite | parity.md "Parked"; jam-next.md says keep as a later issue |
| #676 | Piano-roll MIDI editor | after-rewrite | parity.md "Parked" (display + bounce is in #1134) |
| #672 | Track groups like Logic | after-rewrite | parity.md "Parked" |
| #667 | Right-click: rename a channel, disconnect from voice, duplicate a track | after-rewrite | parity.md "Parked" |
| #644 | Offer Google Drive when server space runs low | after-rewrite | parity.md "Parked" |
| #637, #631, #629 | Jam events as chat lines; nested song chat; Song settings menu | after-rewrite | parity.md "Parked" |
| #625 | One DM inbox across rooms | after-rewrite | parity.md "Parked" |
| #623, #622, #621 | Stickers; room picture; room display name | after-rewrite | parity.md "Parked" |
| #587 | Accessibility audit 2 | after-rewrite | parity.md "Parked" |
| #545-#550, #495 | Network 6-11 and invites by identity (invite links, /invite, inbox, access settings, presence merge) | after-rewrite | parity.md "Parked" |
| #484 | Room switching with no connect screen, stay in voice | after-rewrite | parity.md "Parked" |
| #476 | Dry takes stay in the recorder's cache | after-rewrite | parity.md "Parked" |
| #744, #743, #742 | Unread like Discord; statuses and custom status; Blurple scheme | in Next | parity rows ticked (chat, people); `palette.rs` has Blurple; #998 |
| #723, #660, #624, #533, #461 | Rich composer, hover bar, cleaner box, up-arrow recall, instant pending message | in Next | parity rows 303, 308, 312, 319 (ticked/in #998) |
| #721, #726, #718, #684, #683, #734, #663, #712 | Magic words, baby talk, chocolate milk, admin command banner, /nick | in Next | `views/effects.rs`, crates/pf-proto, pf-relay; parity rows 345-346, 362 |
| #709, #535, #286, #264 | Any GIF link, picture viewer, shared videos, link previews | in Next | parity rows 328-336 |
| #707, #694, #607, #603, #613, #248 | Server access page, Discord-first sign-in, private official server | planned | #997 (settings), #1113 (join card) |
| #708 | Jam notes on parts of a song | missing -> filed | #1133 |
| #630 | Jam and song chat notifications | missing -> filed | #1133 |
| #267 | Scheduled jams with RSVP and reminder | missing -> filed | #1133 |
| #287, #658 | Click for everyone, play for everyone, one metronome, room clock | missing -> filed | #1133 |
| #479, #478, #474, #477, #513, #514, #480, #693 | Jam Mix mode: rack per track, Console, dry/wet flip, re-amp, rebounce | missing -> filed | #1134 (dry copy at record time is #1121) |
| MASTER CHECKLIST | MIDI in the jam room, bounce plug-in instruments, .mid import | missing -> filed | #1134 (piano roll itself is #676, after-rewrite) |
| MASTER CHECKLIST | Backing track on the Song strip | missing -> filed | #1135 / #1134 (jam side) |
| #616, #719, #669, #645, #639 | Track Input chip, R arms, input meter, DRY chip | in Next | #1028, #1102 (done); dry copy rest #1121 |
| #745, #643, #583, #534, #515, #512 | Track height, transfer visuals, take folders, track EQ, dry take model | in Next | #1000, #1021-#1023, #961; timecode (#534) was never on main and jam-next.md closes it |
| #627, #691, #654, #658, #659 | Settings like Discord's, themes and accent, bell and pause, right-click menus | planned | #997, #998; menus `widgets/menu.rs` |
| #710 | In-game overlay | in Next | `views/overlay.rs`; #999 for the rest |
| #633, #648, #649, #650 | Phone tabs, bottom sheets, phone mixer cards | planned | #1003, #1124 |
| #642, #290 | Central file storage (R2), keep shared files in Drive | planned | parity rows 337-338; R2 owner question on #958 |
| #628 | Mac Dock setting warning | planned | #997 (parity rows 489 area); not named in an issue |
| #609, #610, #607 | Idle badge, Offline section, Discord sign-in page | in Next | parity rows 350, 361 ticked; #1113 |
| #494, #493, #541-#544, #551 | Network 1-5: identity, rooms live in background, lite join | in Next | pf-core accounts (#950), rooms; parity rows 351, 474 |
| #481 | Simple EQ on browser strips | planned | parity row 132 under #957 |
| #445, #384, #475 | pf-host FLAC straight to disk, take cap, dry file beside takes | in Next | pf-core::jam (#961), #1101, #1102 |
| #454, #252 | Mac Developer ID, signed update feed | in Next | Velopack updater #888, #960, parity rows 499-504 |
| #289, #288, #284, #283, #282, #281, #280, #279, #278, #277, #276, #275, #274, #273, #272, #271, #270, #269, #268, #266, #265 | Light theme, room emoji, topics, search filters, polls, drafts, saved messages, forwards, links, mark unread, chat keys, unread dots, mentions inbox, share pop-out, watch card, sounds, quality bars, emoji picker, ring, status, edit after restart | planned | parity rows ticked or #997/#998/#1011; room emoji and saved messages partly (`views/saved.rs`) |
| #297-#310, #291-#295 | UI polish batch (call states, tokens, motion, phone sheets) | n/a | look work on Electron; Next has its own design (#772 parked) |
| #6 | Voice jitter buffer 40 ms vs 20 ms | in Next | parity rows 36, `pf-rtc` jitter work |
| #236 | Drop Linux desktop | cut by owner | parity row 507 |
| Lean notes | No auto bitrate, fixed bitrate per track | in Next | parity row 39; `fixed_bitrate` in pf-rtc |
| Lean notes | No drift between voice and guitar; aux device resampling | planned | parity row 197 (aux), `pf-audio-io` policy; no specific drift issue: watch in #934/#979 |
| Lean notes | Accounts: optional login, settings sync | in Next | #950 |
| Lean notes | Open into last room, rail + | planned | #1113, #997 |
| Lean notes | Mixer pop-out window, Logic-like strips | planned | #957 |
| Lean notes | DAW into the app via virtual cables; DAW hookup (signal check, loopback) | missing -> filed | #1135 |
| Lean notes | Auto peak (Protect), trim, input gain | in Next | #969, #992 (Protect, gate, soft clip), parity rows 103, 108 |
| Lean notes | Audio buses (group and effect buses, jam song buses) | n/a | not built on main (design only, `buses-plan.md`); nothing to lose |
| Lean notes | "Ping Floyd Send/Return" VST3, MIDI clock out | n/a | PROPOSED only on main, never built |
| Lean notes | Optional jam channels | n/a | design only on main |
| Lean notes | Takes / comping like Logic, loop recording | in Next | #1000, #1028 |
| Lean notes | Jam export, MP3, drag and drop in/out | planned | #1007, #970 |
| Lean notes | Tray (X to tray) | planned | #997, #1082 |
| Lean notes | Fork ideas: second input device, per-strip latency, guitar on its own track | in Next | pf-audio-io policy (aux), instrument bus #979 |
| Lean notes | Free third-party tools: permissive licences only | in Next | cargo-deny; #983 |
| Lean notes | Install free effects (Get free effects) | missing -> filed | #1135 |
| CHANGELOG | Strong noise suppression (RNNoise) per mic strip | missing -> filed | #1135 |
| CHANGELOG | Add app (Windows 11) strip | missing -> filed | #1135 |
| CHANGELOG | Pop out the song; read-only songs on the web | missing -> filed | #1134 |
| CHANGELOG | Bluetooth hint on Record | missing -> filed | #1134 |
| CHANGELOG | One-time sign-in hint; uninstall removes autostart | missing -> filed | #1136 |
| CHANGELOG | Soundboard, riffs, scheduled-jam reminder chat notice | planned | soundboard in `views/sounds.rs`; reminder in #1133 |
| CHANGELOG | Mac menu bar / Dock switches, start with computer | in Next | `autostart.rs`, `platform/mac.rs`, `views/tray.rs`; #1082 for the tray |
| CHANGELOG | Check for updates button, What's new, Restart to update | in Next | `update.rs`, `update/velopack.rs`, #960 |
| CHANGELOG | Delete room (Danger zone), admin commands, bans | planned | #997 |
| CHANGELOG | Phone mixer cards, Jams tab, bottom sheets | planned | #1003, #1124 |
| CHANGELOG | Chat files, riffs, GIF picker, call dock, ring, quality bars | in Next | #1011, #998 (closed or ticked) |
