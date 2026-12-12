// Runs the room server locally (wrangler's workerd) and checks it the way the app uses it.
const test = require('node:test');
const assert = require('node:assert');
const { unstable_dev } = require('wrangler');

let worker;
test.before(async () => {
  worker = await unstable_dev('worker.js', {
    config: 'wrangler.toml', ip: '127.0.0.1', persist: false, logLevel: 'error',
    experimental: { disableExperimentalWarning: true },
  });
});
test.after(() => worker?.stop());

// A member of a room: next(type) resolves with the next message of that type.
function client(room) {
  const ws = new WebSocket(`ws://127.0.0.1:${worker.port}/room/${room}`);
  const inbox = [];
  const waiters = [];
  ws.onmessage = ({ data }) => {
    const msg = data === 'pong' ? { t: 'pong' } : JSON.parse(data);
    const i = waiters.findIndex((w) => w.t === msg.t && (!w.filter || w.filter(msg)));
    if (i >= 0) waiters.splice(i, 1)[0].res(msg); else inbox.push(msg);
  };
  const closed = new Promise((res) => { ws.onclose = res; });
  const next = (t, filter) => {
    const i = inbox.findIndex((m) => m.t === t && (!filter || filter(m)));
    if (i >= 0) return Promise.resolve(inbox.splice(i, 1)[0]);
    return new Promise((res) => waiters.push({ t, filter, res }));
  };
  const opened = new Promise((res) => { ws.onopen = res; });
  const send = async (m) => { await opened; ws.send(typeof m === 'string' ? m : JSON.stringify(m)); };
  return { ws, next, closed, send, join: (name, password) => send({ t: 'join', name, password }) };
}

test('first join sets the password; members, signaling, chat history, roster on leave, ping', async () => {
  const blank = client('band');
  await blank.join('eve', '');
  assert.match((await blank.next('error')).msg, /first person into a new room picks it/);

  const a = client('band');
  await a.join('alice', 'pw');
  const wa = await a.next('welcome');
  assert.deepEqual(wa.channels, ['general', 'random']);
  assert.equal(wa.iceServers, undefined); // no TURN secrets set

  const bad = client('band');
  await bad.join('mallory', 'nope');
  assert.equal((await bad.next('error')).msg, 'Wrong password');
  await bad.closed;

  const b = client('band');
  await b.join('bob', 'pw');
  const wb = await b.next('welcome');
  assert.notEqual(wa.id, wb.id);
  assert.deepEqual((await b.next('members')).members.map((m) => m.name), ['alice', 'bob']);

  a.send({ t: 'signal', to: wb.id, data: { description: 'offer' } });
  assert.deepEqual(await b.next('signal'), { t: 'signal', from: wa.id, data: { description: 'offer' } });

  a.send({ t: 'chat', channel: 'general', text: 'hello' });
  a.send({ t: 'chat', channel: 'nope', text: 'dropped' });
  assert.equal((await b.next('chat')).msg.text, 'hello');

  b.send({ t: 'voice', joined: true });
  let roster; // alice also has the rosters from her own and bob's joins queued
  do roster = (await a.next('members')).members; while (!roster.find((m) => m.name === 'bob')?.voice);

  b.send('ping');
  await b.next('pong');

  b.ws.close();
  assert.deepEqual((await a.next('members')).members.map((m) => m.name), ['alice']);

  const c = client('band');
  await c.join('carol', 'pw');
  assert.deepEqual((await c.next('welcome')).history.general.map((m) => m.text), ['hello']);
  a.ws.close(); c.ws.close();
});

test('rooms are separate', async () => {
  const a = client('one');
  await a.join('alice', 'pw1');
  await a.next('welcome');
  a.send({ t: 'chat', channel: 'general', text: 'only in one' });
  await a.next('chat');
  const b = client('two');
  await b.join('bob', 'pw2');
  assert.deepEqual((await b.next('welcome')).history.general, []);
  a.ws.close(); b.ws.close();
});

