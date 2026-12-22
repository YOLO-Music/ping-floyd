<script>
  // The open song as the desktop app draws it, to look at and listen to (today's web app): a bar ruler with the loop
  // brace, markers and note flags, a lane per track with its takes and their waveforms, and the playhead. Names and text
  // come from other people: always set as text.
  import { untrack, tick } from 'svelte';
  import { rec, arm } from './record.svelte.js';
  import { core } from './core.svelte.js';
  import { player, seek, setLoop, toggleLoop, toggleSolo, piecesOf, peaksOf } from './jam-play.svelte.js';
  import { ui } from './page.svelte.js';
  import { dbText } from './db.js';
  import Sheet from './ui/Sheet.svelte';
  import NoteCard from './NoteCard.svelte';
  import Roll from './Roll.svelte';
  import { songNotes, drawn, barOf, showSide } from './jam-notes.svelte.js';
  import { colorOf } from './pkg/pf_wasm.js';
  import { onColor } from './appearance.js';
  import { longpress } from './longpress.js';
  import Icon from './Icon.svelte';

  let { song, zoom } = $props();
  const RATE = 48000;
  const PPQ = 480; // a MIDI region's ticks per beat
  const COLORS = ['#ff7b7b', '#ff9f43', '#f5c542', '#a3e635', '#4ade80', '#2dd4bf', '#38bdf8', '#7fa7ff', '#b69bff', '#d68cff', '#ff7eb6', '#c7ccd4'];
  const time = (s) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;

  const beats = $derived(song.beats || 4);
  const beat = $derived(60 / (song.bpm || 120)); // seconds
  const bar = $derived(beat * beats);
  const colorOfTrack = (t, i) => COLORS[t.color] ?? COLORS[i % COLORS.length];

  let scroller = $state();
  let room = $state(600); // the lanes' width on screen
  const bars = $derived(Math.max(8, Math.ceil(Math.max(player.len, player.loop?.[1] ?? 0) / bar) + 1));
  const pps = $derived((Math.max(room, 200) / (bars * bar)) * zoom); // pixels per second: the whole song fits at zoom 1
  const width = $derived(bars * bar * pps);
  const step = $derived(Math.max(1, Math.ceil(28 / (bar * pps)))); // bars between numbers
  const head = $derived(ui.phone ? 160 : 200); // R, M and S at 44 px

  const watch = (node) => {
    const seen = new ResizeObserver(() => (room = node.clientWidth - head));
    seen.observe(node);
    return () => seen.disconnect();
  };

  // the playhead is followed while it plays, unless you scrolled it away yourself
  let was = 0;
  $effect(() => {
    const x = player.pos * pps;
    untrack(() => {
      const s = scroller;
      if (!s || !player.playing) return void (was = x);
      const seen = (at) => at >= s.scrollLeft && at <= s.scrollLeft + room;
      if (!seen(x) && seen(was)) s.scrollLeft = Math.max(0, x - 20);
      was = x;
    });
  });

  const atX = (e) => Math.max(0, (e.clientX - e.currentTarget.getBoundingClientRect().left) / pps);
  const place = $derived({ bar: Math.floor(player.pos / bar + 1e-6) + 1, beat: Math.floor((player.pos % bar) / beat + 1e-6) + 1 });
  function keys(e) {
    const by = e.shiftKey ? bar : beat;
    if (e.key === 'ArrowRight') seek((Math.round(player.pos / by) + 1) * by);
    else if (e.key === 'ArrowLeft') seek((Math.ceil(player.pos / by - 1e-6) - 1) * by);
    else if (e.key === 'Home') seek(0);
    else return;
    e.preventDefault();
  }

  // the loop brace: drag it to move, an end to resize, draw a new one; a click on it turns Loop on and off. Whole bars.
  let drag = null;
  const barAt = (e) => (e.clientX - e.currentTarget.getBoundingClientRect().left) / pps / bar;
  function down(e) {
    const x = barAt(e);
    const [a, b] = player.loop ? player.loop.map((s) => s / bar) : [-9, -9];
    const near = 12 / (pps * bar);
    const kind = Math.abs(x - a) < near ? 'from' : Math.abs(x - b) < near ? 'to' : x > a && x < b ? 'move' : 'new';
    drag = { kind, x, a, b, moved: false };
    e.currentTarget.setPointerCapture(e.pointerId);
  }
  function move(e) {
    if (!drag) return;
    const x = barAt(e);
    if (!drag.moved && Math.abs(x - drag.x) * pps * bar < 6) return;
    drag.moved = true;
    let [a, b] = [drag.a, drag.b];
    if (drag.kind === 'from') a = Math.min(Math.round(x), b - 1);
    else if (drag.kind === 'to') b = Math.max(Math.round(x), a + 1);
    else if (drag.kind === 'move') {
      const by = Math.max(Math.round(x - drag.x), -a);
      (a += by), (b += by);
    } else [a, b] = [Math.floor(Math.min(x, drag.x)), Math.max(Math.floor(Math.min(x, drag.x)) + 1, Math.ceil(Math.max(x, drag.x)))];
    setLoop(Math.max(0, a) * bar, Math.min(bars, b) * bar);
  }
  function up() {
    if (drag && !drag.moved && drag.kind !== 'new') toggleLoop();
    drag = null;
  }

  // notes: one on a track or a region is a pin with its writer's face in that lane; the others are flags on the ruler
  const notes = $derived(songNotes(song));
  const shownNotes = $derived(notes.filter((n) => drawn(song, n)));
  const flags = $derived(shownNotes.filter((n) => n.lane === null && !n.done).map((n) => ({ id: n.id, text: n.text, by: n.by, at: n.from / RATE, len: (n.len ?? 0) / RATE })));
  const PIN = 44; // a pin's target; pins closer than this in a lane are one, with a count
  const pins = $derived(
    song.tracks.map((t, i) => {
      const groups = [];
      for (const n of shownNotes.filter((n) => n.lane === i).sort((a, b) => a.from - b.from)) {
        const x = (n.from / RATE) * pps;
        const g = groups.at(-1);
        if (g && x - g.x < PIN) g.of.push(n);
        else groups.push({ x, of: [n] });
      }
      return groups;
    })
  );
  const bandsOf = (i) => shownNotes.filter((n) => n.lane === i && n.len > 0 && !n.done);
  const faceOf = (n) => colorOf(n.by);
  const ringOf = (of) => (of.every((n) => n.done) ? 'var(--muted)' : (COLORS[of[0].color] ?? faceOf(of[0])));
  const pinLabel = (g, t) => {
    const n = g.of[0];
    const at = `on ${t.name} at bar ${barOf(song, n.from)}`;
    if (g.of.length > 1) return `${g.of.length} notes ${at}`;
    const replies = n.replies?.length ? `, ${n.replies.length} ${n.replies.length === 1 ? 'reply' : 'replies'}` : '';
    return `Note by ${n.by} ${at}: ${n.text}${replies}${n.done ? ', resolved' : ''}`;
  };
  let pinned = $state(null); // the ids of the pin tapped
  const pinnedNotes = $derived(notes.filter((n) => pinned?.includes(n.id)));
  async function acted(next) {
    pinned = null;
    if (!next) return;
    if (!ui.phone) showSide('notes');
    await tick();
    const box = document.querySelector(next === 'box' ? '.notes form input' : '.question button');
    box?.scrollIntoView({ block: 'center' });
    box?.focus({ preventScroll: true });
  }

  /** A region's waveform: the pieces that play inside it, as bars in a 0..n by -1..1 box. */
  function wave(i, c, px) {
    player.decoded; // redraws as takes arrive
    const n = Math.max(1, Math.min(600, Math.round(px / 2)));
    const per = c.length / n;
    let d = '';
    for (const p of piecesOf(i)) {
      if (p.start < c.start || p.start >= c.start + c.length) continue;
      const peaks = peaksOf(p.blob);
      if (!peaks) continue;
      const first = Math.floor((p.start - c.start) / per);
      const last = Math.min(n, Math.ceil((p.start + p.length - c.start) / per));
      for (let k = first; k < last; k++) {
        const from = Math.max(0, p.in + c.start + k * per - p.start);
        let v = 0;
        for (let j = Math.floor(from / 480); j <= Math.floor((from + per) / 480) && j < peaks.length; j++) v = Math.max(v, peaks[j] ?? 0);
        const h = Math.max(0.03, Math.min(1, v * p.gain));
        d += `M${k} ${-h}V${h}`;
      }
    }
    return { n, d };
  }

  /** A MIDI region's notes as bars: [left %, width %, top %]. */
  function notesOf(c) {
    const ticks = (c.length / RATE / beat) * PPQ;
    const keys = [];
    for (let k = 0; k + 3 < c.notes.length; k += 4) keys.push(c.notes[k + 2]);
    const [low, high] = [Math.min(...keys), Math.max(...keys)];
    return keys.map((key, k) => [(c.notes[k * 4] / ticks) * 100, Math.max(0.5, (c.notes[k * 4 + 1] / ticks) * 100), ((high - key) / Math.max(1, high - low)) * 88]);
  }
  const stateOf = (c) => (!c.notes ? '' : !c.blob ? 'Not bounced yet' : c.stale ? 'Out of date' : '');

  let rolled = $state(null); // the MIDI region whose notes are open
  const roll = $derived(song.tracks.flatMap((t, i) => (t.clips ?? []).map((c) => ({ c, color: colorOfTrack(t, i) }))).find((r) => r.c.id === rolled && r.c.notes));
  let opener; // the region the roll came from: closing gives it the focus back
  const open = (e, c) => (e.stopPropagation(), (opener = e.currentTarget), (rolled = c.id));
  const closeRoll = () => ((rolled = null), opener?.focus());
  let shown = $state({}); // track id -> its takes are listed (a computer)
  let sheet = $state(null); // the track whose bottom sheet is open (a phone)
  const sheeted = $derived(song.tracks.find((t) => t.id === sheet));
  // a take folder (several passes on one region) lists its passes
  const takes = (t) => (t.clips ?? []).map((c) => ({ id: c.id, by: c.by, at: c.start / RATE, len: c.length / RATE, passes: c.lanes?.length ?? 0, midi: Array.isArray(c.notes) }));
  const count = (t) => `${t.clips?.length ?? 0} ${t.clips?.length === 1 ? 'take' : 'takes'}`;
