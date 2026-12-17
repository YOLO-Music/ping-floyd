<script>
  // Scheduled jams (pf-core's `schedule`): the room's list, your answer (Going is the room's; Maybe and Can't go stay on
  // this device), and add, edit and delete for a jam's maker or an admin. Times show in this device's own zone.
  import { core, send, me, session } from './core.svelte.js';
  import { icsFile } from './pkg/pf_wasm.js';
  import Icon from './Icon.svelte';
  import Sheet from './Sheet.svelte';

  const ANSWERS = [
    ['Going', 'Going'],
    ['Maybe', 'Maybe'],
    ['No', "Can't go"]
  ];
  const events = $derived(core.room.schedule.events);
  const admin = $derived(!!me()?.admin);
  const when = (ms) => new Date(ms).toLocaleString([], { weekday: 'short', month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
  // <input type=datetime-local> holds the device's own time, without a zone
  const local = (ms) => new Date(ms - new Date(ms).getTimezoneOffset() * 60000).toISOString().slice(0, 16);

  // the calendar file is pf-core's (UTC times, escaped text), saved through a link to a Blob
  function saveIcs(e) {
    const f = JSON.parse(icsFile(e.id, e.title, e.when, e.voice ?? undefined, session.address, Date.now()));
    const a = Object.assign(document.createElement('a'), { href: URL.createObjectURL(new Blob([f.text], { type: 'text/calendar' })), download: f.name });
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  }

  let form = $state(null); // { id?, title, at, voice }
  let confirming = $state(null); // the jam asked about deleting
  const soon = () => local(Math.ceil((Date.now() + 3_600_000) / 900_000) * 900_000);
  const add = () => (form = { title: '', at: soon(), voice: null });
  const edit = (e) => (form = { id: e.id, title: e.title, at: local(e.when), voice: e.voice });
  const ms = $derived(form ? new Date(form.at).getTime() : NaN);
  function save(e) {
    e.preventDefault();
    if (!form.title.trim() || Number.isNaN(ms)) return;
    const c = { title: form.title.trim(), when: ms, voice: form.voice };
    send('schedule', form.id ? { t: 'edit', c: { id: form.id, ...c } } : { t: 'add', c });
    form = null;
  }
</script>

<section class="schedule" aria-label="Scheduled jams">
  <h3>Scheduled jams <button class="icon" aria-label="Schedule a jam" onclick={add}><Icon name="plus" /></button></h3>
  {#each events as e (e.id)}
    <article class="event" data-id={e.id}>
      <div class="event-head">
        <b>{e.title}</b>
        <span class="hint">{when(e.when)}{e.voice ? ` · ${e.voice}` : ''} · by {e.by}</span>
      </div>
      <p class="hint going">{e.going.length ? `Going: ${e.going.join(', ')}` : 'Nobody is going yet.'}</p>
      <div class="segment" role="group" aria-label={`Your answer to ${e.title}`}>
        {#each ANSWERS as [k, words] (k)}
          <button aria-pressed={e.me === k} onclick={() => send('schedule', { t: 'rsvp', c: { id: e.id, rsvp: k } })}>{words}</button>
        {/each}
      </div>
      <div class="chips-row">
        <button class="chip" onclick={() => saveIcs(e)}><Icon name="download" /> Add to calendar</button>
        {#if e.mine || admin}
          <button class="chip" onclick={() => edit(e)}><Icon name="pencil" /> Edit</button>
          <button class="chip" onclick={() => (confirming = e)}><Icon name="trash-2" /> Delete</button>
        {/if}
      </div>
    </article>
  {:else}
    <p class="empty">{core.room.schedule.known ? 'No jams scheduled.' : "This room's server doesn't schedule jams."}</p>
  {/each}
</section>

{#if form}
  <Sheet label={form.id ? 'Edit jam' : 'Schedule a jam'} onclose={() => (form = null)}>
    <h2 class="sheet-title">{form.id ? 'Edit jam' : 'Schedule a jam'}</h2>
    <form class="event-form" onsubmit={save}>
      <input bind:value={form.title} aria-label="Title" placeholder="Title" maxlength="60" autocomplete="off" />
      <input type="datetime-local" bind:value={form.at} aria-label="When" />
      <div class="chips-row" role="group" aria-label="Where">
        <button type="button" class="chip" aria-pressed={!form.voice} onclick={() => (form.voice = null)}>Anywhere</button>
        {#each core.room.voiceChannels as v (v)}
          <button type="button" class="chip" aria-pressed={form.voice === v} onclick={() => (form.voice = v)}><Icon name="volume-2" /> {v}</button>
        {/each}
      </div>
      <button class="primary" type="submit" disabled={!form.title.trim() || Number.isNaN(ms)}>{form.id ? 'Save' : 'Schedule'}</button>
    </form>
  </Sheet>
{/if}

{#if confirming}
  <Sheet label="Delete jam" onclose={() => (confirming = null)}>
    <p class="confirm">Delete {confirming.title}?</p>
    <div class="rows">
      <button class="danger" onclick={() => (send('schedule', { t: 'delete', c: { id: confirming.id } }), (confirming = null))}>Delete</button>
      <button onclick={() => (confirming = null)}>Cancel</button>
    </div>
  </Sheet>
{/if}

<style>
  h3 { display: flex; align-items: center; justify-content: space-between; }
  .event { background: var(--bg-2); border-radius: 10px; padding: 8px 0; margin: 8px; }
  .event-head, .going { padding: 0 8px; display: grid; gap: 2px; }
  .event-form { display: grid; gap: 8px; padding: 8px; }
</style>
