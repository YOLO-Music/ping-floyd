// Every saved room live in the background (renderer/rooms-live.ts, #543): which rooms get a lite socket, the tally behind the
// rail's pill and count, the alerts, the reconnect, and the close on forget or refusal. Run in a vm with fake sockets.
const test = require('node:test');
const assert = require('node:assert');
const vm = require('vm');
const rules = require('../shared/rules.ts');
const { alertOf, muteOn, pingsOf } = require('../renderer/alerts.ts');

function page({ rooms = ['band', 'here', 'quiet'], fine = true } = {}) {
  const sockets = [],
    timers = [],
    cues = [],
    toasts = [],
    peeked = new Map(),
    storage = { name: 'bob', 'seen:wss://x/room/band': JSON.stringify({ general: 100 }) };
  class WebSocket {
    constructor(url) {
      Object.assign(this, { url, readyState: 0, sent: [], closed: false });
      sockets.push(this);
    }
    send(d) {
      this.sent.push(d);
    }
    close() {
      this.closed = true;
      this.readyState = 3;
    }
  }
  const ctx = {
    rules,
    alertOf,
    muteOn,
    pingsOf,
    WebSocket,
    localStorage: storage,
    identityFor: async () => null,
    roomOwnerKey: async (k) => `own:${k}`,
    playCue: (k) => cues.push(k),
    away: () => true,
    toast: (title, body) => toasts.push(`${title} | ${body}`),
    SERVER: 'wss://x',
    desktop: false,
    isRoom: () => true,
    keyFor: (a) => `key:${a}`,
    roomId: (a) => a,
    state: { joined: true, address: 'here', deafened: false },
    urlFor: (a) => `wss://x/room/${a}`,
    ownerKey: () => 'k1',
    ownerKeysOld: () => [],
    savedRoom: (a) => ({ address: a, password: `pw-${a}` }),
    savedRooms: () => rooms.map((address) => ({ address, password: '' })),
    parsed: (k) => (storage[k] ? JSON.parse(storage[k]) : null),
    peeked,
    readIn: (u, reads) => {
      const local = storage[`seen:${u}`] ? JSON.parse(storage[`seen:${u}`]) : null; // as rooms.ts's
      return local || reads ? { ...local, ...rules.newerReads(local, reads) } : null;
    },
    renderRail: () => {},
    roomLevels: () => () => 'mentions',
    switchRoom: () => {},
    matchMedia: () => ({ matches: fine }),
    window: {},
    setTimeout: (fn, ms) => timers.push({ fn, ms }),
    clearTimeout: () => {},
    setInterval: () => 1,
    clearInterval: () => {},
    Date
  };
  const mod = vm.runInNewContext(`${require('./classic')('rooms-live.js')}\n({ live, liveSync, tally, mentionsAfter, LIVE_MAX })`, ctx);
  const msg = (ws, m) => ws.onmessage({ data: JSON.stringify(m) });
  return {
    ...mod,
    ctx,
    sockets,
    timers,
    cues,
    toasts,
    peeked,
    storage,
    msg,
    set rooms(r) {
      rooms = r;
    }
  };
}

test('rooms-live: every saved room but this one gets a lite join (its password, since what was seen); phones none', async () => {
  const p = page();
  p.liveSync();
  assert.deepEqual(
    p.sockets.map((s) => s.url),
    ['wss://x/room/band', 'wss://x/room/quiet']
  );
  const band = p.sockets[0];
  band.readyState = 1;
  await band.onopen();
  const join = JSON.parse(band.sent[0]);
  assert.deepEqual([join.t, join.lite, join.password, join.name, join.ownerKey], ['join', { since: { general: 100 } }, 'pw-band', 'bob', 'own:k1']);
  p.liveSync(); // again: nothing new
  assert.equal(p.sockets.length, 2);
  const phone = page({ fine: false });
  phone.liveSync();
  assert.equal(phone.sockets.length, 0);
  const many = page({ rooms: ['here', ...Array.from({ length: 12 }, (_, i) => `r${i}`)] });
  many.liveSync();
  assert.equal(many.sockets.length, many.LIVE_MAX);
});

