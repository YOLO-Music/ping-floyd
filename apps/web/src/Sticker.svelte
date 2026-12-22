<script>
  // A sticker, large and with nothing around it: { name, pic } (a room's) or { src } (KLIPY's)
  import { askSticker } from './stickers.js';
  let { sticker, size = 160 } = $props();
</script>

<span class="sticker" use:askSticker={sticker} style:width="{size}px" style:height="{size}px">
  {#if sticker.src || sticker.pic}
    <img src={sticker.src ?? sticker.pic} alt={sticker.name ? `Sticker: ${sticker.name}` : 'Sticker'} loading="lazy" referrerpolicy="no-referrer" />
  {/if}
</span>

<style>
  .sticker { display: block; max-width: 100%; }
  img { width: 100%; height: 100%; object-fit: contain; }
</style>
