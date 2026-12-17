# Mixer: modern visual design (design only)

Mocks: `.claude/notes/shots/mixer-design/mixer-dark-light.png` (source: `.claude/notes/mocks/mixer-mock.html`, plain HTML/CSS, screenshot with
headless Chrome). Before: `.claude/notes/shots/audit/mixer-before-after.png` (today's Electron mixer left, Next's current window right).
Feel references: Logic's channel strip, UA Console, RME TotalMix, Ableton's session mixer. No one's art is copied; everything uses
today's tokens (`renderer/tokens.css`, mirrored in `apps/desktop/src/palette.rs`). **Keep:** Gate and Protect as the processing
slots, TONE3000 as the amp slot, and the cut effects (reverb, delay, EQ, compressor) stay absent. Where the Mac's mixer builder has
already changed `mixer/strip.rs`, treat sizes below as the target and reuse what exists.

## What is wrong today (Next, audit 2026-12-17)
Flat grey rectangles: the fader has no dB scale or ticks, its cap is a bare grey bar, pan is a flat blue bar with no thumb, lamps are
plain boxes (a lit "Send" is a pale-green slab, "Protect" a beige slab) with no glow, the meter is invisible at rest, nothing says
"clip", no peak-hold line. Today's Electron mixer already had ticks, colour bars and 6 dB numbers; Next lost them.

## Strip anatomy (top to bottom, 112 px wide, 8 px gap, 10 px radius)
| Zone | Size | Spec |
|---|---|---|
| Colour bar | 4 px, full width | strip colour; soft outer glow `0 0 12px colour@55%`. Master: accent → listen gradient |
| Head | 28 px | numbered dot (18 px, strip colour, dark numeral), name (13/600), grip on hover for reordering |
| Source pill | 24 px | `--well`, inset hairline, 11 px muted, truncates |
| Insert slots | 4 × 20 px in a 92 px well | Logic-style: see below |
| Pan row | 34 px | 34 px knob + 46 px readout ("C", "L 20", "R 15") |
| Fader zone | 236 px (`--fh`, 120–440 as today) | dB scale · meter · rail · cap |
| Readouts | 22 px | gain dB (left) and peak-hold dB (right), mono 11/600 |
| Lamps | 2 × 2 grid, 26 px rows | To call (Send), Mute, Hear, Solo |
| Name plate | 26 px | strip colour at 22 % over `--surface`, 40 % hairline |
Master ("To call") is 150 px: stereo meter pair plus the Protect gain-reduction bar, lamps Protect and Mute, the track counts, and a
heavier shadow (`--elev-2`) so it reads as the bus. "My ears" keeps its place beside it.

## Surfaces, shadows, gradients (all from the theme)
- Strip: vertical gradient `--surface` → 92 % of it toward black, `0 0 0 1px --line`, `--hi` top edge, `0 2px 6px rgba(0,0,0,.18)`.
- Wells (slots, meter, readouts): `--well`, inset `0 1px 3px rgba(0,0,0,.35)` and a 1 px `--line` ring.
- Light theme: `--well` goes darker than the strip (not lighter), shadows drop to ~.12 alpha, the fader cap turns white with a darker
  rim, lamp text switches to the `*-text` tokens (≥ 5:1), the `--hi` edge is white at 80 %. Same geometry, no separate layout.

## Meters
- 12 px wide, 3 px radius, 2 px segment gaps drawn as a repeating mask (3 px pitch, so ~77 segments over 232 px). Colour by position,
  not by level: green to −18 dBFS, a short green→amber blend to −6, amber to −1, red above. Unlit segments are `--well`.
