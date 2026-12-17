# Jam room: Logic-like visual polish (design only)

Mocks: `.claude/notes/shots/jam-design/jam-dark-light.png` (source `.claude/notes/mocks/jam-mock.html`). Before:
`.claude/notes/shots/audit/jam-before-after.png` (today's Electron jam room left, Next's `.claude/notes/shots/jam-timeline/2-song-with-takes.png` right).
Do **not** touch `views/jam/` until the issue is picked up; this is the spec. Palette and tokens: same as the mixer design.

## Problems in Next today
The transport is 17 plain text buttons wrapping onto three lines (Songs, New song, Play, Record, Click, Count-in off, Punch, R Voice, Tempo − +,
Meter − +, Cycle, Catch, Snap, Fit, undo/redo, Import…, Export…); the position/tempo/meter readout is a thin text run; every track and region
is the same purple (today's app gave each track its own colour); track headers use 17 px M/S/R squares with a blue bar slider; the ruler is
cramped; the member list takes 330 px beside the timeline.

## Control bar: one row, 54 px
Left to right, grouped in dark wells (`--well`, 9 px radius, 3 px padding, 2 px gap):
1. **Transport** (34×30 icon buttons, Lucide): go-to-start (`skip-back`), Play (`play`; lit green with glow while playing, becomes `pause`/`square`),
   Record (`circle`, red glyph; lit red with glow when armed/recording), Cycle (`repeat`, lit accent when on).
2. **Click group**: Click (`triangle`-metronome: Lucide has no metronome, use `audio-lines` or the custom 1-path glyph in the mock),
   Count-in (`timer`, a small numeral badge "1/2/4" when on), Punch (`arrow-right-to-line` pair, lit when on).
3. **LCD display** (42 px tall, ~330 px, centre): four fields separated by hairlines: **Bar·Beat** `7.3.2`, **Time** `0:16.3`, **BPM** `96`, **Meter** `4/4`,
   20 px mono semibold `#dff3ff` (`--lcd-text`) on a dark teal gradient well (inset shadow), 9 px caps labels beneath. Fields are click-to-type and
   drag-to-scrub (BPM/meter: drag vertically, double-click types), replacing the Tempo − + / Meter − + clusters. In the light theme the LCD stays dark (it is
   a display, like the mixer's meter wells) so it keeps contrast.
4. **Right**: undo/redo group, a segmented **Catch | Snap 1/4** control (Snap value is a dropdown on click), then Fit / Import / Export as icon buttons
   with tooltips (`maximize-2`, `download`, `upload`).
5. Songs and New song move to the room's sidebar (the song list is already there); "R Voice" arming moves to the track header's R. Nothing wraps:
   below 1000 px hide the segmented labels to icons, below 800 px collapse the right group into a ⋯ menu. The bar never exceeds one row.
Lit state recipe is the mixer's lamp: colour 34→20 % gradient, 1 px ring, 12 px glow, text from the `*-text` token.

## Track headers (210 px, 76 px tall)
A 5 px left bar in the track colour; name 13/600 and owner (11 muted, right-aligned); row two: M, S, R 24×22 lamps (Mute amber, Solo accent, Record
red with glow) and a 4 px level slider with a 12 px round thumb, filled in the track colour. Gain/pan/MIDI sound pickers sit behind the header's ⋯
menu, not inline. Selected track: `--raised` background and a 2 px colour edge. Drag grip on hover for reordering.

## Regions: colour per track, gradient waveform, name tab
Track colour from `NAME_COLORS` (7 distinct, no two adjacent the same). Region = 6 px radius; fill a vertical gradient (colour 70 % → 42 % toward
black in dark; 55 % → 70 % toward white in light); 1 px rim at 85 %; 17 px **name tab** across the top in the full colour with dark 11/700 text
(`Guitar · 3 takes` shows the take count), waveform drawn mirrored in two passes (a dark 2 px stroke and a 1 px light highlight offset up by .5 px),
never the same colour as the fill. Muted track: regions at 40 % saturation. Selected region: 2 px `--text` ring. Fade handles appear on hover only.
Take folder lanes keep the existing layout, tinted with the parent's colour.

## Ruler and playhead
Ruler 34 px on `--surface`, bar numbers 11 px mono `--text-2` at each bar line with 4 minor ticks (beats, 2 px), seconds underneath only when zoomed in.
Cycle range is a 8 px amber strip at the top edge of the ruler (drag ends to resize); punch range likewise in red below it. **Playhead**: 1 px `#ff6b81`
line with a 6 px glow and a 12×9 px downward-pointing head sitting on the ruler; it must stay 1 device pixel crisp at 150 % DPI. Lane background shows
bar lines at `--line`, every 4th bar at `--line-2`.

## Hide the member list in the jam room
Entering the jam room hides the right-hand members panel (`GUESTS — N`) and gives its 330 px to the timeline; a small avatar stack (max 5, then +N)
at the right end of the control bar shows who is here and opens the list as a popover. Leaving the jam room restores the panel. The sidebar stays
(channels + song list) but may auto-collapse to its 72 px rail when the window is narrower than 1100 px.

## Light theme
`--bg3` timeline area, `--surface` headers and ruler, regions use the lighter gradient above (mock bottom half), lamps use the light raised gradient, the LCD
and its text stay dark/`#dff3ff`. Contrast: name tab text is always `#0d0e10` on a tab colour ≥ 4.5:1 (check each of the 7 colours; darken the tab 8 % if not).

## Build order and acceptance
1. Control bar (icons + LCD) in one row at 1200 px and 800 px. 2. Track header. 3. Region colour/gradient/name tab. 4. Ruler/playhead. 5. Member list hide.
6. Light pass. Acceptance: no wrap from 800 px up, screenshots at 1440×900 and 1200×760, dark and light, next to the mock; existing UIA names and keyboard
shortcuts unchanged.
