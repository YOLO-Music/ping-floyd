// What's half-typed in each conversation: the text, the reply and the edit, so a channel switch, the call view or a
// reload loses nothing. Channels' are saved on this device for 7 days (today's chat-send.ts); a DM is never stored, so
// its draft lives as long as the page.
import { untrack } from 'svelte';
import { core, session, put } from './core.svelte.js';

const AGE = 7 * 864e5;
function read() {
  try {
    return Object.fromEntries(Object.entries(JSON.parse(localStorage.drafts ?? '{}')).filter(([, d]) => d?.at > Date.now() - AGE));
  } catch {
    return {};
  }
}
const drafts = $state(read());
// a DM's goes by its conversation, whichever room we're in, and is only its writer's
const key = (conv) => (conv.startsWith('dm:') ? `${core.account.signedIn?.user ?? ''} ${conv}` : `${session.url} ${conv}`);

export const draftOf = (conv) => drafts[key(conv)];

export function keepDraft(conv, { text, reply, editing }) {
  untrack(() => {
    const k = key(conv);
    const next = text || reply || editing ? JSON.stringify({ text, reply, editing }) : null;
    const d = drafts[k];
    if (next === (d ? JSON.stringify({ text: d.text, reply: d.reply, editing: d.editing }) : null)) return;
    if (next) drafts[k] = { ...JSON.parse(next), at: Date.now() };
    else delete drafts[k];
    save();
  });
}
const save = () => put('drafts', JSON.stringify(Object.fromEntries(Object.entries(drafts).filter(([k]) => !k.includes(' dm:')))));

/** A renamed channel's draft follows it (an earlier channel's under the new name is dropped). */
export function renameDraft(from, to) {
  untrack(() => {
    const d = drafts[key(from)];
    delete drafts[key(from)];
    delete drafts[key(to)];
    if (d) drafts[key(to)] = d;
    save();
  });
}
