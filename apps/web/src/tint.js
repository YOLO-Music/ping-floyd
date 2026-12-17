// A person's colour (profiles.ts `colorOf`, the same hash on every device), or the one they chose, for a tile's tint.
const COLORS = ['#5865f2', '#3ba55c', '#e67e22', '#ed4245', '#eb459e', '#9b59b6', '#1abc9c', '#f0b232'];
const NAMED = { red: '#ff7b7b', orange: '#ff9f43', gold: '#f5c542', lime: '#a3e635', green: '#4ade80', teal: '#2dd4bf', sky: '#38bdf8', blue: '#7fa7ff', violet: '#b69bff', purple: '#d68cff', pink: '#ff7eb6', silver: '#c7ccd4' };
export function colorOf(m) {
  if (NAMED[m.profile?.color]) return NAMED[m.profile.color];
  let h = 7;
  for (const c of m.name) h = (Math.imul(h, 31) + c.codePointAt(0)) >>> 0;
  return COLORS[h % COLORS.length];
}
