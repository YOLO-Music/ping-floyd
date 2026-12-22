// The song's notes as the timeline and the Notes list share them (#1168, #836). Where a note sits and whether it shows
// follow the desktop app (`Song::pin_of` and `note_drawn` in views/jam).
import { core, send, put } from './core.svelte.js';
import { player, seek } from './jam-play.svelte.js';

export const RATE = 48000;
// Show notes is this device's; `peek` is the bar a chat link just led to, whose notes show although notes are hidden.
export const notesView = $state({ hidden: localStorage.jamHideNotes === 'on', peek: null }); // { song, bar }
export function toggleNotes() {
  notesView.hidden = !notesView.hidden;
  notesView.peek = null;
  put('jamHideNotes', notesView.hidden ? 'on' : 'off');
}
// a computer's side panel beside the timeline: 'notes', 'chat', 'lyrics' or closed (''), kept on this device
export const sidePanel = $state({ tab: localStorage.jamSide ?? 'notes' });
export const showSide = (tab) => ((sidePanel.tab = tab), put('jamSide', tab));
// the Notes panel's box and its delete question, which a pin's sheet also sets
export const noteBox = $state({ mode: { k: 'new' }, text: '', dropping: null }); // mode: new | reply | edit | rename, with the id

export const barOf = (song, samples) => Math.floor(samples / ((RATE * 60) / (song.bpm || 120)) / (song.beats || 4)) + 1;
export const pings = (t) => !!core.jam.me && t.toLowerCase().includes(`@${core.jam.me.toLowerCase()}`);
export const pingsMe = (n) => pings(n.text) || (n.replies ?? []).some((r) => pings(r.text));

/** The song's notes, each with its place on the timeline (`from`, samples) and its lane (`track`'s index, or null). A
 * region's note counts from the region's start and follows it; one with a track stays at its time there. */
export function songNotes(song) {
  return (song.comments ?? []).map((c) => {
    let lane = null,
      from = c.at ?? 0;
    song.tracks.forEach((t, i) => {
      const clip = c.clip !== undefined && t.clips?.find((k) => k.id === c.clip);
      if (clip) (lane = i), (from = clip.start + (c.at ?? 0));
    });
    if (lane === null && c.track !== undefined) {
      const i = song.tracks.findIndex((t) => t.id === c.track);
      if (i >= 0) lane = i;
    }
    return { ...c, from, lane, mine: (song.mine ?? []).includes(c.id) };
  });
}
/** Whether the timeline draws it. */
export const drawn = (song, n) =>
  !notesView.hidden || (!n.done && pingsMe(n)) || (notesView.peek?.song === song.id && notesView.peek.bar === barOf(song, n.from));

export const op = (o) => send('jam', { Op: o });
export const share = (song, id, what, samples) => send('sendChat', { channel: `jam:${id}`, text: `📍 ${what} in “${song.name}” jam:${id}@${barOf(song, samples)}` });
export const jump = (n) => seek(n.from / RATE);
export const here = () => Math.round(player.pos * RATE);