test('5 wrong passwords lock that address out for a minute, even with the right one', async () => {
  const owner = client('locked');
  await owner.join('owner', 'right');
  await owner.next('welcome');
  for (let i = 0; i < 5; i++) {
    const c = client('locked');
    await c.join('mallory', 'wrong');
    assert.equal((await c.next('error')).msg, 'Wrong password');
  }
  const c = client('locked');
  await c.join('mallory', 'right');
  assert.match((await c.next('error')).msg, /Too many wrong passwords/);
  owner.ws.close();
});

test('oversized and junk messages are dropped without taking the room down', async () => {
  const c = client('junk');
  await c.send('x'.repeat(300 * 1024));
  await c.closed;
  const d = client('junk');
  await d.send('not json');
  await d.send('null');
  await d.join('dan', 'pw');
  assert.ok((await d.next('welcome')).id);
  d.ws.close();
});

test('only /room/<name> is served', async () => {
  assert.equal((await fetch(`http://127.0.0.1:${worker.port}/`)).status, 404);
  assert.equal((await fetch(`http://127.0.0.1:${worker.port}/room/Bad_Name`)).status, 404);
  assert.equal((await fetch(`http://127.0.0.1:${worker.port}/room/ok`)).status, 426);
});

// ---- Role & command tests ----

test('first joiner becomes owner; roles sent in welcome', async () => {
  const a = client('roles-test');
  await a.join('alice', 'pw');
  const wa = await a.next('welcome');
  assert.equal(wa.id, 1);
  assert.deepEqual(wa.roles, { 1: 'owner' });
  assert.deepEqual(wa.channelAdmins, {});
  a.ws.close();
});

test('/kick works for admins only', async () => {
  const owner = client('kick-test');
  await owner.join('owner', 'pw');
  await owner.next('welcome');

  const admin = client('kick-test');
  await admin.join('admin', 'pw');
  await admin.next('welcome');

  const victim = client('kick-test');
  await victim.join('victim', 'pw');
  await victim.next('welcome');

  // Owner promotes admin
  owner.send({ t: 'cmd', cmd: 'add', args: ['admin', 'admin'] });
  const promoMsg = await admin.next('chat', m => m.msg.text.includes('is now an admin'));
  assert.match(promoMsg.msg.text, /is now an admin/);

  // Admin kicks victim
  admin.send({ t: 'cmd', cmd: 'kick', args: ['victim', 'bye'] });
  const kickMsg = await owner.next('chat', m => m.msg.text.includes('was kicked'));
  assert.match(kickMsg.msg.text, /victim was kicked by admin/);
  await victim.closed;

  // Non-admin cannot kick
  const member = client('kick-test');
  await member.join('member', 'pw');
  await member.next('welcome');
  member.send({ t: 'cmd', cmd: 'kick', args: ['admin'] });
  const err = await member.next('error');
  assert.equal(err.msg, 'Admins only.');

  owner.ws.close(); admin.ws.close(); member.ws.close();
});

