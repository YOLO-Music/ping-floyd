<script>
  import Segments from './ui/Segments.svelte';
  import { untrack } from 'svelte';
  // The account (accounts.md): the sign-in dialog (username and password, Create account, Forgot your password?), Manage
  // (Discord, password, recovery code, devices, sign out, Server access), the core's questions and the recovery code.
  // pf-core does every call and encrypts room passwords, admin keys and the jam key on this device before they go up: the
  // key comes from the password in the browser and is never sent, so the page only hands the core what was typed.
  import { core, signin, account, discordSignIn, removeSecrets, settled, notice } from './core.svelte.js';
  import { takes } from './take-store.js';
  import Question from './ui/Question.svelte';
  import { copyText } from './clip.js';
  import Sheet from './ui/Sheet.svelte';
  import Icon from './Icon.svelte';

  const acct = $derived(core.account);
  const me = $derived(acct.signedIn);

  let mode = $state('in'); // in | up | recover
  let user = $state('');
  let password = $state('');
  let code = $state('');
  let current = $state('');
  let next = $state('');
  let phrase = $state('');
  let allow = $state('');
  let confirmingOut = $state(false);

  const valid = $derived(user.trim().length >= 3 && (mode === 'in' ? password : password.length >= 10) && (mode !== 'recover' || code.trim()));
  function submit(e) {
    e.preventDefault();
    if (!valid || acct.busy) return;
    signin.error = '';
    const c = { user: user.trim().toLowerCase(), password };
    if (mode === 'recover') account('recover', { ...c, code: code.trim() });
    else account(mode === 'up' ? 'signUp' : 'signIn', c);
  }
  // signing in closes the dialog; Manage fetches the devices
  $effect(() => {
    if (me && signin.dialog === 'in') (signin.dialog = 'manage'), (password = code = '');
  });
  // (a boolean: `me` is new on every account event, and asking for the devices makes one)
  const managing = $derived(signin.dialog === 'manage' && !!me);
  $effect(() => {
    if (managing) untrack(() => account('devices'));
  });
  const close = () => ((signin.dialog = null), (signin.card = null), (signin.error = ''), (password = current = next = phrase = code = ''), (confirmingOut = false), settled());
  const answer = (name, yes) => (account(name, yes), (signin.ask = null), settled());

  // the desktop's words for what "Remove them" loses of the direct messages
  const dmsGone = (lost) =>
    `${lost === 0 ? '' : lost === 1 ? " 1 direct message isn't known to be on your account and will be gone for good." : ` ${lost} direct messages aren't known to be on your account and will be gone for good.`} Changing or resetting your password on another device can delete your account's copy too.`;

  // "Remove them" deletes this device's unsent takes too: asked about first, with their number
  let unsentTakes = $state(null); // their ids, while the question is up
  const remove = (yes, ids) => (removeSecrets(yes, ids), (unsentTakes = null), (signin.ask = null), settled());
  async function removeThem() {
    const ids = (await takes().catch(() => [])).map((t) => t.id);
    if (ids.length) unsentTakes = ids;
    else remove(true);
  }
  async function copy() {
    const ok = await copyText(signin.recovery);
    notice(ok ? 'Recovery code copied.' : "Couldn't copy it: select it and copy by hand.", ok);
  }
  const saved = () => ((signin.recovery = null), settled());
  const ago = (ms) => new Date(ms).toLocaleString([], { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
  function changePassword(e) {
    e.preventDefault();
    account('changePassword', { current, next });
    current = next = '';
  }
  function newCode(e) {
    e.preventDefault();
    account('newRecoveryCode', { password: current });
    current = '';
  }
  function unlock(e) {
    e.preventDefault();
    account('unlock', phrase);
    phrase = '';
  }
  function addName(e) {
    e.preventDefault();
    account('accessAdd', allow.trim().toLowerCase());
    allow = '';
  }
</script>

{#if signin.dialog === 'in' && !me}
  <Sheet label="Sign in" onclose={close}>
    <h2 class="sheet-title">Account</h2>
    <p class="hint pad">An account keeps your settings on every device. You never need one to join a room.</p>
    {#if acct.discordOn}
      <button class="discord-btn" type="button" disabled={signin.going || acct.busy} onclick={() => discordSignIn(false, signin.card?.address ?? '', signin.card?.password ?? '')}>Sign in with Discord</button>
    {/if}
    <Segments label="Account" options={[['in', 'Sign in'], ['up', 'Create account']]} value={mode === 'recover' ? 'in' : mode} pick={(k) => (mode = k)} />
    <form class="acct-form" onsubmit={submit}>
      <input bind:value={user} aria-label="Username" placeholder="Username" autocomplete="username" autocapitalize="none" spellcheck="false" maxlength="32" />
      {#if mode === 'recover'}<input bind:value={code} aria-label="Recovery code" placeholder="Recovery code" autocomplete="off" autocapitalize="none" spellcheck="false" />{/if}
      <input type="password" bind:value={password} aria-label={mode === 'recover' ? 'New password' : 'Password'} placeholder={mode === 'recover' ? 'New password' : 'Password'} autocomplete={mode === 'in' ? 'current-password' : 'new-password'} maxlength="256" />
      {#if mode !== 'in'}<p class="hint">Username: 3 to 32 of a-z, 0-9, _ . - · Password: at least 10 characters.</p>{/if}
      {#if signin.error}<p class="warn" role="alert">{signin.error}</p>{/if}
      <button class="primary" type="submit" disabled={!valid || acct.busy}>{mode === 'in' ? 'Sign in' : mode === 'up' ? 'Create account' : 'Set new password'}</button>
      {#if mode === 'in'}<button type="button" class="text-link" onclick={() => (mode = 'recover')}>Forgot your password?</button>{/if}
      {#if mode === 'recover'}<p class="hint">Your saved room passwords and admin keys are removed from your account. Each computer that still has them adds them back when you sign in there.</p>{/if}
    </form>
  </Sheet>
{:else if signin.dialog === 'manage' && me && !signin.recovery}
  <Sheet label="Manage account" onclose={close}>
    <h2 class="sheet-title"><Icon name="user" /> {me.user}</h2>
    <p class="hint pad">Synced: your name, picture, profile, rooms, notifications, mutes and sounds. Room passwords, admin keys and your jam key are encrypted on this device first, and the key never leaves it.</p>
    {#if me.full.length}<p class="warn pad" role="alert">Not synced, the account is full: {me.full.join(', ')}</p>{/if}
    {#if signin.error}<p class="warn pad" role="alert">{signin.error}</p>{/if}

    {#if me.keyless}
      <form class="acct-form" onsubmit={unlock}>
        <p class="hint">Rooms, admin keys and your jam key stay on this device until you unlock them: your password, or for a Discord-only account a passphrase of your own (10 or more characters).</p>
        <input type="password" bind:value={phrase} aria-label="Password or passphrase" placeholder="Password or passphrase" autocomplete="current-password" />
        <button class="primary" type="submit" disabled={(me.pass === false ? phrase.length < 10 : !phrase) || acct.busy}><Icon name="lock" /> Unlock</button>
      </form>
    {/if}

    {#if acct.discordOn}
      <div class="chips-row" role="group" aria-label="Discord">
        {#if me.discord}
          <span class="chip on"><Icon name="check" /> Discord linked</span>
          <button class="chip" disabled={acct.busy || me.pass === false} onclick={() => account('discordUnlink')}>Unlink</button>
        {:else}
          <button class="chip" disabled={acct.busy} onclick={() => discordSignIn(true, '', '')}><Icon name="link" /> Link Discord</button>
        {/if}
      </div>
    {/if}

    <h3>Password</h3>
    <form class="acct-form" onsubmit={changePassword}>
      {#if me.pass !== false}<input type="password" bind:value={current} aria-label="Current password" placeholder="Current password" autocomplete="current-password" />{/if}
      <input type="password" bind:value={next} aria-label="New password" placeholder="New password (10 or more)" autocomplete="new-password" maxlength="256" />
      <div class="chips-row">
        <button class="primary" type="submit" disabled={next.length < 10 || (me.pass !== false && !current) || acct.busy}>{me.pass === false ? 'Set a password' : 'Change password'}</button>
        {#if me.pass !== false}<button class="chip" type="button" disabled={!current || acct.busy} onclick={newCode}><Icon name="key-round" /> New recovery code</button>{/if}
      </div>
    </form>

    <h3>Devices</h3>
    <ul class="rs-list">
      {#each me.devices as d (d.id)}
        <li>
          <span><Icon name="smartphone" /> {d.label}{d.current ? ' (this one)' : ''}<br /><small class="hint">Last used {ago(d.last)}</small></span>
          {#if !d.current}<button class="chip" disabled={acct.busy} onclick={() => account('signOutDevice', d.id)}>Sign out</button>{/if}
        </li>
      {:else}
        <li class="empty">Loading the devices…</li>
      {/each}
    </ul>

    {#if me.access}
      <h3>Server access</h3>
      <ul class="rs-list">
        {#each me.access.builtIn as n (n)}<li><span>{n}</span><small class="hint">built in</small></li>{/each}
        {#each me.access.added as [n, by] (n)}
          <li><span>{n}{#if by}<br /><small class="hint">added by {by}</small>{/if}</span><button class="icon" aria-label={`Remove ${n}`} onclick={() => account('accessRemove', n)}><Icon name="trash-2" /></button></li>
        {/each}
      </ul>
      <form class="search" onsubmit={addName}>
        <input bind:value={allow} aria-label="Discord username to add" placeholder="Add a Discord username" autocapitalize="none" autocomplete="off" />
        <button class="primary" type="submit" disabled={allow.trim().length < 2}><Icon name="plus" /> Add</button>
      </form>
    {/if}

    <div class="rows">
      <button onclick={() => account('signOut', { everywhere: false })}><Icon name="log-out" /> Sign out</button>
      {#if !confirmingOut}
        <button onclick={() => (confirmingOut = true)}>Sign out everywhere</button>
      {:else}
        <button class="danger" onclick={() => (account('signOut', { everywhere: true }), (confirmingOut = false))}>Sign out of every device</button>
      {/if}
    </div>
  </Sheet>
{/if}

{#if signin.ask === 'addRooms' && !signin.recovery}
  <Sheet label="Add rooms to your account" onclose={() => answer('addRooms', false)}>
    <p class="confirm pad">Add this device's rooms and admin keys to this account? If not, they stay on this device only.</p>
    <Segments label="Add them?" options={[[true, 'Add them'], [false, 'Keep them here']]} pick={(v) => answer('addRooms', v)} />
  </Sheet>
{:else if signin.ask === 'removeSecrets' && !signin.recovery}
  <Sheet label="Remove from this device" onclose={() => remove(false)}>
    <p class="confirm pad">Also remove your rooms, admin keys{signin.dms ? ', direct messages and' : ' and'} jam key from this device?{signin.someStay ? " Rooms and admin keys only on this device stay, so you don't lose admin." : ''}{signin.dms ? dmsGone(signin.dmsLost) : ''}</p>
    <Segments label="Remove them?" options={[[true, 'Remove them'], [false, 'Keep them']]} pick={(v) => (v ? removeThem() : remove(false))} />
  </Sheet>
{/if}

{#if signin.ask === 'passwordDms'}
  <Question
    title="Change the password anyway?"
    text="Not all direct messages on your account could be copied to this device. Changing the password deletes them from your account, so any that aren't on one of your devices are gone for good."
    action="Change it anyway"
    onaction={() => answer('passwordAnyway', true)}
    oncancel={() => answer('passwordAnyway', false)}
  />
{/if}

{#if unsentTakes}
  {@const n = unsentTakes.length}
  <Question
    title={n === 1 ? 'Delete the unsent take?' : `Delete ${n} unsent takes?`}
    text={`${n === 1 ? '1 take on this device was' : `${n} takes on this device were`} never sent to the room. To keep one, cancel and save it from its song first.`}
    action="Delete"
    onaction={() => remove(true, unsentTakes)}
    oncancel={() => (unsentTakes = null)}
  />
{/if}

{#if signin.recovery}
  <Sheet label="Recovery code" keep onclose={() => {}}>
    <h2 class="sheet-title"><Icon name="key-round" /> Your recovery code</h2>
    <p class="hint pad">If you forget your password, this code sets a new one. It is shown once: save it somewhere safe.</p>
    <p class="recovery" data-recovery>{signin.recovery}</p>
    <div class="chips-row">
      <button class="chip" onclick={copy}><Icon name="copy" /> Copy</button>
      <button class="primary" onclick={saved}>I saved it</button>
    </div>
  </Sheet>
{/if}

<style>
  .pad { padding: 0 12px; }
  .acct-form { display: grid; gap: 8px; padding: 8px 12px; }
  .warn { color: #f0b232; margin: 4px 0; }
  .recovery { font-family: ui-monospace, monospace; font-size: 20px; letter-spacing: 2px; text-align: center; margin: 12px; overflow-wrap: anywhere; user-select: all; }
  .text-link { background: none; color: #00a8fc; min-height: var(--tap); justify-self: start; }
  .discord-btn { display: flex; align-items: center; justify-content: center; width: calc(100% - 24px); margin: 8px 12px; min-height: 52px; background: #5865f2; color: #fff; font-weight: 600; }
  h3 { padding: 0 12px; }
  .rs-list { list-style: none; margin: 0; padding: 0 12px; display: grid; gap: 4px; }
  .rs-list li { display: flex; align-items: center; justify-content: space-between; gap: 8px; min-height: var(--tap); overflow-wrap: anywhere; }
  .rs-list li > span:first-child { display: inline-flex; align-items: center; gap: 6px; }
</style>
