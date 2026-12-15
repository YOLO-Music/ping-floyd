// The page keeps its own copies of a few server limits (it doesn't load rules.js): check they still match.
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const path = require('path');
const vm = require('vm');
const { JAM, RIFF, NAME_COLORS, NAME_FONTS, REACTIONS } = require('./rules');

const src = (f) => fs.readFileSync(path.join(__dirname, 'renderer', f), 'utf8');
const value = (text, re) => vm.runInThisContext(`(${text.match(re)[1]})`); // the literal after `const X = `

test('renderer scripts compile together in index.html order', () => {
  require('./scripts/check-scripts');
});

test("jam.js's limits match rules.js JAM", () => {
  const jam = src('jam.js');
  assert.equal(value(jam, /\bTRACKS = (\d+)/), JAM.TRACKS);
  assert.equal(value(jam, /\bCLIPS = (\d+)/), JAM.CLIPS);
  assert.equal(value(jam, /\bLANES = (\d+)/), JAM.LANES);
  assert.equal(value(jam, /\bNOTES = (\d+)/), JAM.NOTES);
  assert.equal(value(jam, /\bSONG_NOTES = (\d+)/), JAM.SONG_NOTES);
  assert.equal(value(jam, /\bPPQ = (\d+)/), JAM.PPQ);
  assert.deepStrictEqual(value(jam, /\bSOUNDS = (\[[^\]]*\])/), JAM.SOUNDS);
  const smf = require('./renderer/smf'); // .mid import and export
  assert.deepStrictEqual([smf.SMF_PPQ, smf.SMF_NOTES], [JAM.PPQ, JAM.NOTES]);
  assert.equal(value(jam, /\bJAM_FILE_MAX = ([^;]+);/), JAM.FILE_MAX);
  assert.equal(value(jam, /\bJAM_MEMBER_MAX = ([^;]+);/), JAM.MEMBER_MAX);
  assert.deepStrictEqual(value(jam, /\bJAM_EXTS = (\[[^\]]*\])/), JAM.EXTS);
  assert.equal(value(src('jam-timeline.js'), /\bJAM_COLORS = (\[[^\]]*\])/).length, JAM.COLORS); // track colors 0–11
});

test("riff.js's length and peak count are rules.js's RIFF", () => {
  const riff = src('riff.js');
  assert.equal(value(riff, /\bRIFF_SECONDS = (\d+)/), RIFF.SECONDS);
  assert.equal(value(riff, /\bRIFF_PEAKS = (\d+)/), RIFF.PEAKS);
});

test("jam-pass.js's and pf-host's caps on the pieces a song plays are rules.js's JAM.SEGMENTS; pf-host's tracks JAM.TRACKS", () => {
  assert.equal(require('./renderer/jam-pass').PIECES, JAM.SEGMENTS);
  const cpp = fs.readFileSync(path.join(__dirname, 'native-monitor/engine/pf-host.cpp'), 'utf8');
  assert.equal(Number(cpp.match(/\+\+clips > (\d+)\) return "(\d+) clips at most"/)?.[1]), JAM.SEGMENTS);
  assert.equal(Number(cpp.match(/MAX_TRACKS = (\d+)/)?.[1]), JAM.TRACKS);
});

test("people.js's name colors and fonts are rules.js's keys, chat.js's reactions rules.js's list", () => {
  const people = src('people.js');
  assert.deepStrictEqual(value(src('chat.js'), /\bREACTIONS = (\[[^\]]*\])/), REACTIONS);
  assert.deepStrictEqual(Object.keys(value(people, /\bNAME_COLORS = (\{[^}]*\})/)), NAME_COLORS);
  assert.deepStrictEqual(Object.keys(value(people, /\bNAME_FONTS = (\{[^}]*\})/)), NAME_FONTS);
});

test("direction overrides (U+202A–202E, U+2066–2069) leave names (both servers' nameFrom) and files.js's file names alike", () => {
  const { nameFrom } = require('./rules');
  const unBidi = value(src('files.js'), /\bconst unBidi = (\(s\) => [^\n]+);/);
  assert.equal(nameFrom('ann‮gpj.exe'), 'ann gpj.exe');
  assert.equal(unBidi('photo‮gpj.exe'), 'photogpj.exe');
  for (let c = 0x2000; c <= 0x206f; c++) { // the same characters go in both
    const s = `a${String.fromCodePoint(c)}b`;
    assert.equal(unBidi(s) !== s, nameFrom(s) !== s, c.toString(16));
  }
  assert.equal(unBidi('‪‫‬‭‮⁦⁧⁨⁩'), '');
});