test("rooms-live: the welcome's unread and live messages make the rail's entry; a mention counts and pings, others don't", () => {
  const p = page();
  p.liveSync();
  const band = p.sockets[0];
  p.msg(band, {
    t: 'welcome',
    id: 7,
    lite: true,
    channels: ['general', 'gear'],
    latest: { general: 150 },
    history: { general: [{ channel: 'general', ts: 150, from: 3, name: 'ann', text: 'hey @bob' }] }
  });
  assert.deepEqual(JSON.parse(JSON.stringify(p.peeked.get('band'))), { latest: { general: 150 }, mentions: { general: 1 } });
  assert.deepEqual(p.cues, []); // history: counted, never a sound
  p.msg(band, { t: 'chat', msg: { channel: 'gear', ts: 200, from: 3, name: 'ann', text: 'new amp' } });
  assert.equal(p.peeked.get('band').latest.gear, 200);
  assert.deepEqual(p.cues, []); // not for us at Only @mentions
  p.msg(band, { t: 'chat', msg: { channel: 'gear', ts: 210, from: 3, name: 'ann', text: '@everyone look' } });
  p.msg(band, { t: 'chat', msg: { channel: 'gear', ts: 220, from: 7, name: 'bob', text: '@bob me' } }); // our own
  assert.deepEqual(JSON.parse(JSON.stringify(p.peeked.get('band').mentions)), { general: 1, gear: 1 });
  assert.deepEqual(p.cues, ['message']);
  assert.deepEqual(p.toasts, ['ann in band · #gear | @everyone look']);
  p.msg(band, { t: 'chat', msg: { channel: 'song:1', ts: 230, from: 3, name: 'ann', text: '@bob' } }); // a song's chat: not a channel
  assert.equal(p.peeked.get('band').latest['song:1'], undefined);
  // read there on another device (#744): the mentions before it stop counting
  p.msg(band, { t: 'read', reads: { general: 160 } });
  assert.deepEqual(JSON.parse(JSON.stringify(p.peeked.get('band').mentions)), { gear: 1 });
  assert.deepEqual(JSON.parse(JSON.stringify(p.mentionsAfter({ a: [1, 5, 9] }, { a: 5 }))), { a: 1 });
});

test('rooms-live: a dropped socket comes back after 1, 2, 4 … s; a refusal or a forget closes it for good', () => {
  const p = page();
  p.liveSync();
  const [band, quiet] = p.sockets;
  band.onclose();
  band.onclose(); // a stale close: once only
  assert.deepEqual(
    p.timers.map((t) => t.ms),
    [1000]
  );
  p.timers[0].fn();
  assert.equal(p.sockets.length, 3); // band again
  p.sockets[2].onclose();
  assert.equal(p.timers[1].ms, 2000);
  p.timers[1].fn();
  p.msg(p.sockets[3], { t: 'welcome', id: 1, channels: [], latest: {} }); // back: the next drop starts at 1 s again
  p.sockets[3].onclose();
  assert.equal(p.timers[2].ms, 1000);
  // refused (a changed password): closed, not retried, and not reopened by the next sync (the peek has it)
  p.msg(quiet, { t: 'error', msg: 'Wrong password' });
  assert.ok(quiet.closed && !p.live.has('quiet'));
  quiet.onclose();
  p.liveSync();
  assert.ok(!p.sockets.slice(4).some((s) => s.url.endsWith('/quiet')));
  // forgotten: closed, no reconnect
  p.timers[2].fn();
  const again = p.sockets.at(-1);
  p.rooms = ['here'];
  p.liveSync();
  assert.ok(again.closed && !p.live.size);
  const n = p.timers.length;
  again.onclose();
  assert.equal(p.timers.length, n);
});
