<!-- One channel strip (S7 #506, #837's design): narrow and fixed-width like Logic's mixer, in Logic's order top to bottom:
     name and colour; input/source; the insert slots; sends; output; pan; the dB readouts (peak and fader); meter and fader
     side by side, filling the height; M S R; the name again at the bottom. The mixer's input strips and the jam room's
     Console use it (one strip, built once). Each zone takes the nodes its caller builds (a uiFader, a knob, the slots…),
     so the callers' code and the e2e's labels stay; an empty zone isn't drawn. style.css styles it (.strip, .cs-*).
     What goes where (the mixer's input strip; the Console's track the same where it has one):
     head      the grip, the colour dot (.swatch with its select), the name field, ×: dot and × on one line, the name under
     source    the device picker (select.tape), Low latency's row
     inserts   the processing well (.strip-top: Trim, Noise, Gate, EQ, the rack; one line each), then the red .strip-alert
     output    To call (the Send lamp, its icon only)
     pan       the pan dial (.pan-zone)
     readouts  the peak readout, the fader's dB pill (or a lone input's state chip)
     body      the meter, then the fader (uiFader 'strip': one size everywhere), with `max` its top in dB
     lamps     M S R: Mute, Solo, then Hear (its headphones icon); each keeps its aria-label
     popover   the strip's settings popover (stripPop) -->
<script module lang="ts">
  export type Zone = Node[] | undefined;
  export type StripProps = {
    label: string; // the section's aria-label: "Input 1", a track's name
    color?: string; // its colour (a CSS colour): the bar on top and the name plate at the bottom
    name: string; // the name at the bottom (truncated, the whole in its tooltip)
    className?: string; // more classes on the section: native, new, add…
    head?: Zone; // name and colour (the grip, the colour dot, the name field, ×)
    source?: Zone; // input/source (the device picker, Low latency)
    inserts?: Zone; // the insert slots, one line each, and the strip's red line
    sends?: Zone;
    output?: Zone; // where it goes (To call)
    pan?: Zone; // a small knob
    readouts?: Zone; // the peak readout and the fader's dB
    body?: Zone; // meter and fader
    max?: number; // the fader's top in dB: the meter's and the dB numbers' scale (style.css --max)
    lamps?: Zone; // M S R
    popover?: Zone; // its settings popover (inside the section, so it closes and moves with it)
    ref?: (section: HTMLElement) => void; // the section, once made
  };
  // puts a zone's nodes in its element (an attachment: re-run when the zone changes)
  const put = (nodes: Zone) => (el: HTMLElement) => {
    el.replaceChildren(...(nodes ?? []));
  };
</script>

<script lang="ts">
  let { label, color, name, className = '', head, source, inserts, sends, output, pan, readouts, body, max = 0, lamps, popover, ref }: StripProps = $props();
  const has = (z: Zone) => !!z?.length;
</script>

<section class="strip cs {className}" aria-label={label} style:--strip-color={color} {@attach (el) => ref?.(el)}>
  {#if has(head)}<div class="strip-head" {@attach put(head)}></div>{/if}
  {#if has(source)}<div class="cs-source" {@attach put(source)}></div>{/if}
  {#if has(inserts)}<div class="cs-inserts" {@attach put(inserts)}></div>{/if}
  {#if has(sends)}<div class="cs-sends" {@attach put(sends)}></div>{/if}
  {#if has(output)}<div class="cs-output" {@attach put(output)}></div>{/if}
  {#if has(pan)}<div class="cs-pan" {@attach put(pan)}></div>{/if}
  {#if has(readouts)}<div class="readouts" {@attach put(readouts)}></div>{/if}
  {#if has(body)}<div class="strip-body" style:--max={max} {@attach put(body)}></div>{/if}
  {#if has(lamps)}<div class="lamps" {@attach put(lamps)}></div>{/if}
  <div class="cs-name" title={name} aria-hidden="true">{name}</div>
  {#if has(popover)}<div class="cs-pops" {@attach put(popover)}></div>{/if}
</section>
