# UI regression audit: Next (rewrite `642fa285`) vs today's app

Method: today = the 332 web-e2e screenshots of CI run 49953767254 (a Linux Chrome, so its font is DejaVu Sans: family can't be compared 1:1, sizes and
weights can) plus `renderer/tokens.css` / `fader.css`. Next = a debug build, two muted copies (`--mute-audio --profile a|b`, own APPDATA, local
`wrangler dev` on 127.0.0.1:8900), driven by UI Automation, dark theme, Windows at 150 % scale (screenshots are ~1.5× today's pixels).
Side-by-sides: `.claude/notes/shots/audit/*-before-after.png` (left today, right Next). Not covered (no way to reach it in this session): the soundboard (no UI
yet), reactions/replies rendering beyond the hover bar, hover/focus/pressed/disabled for every control, light theme live. Those are listed as gaps, not "ok".

| Screen | Today | Next | Verdict | Fix / issue |
|---|---|---|---|---|
| Fonts (all) | system UI stack, 15 px base, 13 px meta, 11 px labels | system UI (Segoe UI), same hierarchy: 15 px text, 12 px meta, uppercase 11 px section labels | OK; weights and line height match by eye. Family not comparable (today's shots are Linux) | none |
| Channel header icons | Lucide pin, @, bookmark, bell, search | pin ok; **@ was the letter, the bell a yellow 🔔/🔕 emoji, Saved a red 🔖 emoji**; search missing | **regression, small** | **fixed** (Lucide `at-sign`, `bell`/`bell-off`, `bookmark`) |
| Search in header | search icon + box | absent | gap | issue A |
| Dialog × (share, pins, DM, saved, shortcuts…) | Lucide x, 24 px target | a text "×" glyph, 12–14 px | **regression, small** | **fixed** (Lucide `x`); mixer strip's and jam export's × left to their owners |
| Chat messages | avatar 40 px, bold name, time, body 15 px, code pill | same layout, name/time/body sizes match, code and mention pills ok, link colour ok | OK | none |
| Message hover bar | 👍 🎸 …, react, reply, forward, ⋯ in a floating pill | 👍 ❤️ 😂, +, reply, edit (pencil), ⋯ in a pill | OK (emoji are reactions, not icons) | none |
| Composer | `Aa`, emoji, **GIF**, **paperclip** | `Aa`, emoji only; no GIF/attach | gap | issue A |
| Reactions / replies | pills with count, reply strip | not reachable in this run | not checked | |
| Sidebar + rail | rail letters, hash icons, speaker icons, JAMS flask | same, flask is still a glyph-like Lucide; room header icons differ (link, gear, logout vs calendar, user-plus, logout) | OK | none |
| Call view + dock | tiles with green speaking ring, dock: mic, deafen, camera, share, **soundboard**, **mixer**, leave | tiles tinted, no avatar status dot, dock: mic, deafen, share, camera, leave; Mixer sits in the sidebar status; no soundboard or click/clip buttons | gap + medium | issue A |
| Share dialog | 3 selects + checkbox | richer (thumbnails, segmented res/fps, switch); tiny × | improvement | × fixed |
| Person card | band, avatar, actions row, delay graph | band, avatar, tags, Message + ⋯, delay graph, voice row; **volume is a flat blue block with no thumb** | **regression, medium** | issue B (slider) |
| User settings | centred page, uppercase section labels, × top right | full-window page, mixed-case group labels, a full-width blue **"Close settings"** bar at the bottom, no × | **regression, medium** | issue B |
| Room settings | page with sections | same page family as user settings | same as above | issue B |
| Quick switcher | rounded palette, hash/volume icons, shadow | square panel, plain "general — Text channel" text, no icons, no voice channels or people | **regression, medium** | issue B |
| Mixer window | cards with colour bars, dB ticks, 6 dB scale, lamps with tint, meters with clip LED, pan dial | flat grey cards, no scale or ticks, grey bar cap, blue-bar pan, flat lit lamps, no meter colours at rest | **regression, large** | design + issue C (Mixer: modern visual redesign) |
| Jam room | LCD bar, icon transport, per-track coloured regions, M/S/R, ruler, loop brace | text-button bar wrapping to three lines, single purple, plain ruler, members panel eats width | **regression, large** | design + issue D (Jam room polish) |
| Menus / popovers | rounded, shadowed (`--elev-2`), icons | not exhaustively checked; the ⋯ and bell dialogs use the same overlay | partial | |
| Controls: buttons | 6 px radius, 32/40 px heights | 4 px radius text buttons, slightly flatter | minor | in issue B |
| Controls: switches | pill with white knob | share dialog switch ok | OK | |
| Controls: inputs | 10×12 padding, `--input` | same look; placeholder contrast ok | OK | |
| Focus ring | 2 px `--focus` | rings on rail/lists visible (accent outline on channel rows), composer has none | partial | issue B |
| Contrast | tokens | tokens reused from palette.rs | OK | |

## Fixed in this PR
- Header Mentions/Notifications/Saved: Lucide icons (`apps/desktop/assets/icons/{at-sign,bell,bookmark,search}.svg` added, `search` ready for the header search).
- Dialog/popover × → Lucide `x` in views `overlay`, `chat`, `dms`, `saved`, `share`, `shortcuts`.

## Filed (rewrite issues; screenshots under `.claude/notes/shots/audit/`)
#1144 = A, #1145 = B, #1146 = C, #1147 = D: A "UI parity: missing controls vs today" (search, GIF + attach, soundboard + dock buttons), B "UI parity: sliders,
settings pages, quick switcher, buttons" (slider thumb, × / Close settings, uppercase labels, switcher icons and radius, 6 px button radius, composer focus ring), C "Mixer: modern
visual redesign" (`mixer-design.md`), D "Jam room: Logic-like visual polish" (`jam-design.md`).
