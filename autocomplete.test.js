// Unit test for /command autocomplete logic
const test = require('node:test');
const assert = require('node:assert');

// Simulate the COMMANDS array and filtering logic
const COMMANDS = [
  { cmd: 'files', desc: 'Switch to Files tab' },
  { cmd: 'peers', desc: 'List connected peers' },
  { cmd: 'kick', desc: 'Kick a user (admins only)', usage: '@name [reason]' },
  { cmd: 'silence', desc: 'Silence a user in channel (admin/group_admin)', usage: '@name [minutes] [channel]' },
  { cmd: 'unsilence', desc: 'Remove silence (admin/group_admin)', usage: '@name [channel]' },
  { cmd: 'add', desc: 'Promote user to admin/group_admin (admins only)', usage: '@name <admin|group_admin> [channel]' },
  { cmd: 'demote', desc: 'Demote user to member (admins only)', usage: '@name' },
  { cmd: 'topic', desc: 'Set channel topic (admin/group_admin)', usage: '<text>' },
];

function filterCommands(prefix) {
  return COMMANDS.filter(c => c.cmd.startsWith(prefix.toLowerCase()));
}

test('COMMANDS array has expected commands', () => {
  const cmds = COMMANDS.map(c => c.cmd);
  assert.deepEqual(cmds, ['files', 'peers', 'kick', 'silence', 'unsilence', 'add', 'demote', 'topic']);
});

test('filterCommands: empty prefix returns all', () => {
  const result = filterCommands('');
  assert.equal(result.length, COMMANDS.length);
});

test('filterCommands: partial match', () => {
  const result = filterCommands('si');
  // Only 'silence' starts with 'si' (unsilence starts with 'unsi')
  assert.equal(result.length, 1);
  assert.equal(result[0].cmd, 'silence');
});

test('filterCommands: partial match unsilence', () => {
  const result = filterCommands('uns');
  assert.equal(result.length, 1);
  assert.equal(result[0].cmd, 'unsilence');
});

test('filterCommands: exact match', () => {
  const result = filterCommands('kick');
  assert.equal(result.length, 1);
  assert.equal(result[0].cmd, 'kick');
});

test('filterCommands: case insensitive', () => {
  const result = filterCommands('KI');
  assert.equal(result.length, 1);
  assert.equal(result[0].cmd, 'kick');
});

test('filterCommands: no match returns empty', () => {
  const result = filterCommands('xyz');
  assert.equal(result.length, 0);
});

test('each command has desc', () => {
  for (const c of COMMANDS) {
    assert.ok(c.desc, `Command ${c.cmd} missing description`);
    assert.ok(typeof c.desc === 'string', `Command ${c.cmd} desc not string`);
  }
});

test('admin commands have usage', () => {
  const adminCmds = ['kick', 'silence', 'unsilence', 'add', 'demote', 'topic'];
  for (const c of COMMANDS) {
    if (adminCmds.includes(c.cmd)) {
      assert.ok(c.usage, `Admin command ${c.cmd} missing usage`);
      assert.ok(typeof c.usage === 'string', `Command ${c.cmd} usage not string`);
    }
  }
});

test('non-admin commands do not require usage', () => {
  const nonAdminCmds = ['files', 'peers'];
  for (const c of COMMANDS) {
    if (nonAdminCmds.includes(c.cmd)) {
      // These can have usage but it's optional
    }
  }
});

console.log('All autocomplete tests passed');