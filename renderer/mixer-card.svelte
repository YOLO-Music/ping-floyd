<!-- A phone's mixer card for one input (#650, S7 #506): its name, color and device, one Adjust for its settings, a row
     fader with its level under it, then Send, Hear and Mute. mixer.js renderMixer mounts one per input before Add input
     and remakes them on every render (as the console's strips), so it takes props and keeps no state. The parts shared
     with a computer's strip (the fader and meter, the settings popover and its slots, a guitar's rack, the Low latency
     row, the alert, the peak and readout) are mixer.js's nodes, put in place once; the trim meter colors Adjust at 30 fps
     (trimSettings, outside Svelte). style.css's `.mixer.cards` rules lay it out. -->
<script module lang="ts">
  export type Lamp = { kind: string; label: string; aria: string; title: string; on: boolean; toggle: () => void };
  export type CardProps = {
    n: number;
    input: object; // rtc.inputs[i]: the section's `input`, as a strip's (drag, moveInput, the open popover)
    color: string; // --strip-color
    age: number; // ms since it was added: under 200 it rises in, carrying on from where it was
    kind: string; // what it is, the name's placeholder
    name: string;
    picked: string; // its color's name ('' none)
    colors: string[];
    onname: (v: string) => void;
    oncolor: (v: string) => void;
    grip: null | { menu: (b: HTMLElement) => void; move: (d: number) => void; drag: (e: PointerEvent, b: HTMLElement) => void };
    remove: null | { held: boolean; act: () => void };
    tape: { what: string; options: Node[]; onchange: (v: string) => void };
    low: Node | null; // the Low latency row
    top: Node | null; // a guitar's rack, in the settings' place
    slots: Node[]; // the settings' slots (hidden: each still opens its part by name) or an app's hint
    adjust: null | { on: string[]; open: (b: HTMLElement) => void };
    alert: Node | null;
    readouts: Node[]; // the peak (hidden), a lone mic's "how it's sent" chip
    body: Node; // .strip-body: the row fader and the meter
    lamps: Lamp[];
    pop: Node | null; // its settings popover
  };
</script>

<script lang="ts">
  import { iconOf } from './app.js';
  let p: CardProps = $props();
  // the nodes mixer.js made go in beside or into the card's own (the card is remade, never updated: they're placed once)
  const after = (...nodes: (Node | null)[]) => (e: Element) => e.after(...nodes.filter((x) => x !== null));
  const into = (...nodes: (Node | null)[]) => (e: Element) => e.append(...nodes.filter((x) => x !== null));
  const first = (nodes: Node[]) => (e: Element) => e.prepend(...nodes); // before Adjust: the first .set-slot is still the Trim slot
  const icon = (name: string) => (e: Element) => e.prepend(iconOf(name));
  const keys: Record<string, number> = { ArrowUp: -1, ArrowDown: 1 }; // cards stack down the page
</script>

<section
  class="strip"
  class:new={p.age < 200}
  class:native={!!p.top}
  aria-label="Input {p.n}"
  style:--strip-color={p.color}
  style:animation-delay={p.age < 200 ? `${-p.age}ms` : null}
  {@attach (s) => Object.assign(s, { input: p.input })}
>
  <div class="strip-head">
    {#if p.grip}
      {@const g = p.grip}
      <button
        type="button"
        class="strip-grip"
        aria-label="Move input {p.n}"
        title="Drag to move this input. ↑ or ↓ on it moves it too."
        aria-keyshortcuts="ArrowUp ArrowDown"
        aria-haspopup="menu"
        {@attach icon('grip-vertical')}
        onclick={(e) => !(e.currentTarget as HTMLElement & { moved?: boolean }).moved && g.menu(e.currentTarget)}
        onkeydown={(e) => {
          if (keys[e.key]) {
            e.preventDefault();
            g.move(keys[e.key]);
          }
        }}
        onpointerdown={(e) => g.drag(e, e.currentTarget)}
      ></button>
    {/if}
    <span class="swatch"
      ><span class="strip-num" aria-hidden="true">{p.n}</span><select
        class="strip-color"
        aria-label="Input {p.n} color"
        title="Color"
        onchange={(e) => p.oncolor(e.currentTarget.value)}
      >
        <option value="">No color</option>
        {#each p.colors as c (c)}<option value={c} selected={c === p.picked}>{c[0].toUpperCase() + c.slice(1)}</option>{/each}
      </select></span
    >
    <input
      class="strip-name"
      value={p.name}
      placeholder={p.kind}
      maxlength="24"
      aria-label="Input {p.n} name"
      title="{p.name || p.kind}: click to rename"
      oninput={(e) => p.onname(e.currentTarget.value)}
    />
    {#if p.remove}
      {@const r = p.remove}
      <button class="strip-remove" aria-label="Remove input {p.n}" title={r.held ? 'Stop the take first' : 'Remove input'} disabled={r.held} onclick={r.act}>×</button>
    {/if}
  </div>
  <select
    class="tape"
    aria-label="Input {p.n} {p.tape.what}"
    title="Choose the {p.tape.what} for this input"
    onchange={(e) => p.tape.onchange(e.currentTarget.value)}
    {@attach into(...p.tape.options)}
    {@attach after(p.low, p.top)}
  ></select>
  {#if !p.top}
    <div class="strip-top" {@attach first(p.slots)}>
      {#if p.adjust}
        {@const a = p.adjust}
        <button
          type="button"
          class="set-slot"
          aria-label="Input {p.n} adjust: trim, noise, gate, EQ and pan"
          title="Trim, noise, gate, EQ and pan"
          {@attach (b) => a.open(b)}><i class="led" class:on={a.on.length > 0}></i><span>Adjust</span><small>{a.on.join(', ') || 'Off'}</small></button
        >
      {/if}
    </div>
  {/if}
  <div class="readouts" {@attach (e) => e.before(...[p.alert].filter((x) => x !== null))} {@attach into(...p.readouts)} {@attach after(p.body)}></div>
  <div class="lamps" {@attach after(p.pop)}>
    {#each p.lamps as l (l.kind)}
      <button class="lamp {l.kind}" aria-pressed={l.on} aria-label={l.aria} title={l.title} onclick={l.toggle} {@attach l.kind === 'send' ? icon('send') : null}>{l.label}</button>
    {/each}
  </div>
</section>