test('/silence and /unsilence work for admins and group admins', async () => {
  const owner = client('silence-test');
  await owner.join('owner', 'pw');
  await owner.next('welcome');

  const victim = client('silence-test');
  await victim.join('victim', 'pw');
  await victim.next('welcome');

  // Owner makes victim group_admin for #general
  owner.send({ t: 'cmd', cmd: 'add', args: ['victim', 'group_admin', 'general'] });
  await owner.next('chat', m => m.msg.text.includes('group admin'));

  // Owner silences victim in #general for 5 min
  owner.send({ t: 'cmd', cmd: 'silence', args: ['victim', '5', 'general'] });
  const silenceMsg = await victim.next('chat', m => m.msg.text.includes('silenced'));
  assert.match(silenceMsg.msg.text, /victim silenced in #general for 5 min/);

  // Victim tries to chat in #general - should be rejected
  victim.send({ t: 'chat', channel: 'general', text: 'hello' });
  const err = await victim.next('error');
  assert.match(err.msg, /You are silenced in #general/);

  // But can chat in #random
  victim.send({ t: 'chat', channel: 'random', text: 'hello random' });
  const okMsg = await owner.next('chat', m => m.msg.text === 'hello random');
  assert.equal(okMsg.msg.text, 'hello random');

  // Owner unsilences
  owner.send({ t: 'cmd', cmd: 'unsilence', args: ['victim', 'general'] });
  const unsilenceMsg = await victim.next('chat', m => m.msg.text.includes('unsilenced'));
  assert.match(unsilenceMsg.msg.text, /victim unsilenced in #general/);

  // Now can chat in general
  victim.send({ t: 'chat', channel: 'general', text: 'hello again' });
  await owner.next('chat', m => m.msg.text === 'hello again');

  owner.ws.close(); victim.ws.close();
});

test('/add admin and group_admin; /demote removes all roles', async () => {
  const owner = client('demote-test');
  await owner.join('owner', 'pw');
  await owner.next('welcome');

  const alice = client('demote-test');
  await alice.join('alice', 'pw');
  await alice.next('welcome');

  // Owner adds alice as admin
  owner.send({ t: 'cmd', cmd: 'add', args: ['alice', 'admin'] });
  await owner.next('chat', m => m.msg.text.includes('is now an admin'));

  // Verify role in roster
  const bob = client('demote-test');
  await bob.join('bob', 'pw');
  const wb = await bob.next('welcome');
  assert.equal(wb.roles[2], 'admin'); // alice is id 2

  // Owner demotes alice
  owner.send({ t: 'cmd', cmd: 'demote', args: ['alice'] });
  const demoteMsg = await owner.next('chat', m => m.msg.text.includes('demoted'));
  assert.match(demoteMsg.msg.text, /alice demoted to member/);

  // Verify role gone (not in roles map = member default)
  const carol = client('demote-test');
  await carol.join('carol', 'pw');
  const wc = await carol.next('welcome');
  assert.notEqual(wc.roles[2], 'admin'); // demoted = no longer admin

  owner.ws.close(); alice.ws.close(); bob.ws.close(); carol.ws.close();
});

test('silences persist across reconnects', async () => {
  const owner = client('silence-persist');
  await owner.join('owner', 'pw');
  await owner.next('welcome');

  const victim = client('silence-persist');
  await victim.join('victim', 'pw');
  await victim.next('welcome');

  owner.send({ t: 'cmd', cmd: 'silence', args: ['victim', '10', 'general'] });
  await owner.next('chat', m => m.msg.text.includes('silenced'));

  // Victim reconnects
  victim.ws.close();
  const victim2 = client('silence-persist');
  await victim2.join('victim', 'pw');
  await victim2.next('welcome');
  // Silences not sent in welcome, but DB has them
  victim2.send({ t: 'chat', channel: 'general', text: 'test' });
  const err = await victim2.next('error');
  assert.match(err.msg, /You are silenced in #general/);

  owner.ws.close(); victim2.ws.close();
});

test('/topic works for admins and group admins', async () => {
  const owner = client('topic-test');
  await owner.join('owner', 'pw');
  await owner.next('welcome');

  const member = client('topic-test');
  await member.join('member', 'pw');
  await member.next('welcome');

  // Member cannot set topic
  member.send({ t: 'cmd', cmd: 'topic', args: ['member topic'] });
  const err = await member.next('error');
  assert.equal(err.msg, 'Admins or group admins only.');

  // Owner sets topic
  owner.send({ t: 'cmd', cmd: 'topic', args: ['owner topic'] });
  const topicMsg = await member.next('chat', m => m.msg.text.includes('Topic set'));
  assert.match(topicMsg.msg.text, /Topic set by owner: owner topic/);

  owner.ws.close(); member.ws.close();
});
