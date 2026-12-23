// Today's member list groups (renderer/people.ts renderMembers): Online (signed in), Guests (pf-core's `guest`) and
// Offline (Invisible ones here first, then accounts seen before, last seen first); an empty group hides. pf-core has
// already made an account's devices one row.
const gone = (p) => p.presence === 'invisible';

export function memberGroups(members, offline) {
  const shown = members.filter((m) => !gone(m));
  const here = new Set(members.map((m) => m.who)); // a friend still shown is never Offline too
  return [
    ['Online', shown.filter((m) => !m.guest)],
    ['Guests', shown.filter((m) => m.guest)],
    ['Offline', [...members.filter(gone), ...offline.filter((o) => !here.has(o.who)).sort((a, b) => b.seen - a.seen).slice(0, 100)]]
  ].filter(([, rows]) => rows.length);
}
