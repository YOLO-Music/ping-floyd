<!-- The console, the mixer's Inputs view (S7 #506, #837's layout): a lane of fixed-width channel strips like Logic's
     (channel-strip.svelte, one per input), then the Song strip and the Add tiles; To call pinned right (master-strip.svelte).
     mixer.js mounts it in #mixer-inputs and passes the strips' props, the Song strip and To call's state through `set`;
     Add's clicks and Protect's come back as callbacks. -->
<script lang="ts">
  import ChannelStrip, { type StripProps } from './channel-strip.svelte';
  import MasterStrip, { type Master } from './master-strip.svelte';
  let { desktop, onadd, onaddapp, onprotect }: { desktop: boolean; onadd: () => void; onaddapp: () => void; onprotect: () => void } = $props();
  let strips: StripProps[] = $state.raw([]);
  let song: Node | null = $state.raw(null); // native-strip.js's Song strip, built by its module (not a channel strip yet)
  let master: MasterStrip;
  export function set(patch: { strips?: StripProps[]; song?: Node | null; master?: Partial<Master> }) {
    if (patch.strips) strips = patch.strips;
    if ('song' in patch) song = patch.song ?? null;
    if (patch.master) master.set(patch.master);
  }
  // the Song strip goes before Add input: a child of the lane like the strips (drag, the e2e's `:scope > .strip`)
  const songBefore = (add: HTMLElement) => {
    const s = song;
    if (!s) return;
    add.before(s);
    return () => s.parentNode?.removeChild(s);
  };
</script>

<div id="strips" class="strips">
  <!-- keyed by place: a render swaps each strip's zones, not the strip -->
  {#each strips as s (s.label)}<ChannelStrip {...s} />{/each}
  <button type="button" class="strip add" aria-label="Add input to the mix" onclick={onadd} {@attach songBefore}><span>+</span>Add input</button>
  {#if desktop}<button type="button" class="strip add" aria-label="Add app to the mix" onclick={onaddapp}><span>♪</span>Add app</button>{/if}
</div>
<MasterStrip bind:this={master} {onprotect} />
