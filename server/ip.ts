// lockoutKey: one copy in rules.js, which host.ts uses too (IPv6 /64 for global addresses, IPv4 and ::ffff: IPv4 per address)
export { lockoutKey } from '../shared/rules.ts';

// Both servers' fails tables (lockouts, rations) keep `until`: a lockout's or window's end, else when the row was last
// touched. Now and then (1 in 50; SWEEP_ODDS var: tests) rows past it by FAILS_KEEP_MS go, so a flood of addresses can't
// grow the table for ever, at a few rows written per sweep. o: the Durable Object (its sql and env).
const FAILS_KEEP_MS = 3600000;
export function sweepFails(o) {
  if (Math.random() * (Number(o.env.SWEEP_ODDS) || 50) >= 1) return;
  o.sql('DELETE FROM fails WHERE until < ?', Date.now() - (Number(o.env.FAILS_KEEP_MS) || FAILS_KEEP_MS));
}
