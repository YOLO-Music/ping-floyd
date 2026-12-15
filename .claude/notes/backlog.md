# Backlog

Moved from `.claude/CLAUDE.md` by `scripts/docs-split.js`; long lines since split one sentence per line by `scripts/docs-wrap.js`. Read the map in CLAUDE.md for which notes cover which files.

## Backlog / ideas discussed (not started)
- Code signing (removes OS warnings). Optional Cloudflare rate-limiting rule on ping.shittydev.com (dashboard; wrangler's login can't). LiveKit SFU past ~4 viewers (mesh upload scales per viewer).
- Jamming: WebRTC voice can't get under ~40 ms one-way, measured (2026-12-13, `npm run latency`: 32–52 ms, median ~44, between two copies on one PC in either mode, plus sound cards and half the ping; with 3% loss and 30 ms jitter ~80 ms).
  Nothing in the browser API lowers it (history.md).
  For playing in time, the recommendation is SonoBus/JackTrip/Jamulus alongside the app.
  A friend suggested delaying everyone to the longest path.
  That's possible via `RTCRtpReceiver.jitterBufferTarget`, but it only aligns remote players with each other and doesn't remove lag; NINJAM-style one-bar delay is the musical version.
- Name: "Ping Floyd" parodies a band name. Fine privately; rename before any public release.
