<script>
  // Someone shares their screen in your voice channel: a card with Watch until you do, then the share itself (never
  // cropped), with Full screen and picture-in-picture where the browser has it. `compact` is the phone's Chat tab: one
  // line over the chat until Watch, then the share above it.
  import { core, myVoice, watching, watch, shareOf } from './core.svelte.js';
  import Icon from './Icon.svelte';

  let { compact = false } = $props();
  const here = $derived(myVoice());
  const sharers = $derived(here ? core.people.members.filter((m) => !m.isMe && m.voice === here && core.room.call.shares.includes(m.callId)) : []);
  const pip = typeof document.pictureInPictureEnabled === 'boolean' && document.pictureInPictureEnabled;
  // one viewer at a time (a phone's bandwidth): picking a friend stops watching the last
  const pick = (m) => {
    for (const id of watching.ids) if (id !== m.callId) watch(id, false);
    watch(m.callId, true);
  };
  const full = (v) => (v.requestFullscreen?.() ?? v.webkitEnterFullscreen?.())?.catch?.(() => {});
  const pop = (v) => (document.pictureInPictureElement ? document.exitPictureInPicture() : v.requestPictureInPicture?.())?.catch?.(() => {});
</script>

{#if sharers.length}
  <div class="stage" class:compact aria-label="Shared screens">
    {#each sharers as m (m.id)}
      {#if watching.ids.includes(m.callId)}
        <figure class="stage-share">
          <video class="share-video big" autoplay muted playsinline aria-label={`${m.name}'s screen`} {@attach (v) => { v.srcObject = shareOf(m.callId) ?? null; }}></video>
          <figcaption>
            <span><b class="live-tag">LIVE</b> {m.name}</span>
            <span class="stage-tools">
              <button class="icon" aria-label="Full screen" onclick={(e) => full(e.currentTarget.closest('figure').querySelector('video'))}><Icon name="maximize" /></button>
              {#if pip}<button class="icon pip" aria-label="Picture in picture" onclick={(e) => pop(e.currentTarget.closest('figure').querySelector('video'))}><Icon name="picture-in-picture-2" /></button>{/if}
              <button onclick={() => watch(m.callId, false)}>Stop watching</button>
            </span>
          </figcaption>
        </figure>
      {:else}
        <div class="stage-card">
          <span><b class="live-tag">LIVE</b> {m.name} is sharing their screen</span>
          <button class="primary" onclick={() => pick(m)}>Watch</button>
        </div>
      {/if}
    {/each}
  </div>
{/if}
