<script>
  // The join card: a room name, your name and the room's password, and the rooms joined on this device as rows.
  import { core, join, savedRooms, forgetRoom } from './core.svelte.js';
  import { setTypedPassword } from './page.svelte.js';

  let address = $state(localStorage.address ?? '');
  let name = $state(localStorage.name ?? '');
  let password = $state(savedRooms().find((r) => r.address === localStorage.address)?.password ?? '');
  let error = $state('');
  let rooms = $state(savedRooms());

  const phase = $derived(core.room.phase);
  const status = $derived(
    !core.ready ? 'Loading…' : phase.kind === 'connecting' ? 'Connecting…' : phase.kind === 'failed' || phase.kind === 'removed' ? phase.message : error
  );

  // a half-typed password holds back an update's reload (a saved one comes back by itself)
  setTypedPassword(() => !!password && password !== rooms.find((r) => r.address === address.trim().toLowerCase())?.password);

  function go(e) {
    e?.preventDefault();
    error = '';
    if (!name.trim()) return (error = 'Enter your name.');
    try {
      join(address, name.trim(), password);
    } catch (err) {
      error = err.message; // the Room box's reason (an IP address needs the desktop app)
    }
  }
  function pick(r) {
    address = r.address;
    password = r.password ?? '';
    if (name.trim()) go();
  }
  function forget(r) {
    forgetRoom(r.address);
    rooms = savedRooms();
  }
</script>

<main class="join">
  <form class="join-card" onsubmit={go}>
    <h1>Ping Floyd</h1>
    <label>Room <input bind:value={address} autocomplete="off" autocapitalize="none" spellcheck="false" placeholder="room name" /></label>
    <label>Your name <input bind:value={name} autocomplete="nickname" maxlength="32" /></label>
    <label>Password <input type="password" bind:value={password} autocomplete="current-password" placeholder="if the room has one" /></label>
    <button class="primary" type="submit" disabled={!core.ready || phase.kind === 'connecting'}>{core.ready ? 'Join' : 'Loading…'}</button>
    <p class="join-status" role="status">{status}</p>
    {#if rooms.length}
      <h2>Your rooms</h2>
      <ul class="rooms">
        {#each rooms as r (r.address)}
          <li>
            <button type="button" class="room-row" onclick={() => pick(r)}>{r.address}</button>
            <button type="button" class="icon" aria-label={`Forget ${r.address}`} onclick={() => forget(r)}>×</button>
          </li>
        {/each}
      </ul>
    {/if}
  </form>
</main>
