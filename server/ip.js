// Who a password guess comes from, for the lockout: the address, or for IPv6 its /64 network. One home or phone line
// gets a whole /64 (2^64 addresses), so locking out single IPv6 addresses would allow endless guesses.
export function lockoutKey(ip) {
  if (!ip.includes(':')) return ip;
  const [head, tail] = ip.split('::');
  const h = head ? head.split(':') : [], t = tail ? tail.split(':') : [];
  const groups = tail === undefined ? h : [...h, ...Array(Math.max(0, 8 - h.length - t.length)).fill('0'), ...t];
  return `${groups.slice(0, 4).map((g) => (parseInt(g, 16) || 0).toString(16)).join(':')}::/64`;
}

// Both servers' fails tables (lockouts, rations) keep `until`: a lockout's or window's end, else when the row was last
// touched. Now and then (1 in 50; SWEEP_ODDS var: tests) rows past it by FAILS_KEEP_MS go, so a flood of addresses can't
// grow the table for ever, at a few rows written per sweep. o: the Durable Object (its sql and env).
const FAILS_KEEP_MS = 3600000;
export function sweepFails(o) {
  if (Math.random() * (Number(o.env.SWEEP_ODDS) || 50) >= 1) return;
  o.sql('DELETE FROM fails WHERE until < ?', Date.now() - (Number(o.env.FAILS_KEEP_MS) || FAILS_KEEP_MS));
}
