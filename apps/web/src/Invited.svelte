<script>
  // Someone invited you to a room: a card over the page, never a dialog. It comes from someone else, so it takes no focus.
  // And the question for a guest, who needs a link instead.
  import { core, session, titleOf } from './core.svelte.js';
  import { inviting, isIn, isBlocked, answered, setBlocked } from './inviting.svelte.js';
  import { copyInvite } from './invite.svelte.js';
  import Question from './ui/Question.svelte';
  let { onaccept } = $props();
  const c = $derived(inviting.cards.find((c) => !core.inbox.off && !isBlocked(c.who) && !isIn(c.room)));
</script>

{#if c}
  <div class="invited" role="group" aria-label="Invite">
    <p role="status"><b>{c.name} invites you to {titleOf(c.room)}</b><br /><span class="hint">You can join without a password.</span></p>
    <div class="chips-row">
      <button class="primary" onclick={() => { const { room } = c; answered(room); onaccept(room); }}>Accept</button>
      <button onclick={() => answered(c.room)}>Decline</button>
      <button onclick={() => setBlocked(c.who, c.name, true)}>Block invites from {c.name}</button>
    </div>
  </div>
{/if}

{#if inviting.link}
  {@const l = inviting.link}
  {@const mine = l.room === session.address}
  <Question
    text={mine ? l.text : `${l.text} Open that room to copy one.`}
    action={mine ? 'Copy invite link' : 'OK'}
    danger={false}
    onaction={() => { inviting.link = null; if (mine) copyInvite(); }}
    oncancel={() => (inviting.link = null)}
  />
{/if}

<style>
  .invited { position: fixed; right: 16px; bottom: 80px; z-index: 5; width: min(340px, calc(100vw - 32px)); box-sizing: border-box; padding: 12px; border-radius: 8px; background: var(--bg-2, #2b2d31); border: 1px solid var(--raised); box-shadow: 0 4px 16px rgba(0, 0, 0, 0.3); overflow-wrap: anywhere; }
  .invited p { margin: 0 0 8px; }
  .invited .hint { padding: 0; }
  .invited .chips-row { padding: 0; }
  @media (max-width: 700px) {
    .invited { bottom: auto; top: calc(64px + env(safe-area-inset-top)); }
    .invited button { min-height: var(--tap); }
  }
</style>
