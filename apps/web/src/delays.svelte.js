// Each friend's delay (today's rtc.latency): pf-wasm reads the selected pair every 2 s; this keeps the last 2 minutes for
// the person card's graph. delay = RTT/2 + the jitter buffer (0 ms, or 60 on Smoothest) + one 10 ms packet.
import { core, callDelays } from './core.svelte.js';
import { delayOf } from './delay-math.js';

export const LOG_MS = 120000;
export const delays = $state({ now: {}, log: {} }); // by member id: { ms, relayed }, and [{ t, ms }]

export { delayOf, bars, average } from './delay-math.js';

function read() {
  const smooth = /smooth/i.test(String(core.room.call.buffer));
  const raw = callDelays();
  const now = {};
  const t = Date.now();
  for (const [id, [rtt, relayed]] of Object.entries(raw)) {
    const ms = Math.round(delayOf(rtt, smooth));
    now[id] = { ms, relayed, rtt: Math.round(rtt), buffer: smooth ? 60 : 0 };
    delays.log[id] = [...(delays.log[id] ?? []).filter((s) => t - s.t < LOG_MS), { t, ms }];
  }
  delays.now = now;
  for (const id of Object.keys(delays.log)) if (!(id in now) && !delays.log[id].some((s) => t - s.t < LOG_MS)) delete delays.log[id];
}

/** Polls while in a call; the cleanup stops and forgets. */
export function watchDelays() {
  const timer = setInterval(read, 2000);
  return () => {
    clearInterval(timer);
    delays.now = {};
    delays.log = {};
  };
}

/** The tooltip: Direct or Relayed, the delay split into its parts. */
export const tip = (d) => `${d.relayed ? 'Relayed' : 'Direct'} · ${d.ms} ms (RTT/2 ${Math.ceil(d.rtt / 2)} + buffer ${d.buffer} + packet 10)`;