- Scale: dBFS −60…+6 mapped with the fader's own `y(db)`; the meter and fader share it so the numbers line up.
- **Peak hold:** a 2 px `--text` line with a faint glow, held 1.5 s, then falling 20 dB/s. The readout under the strip keeps the
  max since reset (click to reset, as today's `button.peak`): amber past −6, red at 0.0.
- **Clip LED:** 8×5 px at the meter's top, off = `--off`, on = `--led-red` plus an 8 px glow; lights at ≥ −0.1 dBFS, stays 1 s after
  the last clip, click to clear sooner.
- **Ballistics** (60 fps, `drawMeters` runs on the window's frame callback): attack is instant (take the new peak when higher);
  release is exponential at 24 dB/s on the bar, so a quiet voice looks alive but not twitchy. Peak hold as above. Stereo bus meters
  draw L and R. The mock shows RMS-less peak meters on purpose (RMS stays a readout option).
- GPUI: draw with `canvas()` (one quad per lit run, not per segment: unlit well is a plain div with the segment mask as a repeating
  gradient background; lit part is a clipped child using one vertical `linear_gradient` stack green→amber→red sized to the full meter
  height, clipped to the bar height by `overflow_hidden`). Never allocate per frame.

## Fader
- Rail: 6 px wide, 3 px radius, `--well` with inset ring. Travel +6 … −∞ (−60 shown as −∞), 0 dB brighter tick.
- Scale: numbers left of the meter in 10 px mono, `+6, 0, −6, −12, −24, −36, −48, −∞`, 5 px tick each, 0 dB tick 9 px in `--text`.
  Drop labels within 12 px of a kept one as `fitFaders` does today. Minor ticks every 3 dB (2 px, `--line-2`).
- **Cap with depth:** 34×22 px, 5 px radius, vertical gradient #e9ebee → #9aa0a8, 1 px dark rim, `0 4px 8px rgba(0,0,0,.45)` drop
  shadow, an inner top highlight, a 2 px dark centre line (the reading line, which must sit on the tick) and a finger-grip texture strip
  above it (1 px lines every 3 px at 18 % black). Dragging: shadow grows to `0 6px 12px`, cap 2 % brighter; double-click resets
  to 0 dB; Shift = fine (0.1 dB), wheel = 0.5 dB, Alt+click resets.
- Hit target is the whole 34 px column, not just the cap.

## Pan and gain: knobs vs sliders
- **Pan = knob** (34 px): radial gradient face, 1 px ring, drop shadow, an 10 px indicator line. A 270° arc around it fills from centre
  toward the side, accent colour; readout beside it. Vertical drag (and wheel, arrows 1 %), double-click centres. A mono source with
  centre pan looks "empty": that is correct, the arc only draws when off-centre.
- **Gain/trim = stays a slot + popover** (as today); inside the popover use the horizontal slider with a 14 px thumb, an accent fill
  and a ±24 dB scale. Knobs for things that are set and forgotten (pan, trim); the fader for the thing you ride.
- **Slider component (shared, also fixes the person popover):** 4 px well, accent fill, 14 px round thumb with `--elev-1`, 2 px focus ring.

## Lamps and buttons
26 px rows, 6 px radius, 11/700 caps with +0.2 px tracking. Off: raised gradient (`#3a3c42`→`#2f3136`, `--line` ring, `--hi`). On: the
lamp colour at 34 % → 20 % over the strip, a 1 px ring at 60 %, `0 0 12px colour@40 %` glow, text from the `*-text` token.
| Lamp | Colour token | Text token |
|---|---|---|
| To call (Send) | `--led-green` | `--led-green-text` |
| Mute | `--led-amber` | `--led-amber-text` |
| Hear (Listen) | `--led-listen` | `--led-listen-text` |
| Solo | `--accent` | `--accent-text` |
| Protect | `--led-green` | `--led-green-text` |
Pressed state: translateY 1 px and glow at half. Disabled: 45 % opacity (`--disabled`). Keep today's `aria-pressed` equivalent (`Role::Button` + toggled)
and the labels the UIA tests read ("Input 1 send to call", "Input 1 mute", "Input 1 hear", "Input 1 solo").

## Insert slots (Logic style)
A recessed well; each slot is a 20 px pill: 6 px status dot (green + glow when on, grey when bypassed), name, ellipsis. Click toggles
bypass on the dot, click the name opens the plug-in/settings popover, right-click: Bypass / Replace / Remove, drag handle on hover to
reorder. Empty slot: dashed outline "+" that opens the add list (Gate, Protect, TONE3000, installed VST3 effects; the built-in reverb,
delay, EQ and compressor stay cut). Slots are fixed-height so faders line up across strips.

## Colour bar and strip identity
Strip colour comes from the existing palette (`NAME_COLORS`), used in four places only: the bar, the number dot, the name plate tint and the
fader's lit track. Never as large fills. Master = accent→listen gradient.

## Animation and reduced motion
- Only meters, peak hold, clip LED and lamp glow animate; hover/press transitions are 120 ms opacity/colour (no layout).
- One frame callback per mixer window, 60 fps while visible, 0 while hidden or minimized. Meter state is plain `f32`s updated from the
  engine's level snapshot; `cx.notify()` only on strips whose drawn pixels changed.
- Reduced motion (Windows `SPI_GETCLIENTAREAANIMATION`, macOS `accessibilityDisplayShouldReduceMotion`): meters stay live (they are data) but
  release is instant-to-8 dB/s step at 15 fps, glows and press movement off, no cap shadow growth.

## Keyboard focus
Tab order per strip: source, slots, pan, fader, Send, Mute, Hear, Solo. Focus ring = 2 px `--focus` outside the control (on the cap for the
fader, the knob rim for pan), never clipped by the strip's `overflow_hidden` (draw it on a parent layer). Fader: ↑↓ 0.5 dB, PgUp/PgDn 3 dB, Home =
0 dB, End = −∞; knob: ←→ 1 %, Home centres; lamps: Space. Each exposes a Slider/ProgressBar role with `valuetext` in dB, as the UIA names
above already do.

## Build order for the Mac builder
1. Shared tokens + `lamp()`, `slot()`, `knob()`, `fader_cap()` helpers in `widgets/` (so the jam room can reuse the lamp and slider).
2. Meter canvas + ballistics + clip + peak hold. 3. Fader scale/cap. 4. Strip surface, name plate, master. 5. Light-theme pass. 6. Reduced motion.
Acceptance: screenshot at 640×440 (the minimum), 900×600 and a 4-strip lane, dark and light, matches the mock's proportions; UIA names unchanged.