</script>

{#snippet takeRows(t)}
  {#each takes(t) as k (k.id)}
    <li><span>{k.midi ? 'Notes' : k.passes ? `${k.passes} passes` : 'Take'} · {k.by}</span> <span class="hint">{time(k.at)} for {time(k.len)}</span></li>
  {:else}
    <li class="empty">Nothing recorded.</li>
  {/each}
{/snippet}

<div class="timeline" class:fill={!ui.phone} class:marked={(song.markers ?? []).length > 0 || flags.length > 0} bind:this={scroller} {@attach watch} style:--head="{head}px">
  <div class="sheet-of" style:width="{head + width}px">
    <div class="row ruler-row">
      <div class="head corner"></div>
      <div class="ruler" style:width="{width}px">
        <div class="brace-zone" title="Drag to set the loop; tap the brace to turn it on or off" onpointerdown={down} onpointermove={move} onpointerup={up} onpointercancel={() => (drag = null)}>
          {#if player.loop}
            <div class="brace" class:on={player.loopOn} style:left="{player.loop[0] * pps}px" style:width="{(player.loop[1] - player.loop[0]) * pps}px"></div>
          {/if}
        </div>
        <!-- the playhead's slider: a tap seeks, arrows step a beat (Shift a bar), Home the start -->
        <div
          class="playhead"
          role="slider"
          tabindex="0"
          aria-label="Playhead"
          aria-valuemin="0"
          aria-valuemax={Math.round(player.len * 100) / 100}
          aria-valuenow={Math.round(player.pos * 100) / 100}
          aria-valuetext={`bar ${place.bar} beat ${place.beat}`}
          style:background-size="{bar * pps / beats}px 6px, {bar * pps}px 100%"
          onclick={(e) => seek(atX(e))}
          onkeydown={keys}
        >
          {#each { length: Math.ceil(bars / step) } as _, i (i)}
            <span class="num" style:left="{i * step * bar * pps}px">{i * step + 1}</span>
          {/each}
        </div>
        {#each song.markers ?? [] as m (m.id)}
          <button class="mark" style:left="{m.at * beat * pps}px" title={m.name} onclick={() => seek(m.at * beat)}>{m.name}</button>
        {/each}
        {#each flags as f (f.id)}
          {#if f.len}<div class="band" style:left="{f.at * pps}px" style:width="{f.len * pps}px"></div>{/if}
          <button class="flag" style:left="{f.at * pps}px" aria-label={`Note by ${f.by}: ${f.text}`} title={`${f.by}: ${f.text}`} onclick={() => seek(f.at)}><Icon name="message-square" /></button>
        {/each}
      </div>
    </div>

    <ul class="tracks" aria-label="Tracks">
      {#each song.tracks as t, i (t.id)}
        <li class="track" class:muted={t.mute} style:--tc={colorOfTrack(t, i)}>
          <div class="row">
            <div class="head">
              <button class="track-row" use:longpress={() => ui.phone && (sheet = t.id)} aria-expanded={ui.phone ? undefined : !!shown[t.id]} aria-haspopup={ui.phone ? 'dialog' : undefined} onclick={() => (ui.phone ? (sheet = t.id) : (shown[t.id] = !shown[t.id]))}>
                <span class="track-name">{t.name}</span>
                <span class="hint">{t.by}{t.mute ? ' · muted' : ''} · {count(t)}</span>
              </button>
              <div class="keys">
                {#if !t.sound && !core.jam.drive}<button class="lamp arm" aria-label={`Record on ${t.name}`} aria-pressed={rec.arm?.song === song.id && rec.arm.track === t.id} disabled={!!rec.state} onclick={() => arm(song.id, t.id)}>R</button>{/if}
                <button class="lamp" aria-label={`${t.name}: muted for everyone`} aria-pressed={t.mute} disabled>M</button>
                <button class="lamp solo" aria-label={`Solo ${t.name}`} aria-pressed={!!player.solo[t.id]} onclick={() => toggleSolo(t.id)}>S</button>
                {#if !ui.phone}<span class="db">{dbText(t.gain ?? 1)}</span>{/if}
              </div>
            </div>
            <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions (the ruler is the keyboard's way) -->
            <div class="lane" style:width="{width}px" style:background-size="{bar * pps}px 100%" onclick={(e) => seek(atX(e))}>
              {#each t.clips ?? [] as c (c.id)}
                {@const px = (c.length / RATE) * pps}
                <!-- svelte-ignore a11y_no_static_element_interactions (only a region with notes is a button) -->
                <div class="region" class:stale={!!stateOf(c)} style:left="{(c.start / RATE) * pps}px" style:width="{px}px" role={c.notes ? 'button' : undefined} tabindex={c.notes ? 0 : undefined} aria-label={c.notes ? `Show the notes of ${c.name ?? 'this region'}` : undefined} onclick={c.notes ? (e) => open(e, c) : undefined} onkeydown={c.notes ? (e) => e.key === 'Enter' && open(e, c) : undefined}>
                  <span class="region-name">{c.name ?? (c.notes ? 'Notes' : c.lanes ? `${c.lanes.length} passes` : 'Take')}{c.by ? ` · ${c.by}` : ''}{stateOf(c) ? ` · ${stateOf(c)}` : ''}</span>
                  {#if c.notes}
                    <span class="midi">{#each notesOf(c) as [x, w, y], n (n)}<i style:left="{x}%" style:width="{w}%" style:top="{y}%"></i>{/each}</span>
                  {:else}
                    {@const w = wave(i, c, px)}
                    <svg viewBox={`0 -1 ${w.n} 2`} preserveAspectRatio="none" aria-hidden="true"><path d={w.d} /></svg>
                  {/if}
                </div>
              {/each}
              {#each bandsOf(i) as n (n.id)}<div class="lane-band" style:left="{(n.from / RATE) * pps}px" style:width="{(n.len / RATE) * pps}px"></div>{/each}
              {#each pins[i] as g (g.of[0].id)}
                <button
                  class="pin"
                  data-pin={g.of[0].id}
                  style:left="{Math.max(0, Math.min(width - PIN, g.x - PIN / 2))}px"
                  aria-haspopup="dialog"
                  aria-label={pinLabel(g, t)}
                  onclick={(e) => (e.stopPropagation(), (pinned = g.of.map((n) => n.id)))}
                >
                  <span class="face" style:background={faceOf(g.of[0])} style:color={onColor(faceOf(g.of[0]))} style:border-color={ringOf(g.of)}>{g.of[0].by.slice(0, 1).toUpperCase()}</span>
                  {#if g.of.length > 1}<span class="count">{g.of.length}</span>{/if}
                </button>
              {/each}
            </div>
          </div>
          {#if shown[t.id] && !ui.phone}<ul class="takes">{@render takeRows(t)}</ul>{/if}
        </li>
      {:else}
        <li class="empty">No tracks yet.</li>
      {/each}
    </ul>
    {#if !ui.phone}
      <!-- empty lanes carry the grid down to the bottom -->
      <div class="row rest">
        <div class="head"></div>
        <div class="rest-lane" style:width="{width}px" style:background-size="{bar * pps}px 100%"><p class="hint where">{time(player.len)} long. Edit in the desktop app.</p></div>
      </div>
    {/if}
    <div class="at" style:left="{head + player.pos * pps}px" aria-hidden="true"></div>
  </div>
</div>
{#if roll}<Roll clip={roll.c} color={roll.color} {beats} {beat} onclose={closeRoll} />{/if}
{#if ui.phone}<p class="hint where">{time(player.len)} long. Edit in the desktop app.</p>{/if}

{#if pinnedNotes.length}
  <Sheet label={pinnedNotes.length > 1 ? 'Notes here' : `Note by ${pinnedNotes[0].by}`} onclose={() => (pinned = null)}>
    <div class="pin-sheet">
      {#each pinnedNotes as n (n.id)}<div class="pin-note" data-note={n.id}><NoteCard {n} open={core.jam.open} onact={acted} /></div>{/each}
    </div>
  </Sheet>
{/if}

{#if ui.phone && sheeted}
  <!-- a phone's track: its takes in a bottom sheet, rows a finger can hit -->
  <Sheet label={sheeted.name} onclose={() => (sheet = null)}>
    <h2 class="sheet-title">{sheeted.name}</h2>
    <p class="hint">{sheeted.by}{sheeted.mute ? ' · muted' : ''} · {count(sheeted)} · {dbText(sheeted.gain ?? 1)}</p>
    <ul class="takes sheet-takes">{@render takeRows(sheeted)}</ul>
  </Sheet>
{/if}

<style>
  .pin { position: absolute; bottom: 0; width: 44px; height: 44px; padding: 0; background: none; display: grid; place-items: center; z-index: 1; }
  .face { width: 24px; height: 24px; box-sizing: border-box; border-radius: 50%; border: 2px solid; display: grid; place-items: center; font-size: 11px; font-weight: 700; box-shadow: 0 0 0 1px var(--bg-2); }
  .count { position: absolute; top: 2px; right: 0; min-width: 16px; border-radius: 8px; background: var(--bg-3); color: var(--fg); font-size: 11px; line-height: 16px; }
  .lane-band { position: absolute; top: 0; bottom: 0; background: color-mix(in srgb, var(--accent) 22%, transparent); border-inline: 2px solid var(--accent); pointer-events: none; }
  .pin-sheet { display: grid; gap: 8px; }
  .pin-note + .pin-note { border-top: 1px solid var(--bg-3); padding-top: 8px; }
  .timeline { overflow-x: auto; flex: none; margin: 0 0 4px; border-block: 1px solid var(--bg-3); }
  /* the ruler: the loop's strip, the bar numbers, and a row for markers and note flags only when there are some */
  .timeline { --brace: 32px; --nums: 28px; --marks: 16px; }
  .timeline.marked { --marks: 44px; }
  .timeline.fill { flex: 1; min-height: 0; overflow: auto; margin: 0; border: 0; }
  .fill .sheet-of { min-height: 100%; display: flex; flex-direction: column; }
  .fill .ruler-row { position: sticky; top: 0; z-index: 4; background: var(--bg); }
  .rest { flex: 1; min-height: 28px; border-top: 1px solid var(--bg-3); }
  .rest-lane { flex: none; background-image: linear-gradient(90deg, var(--bg-3) 1px, transparent 1px); }
  .rest .where { position: sticky; left: var(--head); width: fit-content; max-width: 100%; margin: 6px 0; }
  @media (pointer: fine) {
    .fill { --brace: 14px; --nums: 22px; --marks: 0px; }
    .fill.marked { --marks: 24px; }
  }
  .sheet-of { position: relative; }
  .row { display: flex; }
  .head { position: sticky; left: 0; z-index: 3; width: var(--head); flex: none; background: var(--bg-2); border-right: 1px solid var(--bg-3); display: flex; flex-direction: column; justify-content: center; min-width: 0; }
  .ruler { position: relative; height: calc(var(--brace) + var(--nums) + var(--marks)); flex: none; }
  .brace-zone { position: absolute; inset: 0 0 auto; height: var(--brace); touch-action: none; cursor: crosshair; background: var(--bg-3); }
  .brace { position: absolute; top: 2px; height: calc(var(--brace) - 4px); background: #5c5638; border-radius: 4px; cursor: grab; }
  .brace.on { background: #f0b232; }
  .playhead { position: absolute; inset: var(--brace) 0 0; cursor: pointer; background-image: linear-gradient(90deg, #6d6f78 1px, transparent 1px), linear-gradient(90deg, #6d6f78 1px, transparent 1px); background-repeat: repeat-x; background-position: left bottom; }
  .num { position: absolute; top: 2px; padding-left: 3px; font-size: 12px; color: var(--muted); pointer-events: none; }
  .mark, .flag { position: absolute; bottom: 0; min-height: var(--marks); min-width: var(--tap); padding: 0 4px; font-size: 12px; max-width: 120px; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
  .flag { background: var(--accent); color: var(--on-accent, #fff); border-radius: 4px 4px 4px 0; }
  .flag :global(svg) { width: 12px; height: 12px; }
  .band { position: absolute; top: var(--brace); height: 4px; background: var(--accent); pointer-events: none; }
  .tracks { list-style: none; margin: 0; padding: 0; }
  .track { border-top: 1px solid var(--bg-3); }
  .track.muted .lane { opacity: 0.45; }
  .head .track-row { display: grid; gap: 0; width: 100%; text-align: left; background: none; padding: 4px 8px; border-left: 4px solid var(--tc); border-radius: 0; }
  .track-name { font-weight: 600; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
  .track-row .hint { font-size: 12px; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; margin: 0; }
  .keys { display: flex; align-items: center; gap: 4px; padding: 0 8px 4px; }
  .lamp { min-width: var(--tap); min-height: var(--tap); padding: 0; font-weight: 700; background: var(--raised); border: 1px solid var(--line); }
  .lamp[aria-pressed='true'] { background: color-mix(in srgb, var(--red) 45%, var(--bg-2)); border-color: var(--red); }
  .lamp.arm[aria-pressed='true'] { background: var(--red); color: #fff; }
  .lamp.solo[aria-pressed='true'] { background: color-mix(in srgb, #f0b232 45%, var(--bg-2)); border-color: #f0b232; }
  .lamp:disabled { opacity: 0.6; }
  .db { margin-left: auto; font-size: 12px; color: var(--muted); font-variant-numeric: tabular-nums; }
  .lane { position: relative; flex: none; min-height: 72px; background-image: linear-gradient(90deg, var(--bg-3) 1px, transparent 1px); }
  .region { position: absolute; top: 4px; bottom: 4px; display: flex; flex-direction: column; overflow: hidden; border-radius: 6px; border: 1px solid var(--tc); background: color-mix(in srgb, var(--tc) 22%, transparent); }
  .region.stale { background-image: repeating-linear-gradient(45deg, transparent 0 6px, rgba(0, 0, 0, 0.35) 6px 12px); }
  .region-name { font-size: 12px; padding: 0 4px; white-space: nowrap; overflow: hidden; background: color-mix(in srgb, var(--tc) 45%, #000); color: #fff; }
  .region svg { flex: 1; min-height: 0; width: 100%; }
  .region path { stroke: var(--tc); stroke-width: 1px; vector-effect: non-scaling-stroke; }
  .midi { position: relative; flex: 1; margin: 2px 0; }
  .midi i { position: absolute; height: 3px; background: var(--tc); }
  .at { position: absolute; top: var(--brace); bottom: 0; width: 2px; margin-left: -1px; background: var(--fg); pointer-events: none; z-index: 2; }
  .takes { list-style: none; margin: 0; padding: 4px 12px 8px; display: grid; gap: 4px; position: sticky; left: 0; width: min(420px, 90vw); }
  .takes li { display: flex; justify-content: space-between; gap: 8px; }
  .sheet-takes { position: static; width: auto; }
  .sheet-takes li { min-height: var(--tap); align-items: center; }
  .where { padding: 0 12px; }
</style>
