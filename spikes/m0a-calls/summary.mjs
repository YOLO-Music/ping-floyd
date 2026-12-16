// Averages each results/*.log over seconds 5+ (after NetEq and AEC settle).
import fs from 'node:fs';
const avg = (xs) => (xs.length ? +(xs.reduce((a, b) => a + b, 0) / xs.length).toFixed(1) : null);
for (const f of fs.readdirSync('results').filter((f) => f.endsWith('.log'))) {
  const rows = fs.readFileSync('results/' + f, 'utf8').split('\n').filter((l) => l.startsWith('{')).map((l) => JSON.parse(l));
  const ch = rows.filter((r) => r.chrome?.t >= 5).map((r) => r.chrome);
  const rx = rows.filter((r) => r.rust_rx?.t >= 5).map((r) => r.rust_rx);
  const send = rows.find((r) => r.rust_send)?.rust_send;
  console.log(JSON.stringify({
    run: f.replace('.log', ''),
    chrome: { rms_db: avg(ch.map((c) => c.rms_db)), bin440_db: avg(ch.map((c) => c.bin440_db)), bin880_db: avg(ch.map((c) => c.bin880_db)),
      rx_kbps: avg(ch.map((c) => c.rx_kbps).filter(Number.isFinite)), jb_ms: avg(ch.map((c) => c.jb_ms).filter(Number.isFinite)),
      concealed_pct: ch.at(-1)?.concealed_pct, rtt_ms: avg(ch.map((c) => c.rtt_ms).filter(Number.isFinite)) },
    rust: { rms_db: avg(rx.map((r) => r.rms_db)), tone880_db: avg(rx.map((r) => r.tone880_db)), jb_delay_ms: rx.at(-1)?.stats?.jb_delay_ms,
      jb_target_ms: rx.at(-1)?.stats?.jb_target_ms, jb_min_ms: rx.at(-1)?.stats?.jb_min_ms, frames_per_s: avg(rx.map((r) => r.frames)) },
    send,
  }));
}
