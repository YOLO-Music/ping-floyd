<script>
  // Today's picture (renderer/profiles.ts paintAvatar, me.ts presenceOf): their picture, else a bold initial on their
  // name's colour; `presence` draws the status badge in the corner; a baby while the room says so.
  import { colorOf } from './pkg/pf_wasm.js';
  import { onColor } from './appearance.js';
  import { baby } from './effects.svelte.js';

  let { name, pic = null, presence = undefined, class: extra = '', ...rest } = $props();
  const tint = $derived(colorOf(name));
</script>

<span class={['avatar', extra]} data-presence={presence} style:--color={tint} style:color={onColor(tint)} aria-hidden="true" {@attach baby(name)} {...rest}
  >{#if pic}<img src={pic} alt="" />{:else}{([...name.trim()][0] ?? '?').toUpperCase()}{/if}</span
>
