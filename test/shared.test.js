// The page keeps its own copies of a few server limits (it doesn't load rules.js): check they still match.
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const path = require('path');
const vm = require('vm');
const { JAM, RIFF, FILE_KEEP_MAX, NAME_COLORS, NAME_FONTS, REACTIONS, SEND, nonceOf } = require('../shared/rules');

const src = (f) => fs.readFileSync(path.join(__dirname, '../renderer', f), 'utf8').replace(/\r\n/g, '\n'); // a Windows checkout has CRLF: the regexes below match \n
const value = (text, re) => vm.runInThisContext(`(${text.match(re)[1]})`); // the literal after `const X = `

test('renderer scripts compile together in index.html order', () => {
  require('../scripts/check-scripts');
});
// icons, ids and the documented script order (scripts/check-scripts.js)
for (const [name, check] of Object.entries(require('../scripts/check-scripts').checks)) test(`renderer names: ${name}`, check);

test('a11y: a clickable li needs a `keyboard: …` note in its statement, on one line or split (Prettier)', () => {
  const { clickableLis } = require('../scripts/check-scripts');
  assert.deepEqual(clickableLis('  li.onclick = () => go(p); // keyboard: Enter'), []);
  assert.deepEqual(clickableLis('  li.onclick = () => go(p);'), ['li.onclick = () => go(p);']);
  const split = (note) => ['  li.onclick = (e) => {', '    go(e);', `  };${note}`, '  other(); // keyboard: not this one'].join('\n');
  assert.deepEqual(clickableLis(split(' // keyboard: its Go button')), []);
  assert.deepEqual(clickableLis(split('')), ['li.onclick = (e) => {']);
  assert.deepEqual(clickableLis("  li.addEventListener('click', () => {\n    go();\n  });"), ["li.addEventListener('click', () => {"]);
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
  const smf = require('../renderer/smf'); // .mid import and export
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

test("files.js's cap on a file kept in the room's Drive is rules.js's FILE_KEEP_MAX", () => {
  assert.equal(value(src('files.js'), /\bKEEP_MAX = ([^;]+);/), FILE_KEEP_MAX);
});

test("jam-pass.js's and pf-host's caps on the pieces a song plays are rules.js's JAM.SEGMENTS; pf-host's tracks JAM.TRACKS", () => {
  assert.equal(require('../renderer/jam-pass').PIECES, JAM.SEGMENTS);
  const cpp = fs.readFileSync(path.join(__dirname, '../native/engine/pf-host.cpp'), 'utf8');
  assert.equal(Number(cpp.match(/\+\+clips > (\d+)\) return "(\d+) clips at most"/)?.[1]), JAM.SEGMENTS);
  assert.equal(Number(cpp.match(/MAX_TRACKS = (\d+)/)?.[1]), JAM.TRACKS);
});

test("people.js's name colors and fonts are rules.js's keys, chat.js's reactions rules.js's list", () => {
  const people = src('people.js');
  assert.deepStrictEqual(value(src('chat.js'), /\bREACTIONS = (\[[^\]]*\])/), REACTIONS);
  assert.equal(value(src('chat.js'), /\bSEND = (\d+)/), SEND); // a join's history size: under it the channel's start shows
  assert.deepStrictEqual(Object.keys(value(people, /\bNAME_COLORS = (\{[^}]*\})/)), NAME_COLORS);
  assert.deepStrictEqual(Object.keys(value(people, /\bNAME_FONTS = (\{[^}]*\})/)), NAME_FONTS);
});

// Values the page and main (or the stylesheet, or pf-host) each spell out: one exported copy where both can load it,
// else checked here
test("Export's cap is export-file.js's MAX; the jam heads' width is style.css's --head", () => {
  const RATE = value(src('jam.js'), /\bRATE = (\d+)/);
  assert.equal(vm.runInNewContext(src('jam-export.js').match(/\bEXPORT_MAX = ([^;]+);/)[1], { RATE }), require('../desktop/export-file').MAX);
  assert.equal(`${value(src('jam.js'), /\bHEAD_W = (\d+)/)}px`, src('style.css').match(/--head: (\d+px)/)[1]);
});

test("native-pick.js's GUITARS is pf-host's strip cap, BUFFERS presets.js's range; mixer.js's DAW steps are for DAWS it knows", () => {
  const { GUITARS, BUFFERS, DAWS } = require('../renderer/native-pick');
  const cpp = fs.readFileSync(path.join(__dirname, '../native/engine/pf-host.cpp'), 'utf8');
  assert.match(cpp, /list->size\(\) > Jam::MAX_TRACKS\) return "list must hold 1-(\d+) strips"/);
  assert.equal(Number(cpp.match(/MAX_TRACKS = (\d+)/)[1]), GUITARS);
  // presets.js (the Worker imports it too) keeps a range: a scene's buffer outside BUFFERS opens at BUFFERS[0] (openArgs)
  assert.deepStrictEqual(value(src('presets.js'), /\bNATIVE = (\{[^}]*\})/).buffer, [Math.min(...BUFFERS), Math.max(...BUFFERS)]);
  const steps = vm.runInNewContext(`${src('mixer.js').match(/\bDAW_STEPS = (\(\(mac\) => \{[\s\S]*?\n\}\))\(DRIVER/)[1]}(false)`);
  const names = DAWS.map(([name]) => name);
  for (const k of Object.keys(steps)) assert.ok(names.includes(k), `${k} is in DAWS`);
});

test("every emoji in the picker's list (renderer/emoji.js) is one the servers take as a reaction, and the quick picks are in it", () => {
  const { reactionOk } = require('../shared/rules');
  const all = require('../renderer/emoji').flatMap(([, list]) => list.split('|').map((s) => s.split(' ')[0]));
  assert.ok(all.length > 1500, `${all.length}`);
  assert.deepStrictEqual(
    all.filter((e) => !reactionOk(e)),
    []
  );
  assert.deepStrictEqual(
    REACTIONS.filter((e) => !all.includes(e)),
    []
  );
});

test("admin.js's cap on a room emoji's picture is rules.js's", () => {
  assert.equal(value(src('admin.js'), /\bEMOJI_PIC_MAX = (\d+)/), require('../shared/rules').EMOJI_PIC_MAX);
});

test("status: rules.js's DAW_NAMES are native-pick.js's DAWS (the only activities); statusOf keeps only valid parts", () => {
  const { DAW_NAMES, STATUS_MAX, statusOf } = require('../shared/rules');
  assert.deepStrictEqual(
    DAW_NAMES,
    require('../renderer/native-pick').DAWS.map(([name]) => name)
  );
  assert.equal(src('index.html').match(/id="us-status" maxlength="(\d+)"/)[1], String(STATUS_MAX)); // the field's cap
  assert.deepStrictEqual(statusOf({ status: ' 🎸 tracking\nvocals‮ ', presence: 'idle', activity: 'Reaper' }), { status: '🎸 tracking vocals', presence: 'idle', activity: 'Reaper' });
  assert.deepStrictEqual(statusOf({ status: 5, presence: 'invisible', activity: 'chrome.exe' }), {}); // junk: left out
  assert.deepStrictEqual([statusOf(null), statusOf('x'), statusOf({ status: '   ' })], [{}, {}, {}]);
  assert.equal([...statusOf({ status: '𝄞'.repeat(200) }).status].length, STATUS_MAX); // capped by characters
});

// Read by script, so a message or IPC channel added on one side only fails here instead of doing nothing at run time.
const file = (f) => fs.readFileSync(path.join(__dirname, '..', f), 'utf8');
const names = (text, re) => new Set([...text.matchAll(re)].map((m) => m[1]));
const minus = (a, b) => [...a].filter((x) => !b.has(x)).sort();

test('both room servers handle the same socket messages, but for the declared differences', () => {
  const kinds = (f) => names(file(f), /msg\.t [!=]== '(\w+)'/g); // the message types each one's switch takes
  const dos = (f) => names(file(f), /(?:(?<!typeof )msg\.do [!=]== |case )'(\w+)'/g); // admin and jam requests
  const host = kinds('desktop/host.js'),
    worker = kinds('server/worker.ts');
  assert.ok(host.size > 15 && worker.has('join'), 'the patterns still find the switches');
  // worker only: drive (a room's Google Drive: status, link, unlink), a jam take uploaded to it (do: 'uploaded'), and a
  // chat file stored in the room (do: 'file', #642: a self-hosted room sends no welcome.fileMax, so its apps never ask);
  // leave (#610: forget the account), since a host remembers no accounts (it checks no identities yet, #549)
  assert.deepStrictEqual({ host: minus(host, worker), worker: minus(worker, host) }, { host: [], worker: ['drive', 'leave'] });
  assert.deepStrictEqual({ host: minus(dos('desktop/host.js'), dos('server/worker.ts')), worker: minus(dos('server/worker.ts'), dos('desktop/host.js')) }, { host: [], worker: ['file', 'uploaded'] });
});

test('IPC: every channel preload.js uses has a main-side handler, and every event main sends, a preload listener', () => {
  const preload = file('desktop/preload.js'),
    main = ['desktop/main.js', 'desktop/native-host.js', 'desktop/jam-files.js'].map(file).join('\n');
  const asks = names(preload, /(?:\bcall|ipcRenderer\.(?:invoke|send))\('([\w-]+)'/g);
  const handled = names(main, /\b(?:ipcMain|ipc)\.(?:handle|on)\('([\w-]+)'/g);
  const heard = names(preload, /ipcRenderer\.on\('([\w-]+)'/g);
  const sent = names(main, /\.(?:send|postMessage)\('([\w-]+)'/g);
  assert.ok(asks.size > 20 && sent.size > 4, 'the patterns still find the channels');
  assert.deepStrictEqual({ unhandled: minus(asks, handled), unused: minus(handled, asks) }, { unhandled: [], unused: [] });
  assert.deepStrictEqual({ unheard: minus(sent, heard), neverSent: minus(heard, sent) }, { unheard: [], neverSent: [] });
});

test("main.js's UPDATES is package.json's build.publish.url (electron-builder drops `build` from the packed copy)", () => {
  assert.equal(value(file('desktop/main.js'), /\bUPDATES = ('[^']*')/), require('../package.json').build.publish.url);
});

test("direction overrides (U+202A–202E, U+2066–2069) leave names (both servers' nameFrom) and files.js's file names alike", () => {
  const { nameFrom } = require('../shared/rules');
  const unBidi = value(src('files.js'), /\bconst unBidi = (\(s\) => [^\n]+);/);
  assert.equal(nameFrom('ann‮gpj.exe'), 'ann gpj.exe');
  assert.equal(unBidi('photo‮gpj.exe'), 'photogpj.exe');
  for (let c = 0x2000; c <= 0x206f; c++) {
    // the same characters go in both
    const s = `a${String.fromCodePoint(c)}b`;
    assert.equal(unBidi(s) !== s, nameFrom(s) !== s, c.toString(16));
  }
  assert.equal(unBidi('‪‫‬‭‮⁦⁧⁨⁩'), '');
});

test('nonceOf: a short [\\w-] string echoed back to its sender, anything else none', () => {
  assert.deepEqual(nonceOf({ nonce: 'ab-12_x' }), { nonce: 'ab-12_x' });
  for (const nonce of [undefined, '', 'x'.repeat(65), '<b>', 5, { toString: 1 }]) assert.deepEqual(nonceOf({ nonce }), {});
});

test("people.js peopleOf (#560): one account's devices are one row (us if one is), in voice, admin or active if any is; guests a row each", () => {
  const peopleOf = vm.runInThisContext(`(${src('people.js').match(/function peopleOf[\s\S]*?\n}\n/)[0]})`);
  const ann = 'a:11111111-1111-1111-1111-111111111111';
  const rows = peopleOf(
    [
      { id: 1, name: 'ann', who: ann, device: 'Mac app', voice: false, admin: false, presence: 'idle' },
      { id: 2, name: 'bob', who: 'g:0123456789abcdef', voice: false, admin: false },
      { id: 3, name: 'ann', who: ann, device: 'Windows app', voice: 'lounge', admin: true },
      { id: 4, name: 'cat', who: 'g:0123456789abcdef', voice: false, admin: false }, // a guest's who never merges
      { id: 5, name: 'dan', voice: false, admin: false } // an older app: no who
    ],
    3
  );
  assert.deepStrictEqual(
    rows.map((r) => [r.id, r.name, r.voice, r.admin, r.presence, r.devices]),
    [
      [3, 'ann', 'lounge', true, undefined, ['Mac app', 'Windows app']],
      [2, 'bob', false, false, undefined, []],
      [4, 'cat', false, false, undefined, []],
      [5, 'dan', false, false, undefined, []]
    ]
  );
  assert.equal(
    peopleOf(
      [
        { id: 1, who: ann, presence: 'dnd' },
        { id: 3, who: ann, presence: 'idle' }
      ],
      9
    )[0].presence,
    'dnd'
  ); // away on every device: the first's
});

test('publicPage: the links and redirects the room server may fetch for a GIF: https, a public name, no IP address (#709)', () => {
  const { publicPage } = require('../shared/rules');
  assert.equal(publicPage('https://tenor.com/r6CDmIVAKk2.gif#x'), 'https://tenor.com/r6CDmIVAKk2.gif'); // no #hash
  assert.equal(publicPage('/view/monkey-gif-1', 'https://tenor.com/r6CDmIVAKk2.gif'), 'https://tenor.com/view/monkey-gif-1'); // a Location, from where it was
  assert.equal(publicPage('https://Example.COM./a.gif'), 'https://example.com./a.gif');
  for (const link of [
    'http://example.com/a.gif',
    'https://u:p@example.com/a.gif',
    'https://example.com:8443/a.gif',
    'https://127.0.0.1/a.gif',
    'https://2130706433/a.gif', // 127.0.0.1, written as one number
    'https://0x7f.1/a.gif',
    'https://10.0.0.1/',
    'https://[::1]/a.gif',
    'https://localhost/a.gif',
    'https://localhost./a.gif',
    'https://app.localhost/a.gif',
    'https://printer.local/a.gif',
    'https://router.lan/',
    'https://nas.home.arpa/',
    'https://metadata.google.internal/',
    'https://intranet/a.gif',
    `https://example.com/${'x'.repeat(500)}`,
    'file:///etc/passwd',
    'not a url',
    '',
    undefined
  ])
    assert.equal(publicPage(link), null, String(link));
  assert.equal(publicPage('http://127.0.0.1:9/x', 'https://tenor.com/a.gif'), null, 'a redirect to a private address');
});

test('pics.js imageOf: GIF links: direct, GIF-site clips, and GIF links the room server is asked about; never any other link (#709)', () => {
  const { imageOf, imagesIn, gifLookup } = require('../renderer/pics');
  const pick = (link) => {
    const p = imageOf(link);
    return p && { src: p.src, gif: p.gif, video: p.video, ask: p.ask };
  };
  const direct = (src, video = false) => ({ src, gif: true, video, ask: false });
  assert.deepEqual(pick('https://i.imgur.com/AbC12x.gifv'), direct('https://i.imgur.com/AbC12x.mp4', true)); // Imgur's .gifv is a page: its clip
  assert.deepEqual(pick('https://i.imgur.com/AbC12x.mp4'), direct('https://i.imgur.com/AbC12x.mp4', true));
  assert.deepEqual(pick('https://media2.giphy.com/media/x/giphy.webm'), direct('https://media2.giphy.com/media/x/giphy.webm', true));
  assert.deepEqual(pick('https://preview.redd.it/abc.gif?width=640&format=mp4&s=1'), direct('https://preview.redd.it/abc.gif?width=640&format=mp4&s=1', true));
  assert.deepEqual(pick('https://preview.redd.it/abc.gif?width=640&s=1'), direct('https://preview.redd.it/abc.gif?width=640&s=1'));
  assert.deepEqual(pick('https://i.redd.it/abc123.gif'), direct('https://i.redd.it/abc123.gif'));
  assert.deepEqual(pick('https://cdn.discordapp.com/attachments/1/2/dance.gif?ex=1&is=2&hm=3'), direct('https://cdn.discordapp.com/attachments/1/2/dance.gif?ex=1&is=2&hm=3'));
  assert.deepEqual(pick('https://thumbs.gfycat.com/Happy-size_restricted.gif'), direct('https://thumbs.gfycat.com/Happy-size_restricted.gif'));
  assert.deepEqual(pick('https://giant.gfycat.com/Happy.mp4'), direct('https://giant.gfycat.com/Happy.mp4', true));
  assert.equal(pick('https://example.com/a.png').gif, false); // a picture, not a GIF
  // looked up (a shimmer until the room server answers): a GIF or clip site's page, or a .gifv/.mp4/.webm path anywhere
  for (const link of [
    'https://tenor.com/r6CDmIVAKk2.gif', // a page, never an <img>
    'https://tenor.com/view/monkey-day-gif-150594',
    'https://imgur.com/AbC12x',
    'https://www.redgifs.com/watch/happy',
    'https://v.redd.it/abc123',
    'https://media.discordapp.net/attachments/1/2/clip',
    'https://example.com/clip.mp4',
    'https://example.com/clip.webm',
    'https://example.com/x.gifv'
  ])
    assert.deepEqual(pick(link), { src: null, gif: true, video: false, ask: true }, link);
  // never looked up, never shown: any other link (a one-time login or reset link is never fetched), look-alike hosts,
  // link-preview sites (their card), non-https, a long link
  for (const link of [
    'https://bank.example/reset?token=abc123',
    'https://accounts.example.com/login/magic?t=xyz',
    'https://example.com/page',
    'https://www.reddit.com/r/gifs/comments/x/y/',
    'https://nottenor.com/view/x',
    'https://tenor.com.evil.example/view/x',
    'https://youtu.be/dQw4w9WgXcQ',
    'https://band.bandcamp.com/album/x',
    'http://example.com/a.gif',
    'https://u:p@example.com/a.gif',
    `https://imgur.com/${'x'.repeat(500)}`
  ])
    assert.equal(imageOf(link), null, link);
  assert.equal(gifLookup(new URL('https://bank.example/reset?token=abc123')), false);
  assert.deepEqual(
    imagesIn('look https://i.imgur.com/AbC12x.gifv, (https://imgur.com/AbC12x) https://example.com/page http://x.com/a.gif').map((p) => p.link),
    ['https://i.imgur.com/AbC12x.gifv', 'https://imgur.com/AbC12x']
  );
});

test('babyTalk (#683): fixed rules; code, links, mentions, channels, emoji, files and chat-effect phrases left as typed; junk as it was', () => {
  const { babyTalk, chatEntry, messageChange } = require('../shared/rules');
  const { BETH, CHOCO } = require('../renderer/beth');
  assert.equal(babyTalk('Hello! I really love the little cute food. Time to sleep?'), 'Hewwo uwu! I weawwy wove de widdle cutie-wootie num nums 🍼. Time to nap-nap?');
  assert.equal(babyTalk('Thanks for the three rolls'), 'Danks fow de dwee wowws');
  assert.equal(babyTalk('hi you'), 'hewwo you-wou uwu'); // the end of the message is a sentence's end too
  assert.equal(babyTalk('hi you'), babyTalk('hi you')); // no randomness
  const kept = 'look `real code` and ```js\nreal()\n``` at https://example.com/really for @Larry in #general :real_one: ||';
  assert.equal(babyTalk(kept), kept.replace('look', 'wook').replace(' for ', ' fow '));
  const file = 'my real song\n📎 real.wav (2 MB)\n[file:abcdef12-3456]';
  assert.equal(babyTalk(file), file.replace('real song', 'weaw song'));
  assert.equal(babyTalk('||really||'), '||weawwy||'); // a spoiler's markup stays, its words don't
  // chat effects still fire: their phrases arrive as typed
  for (const t of ['i really want chocolate milk', 'more Choco-Milk please', 'beths so gay lol']) {
    const out = babyTalk(t);
    assert.ok(CHOCO.test(out) || BETH.test(out), out);
    assert.match(out, /weawwy|mowe|wow/, out);
  }
  for (const junk of [undefined, null, 5, {}, ['r']]) assert.equal(babyTalk(junk), junk);
  // a room's /ee phrase stays as typed (any case, letters held, any gap), so it still sets the effect off
  const { eeHit } = require('../renderer/beth');
  const ee = babyTalk('really, Sooo  COOL!! right', { ee: ['so cool', 7, ''] });
  assert.equal(ee, 'weawwy, Sooo  COOL!! wight');
  assert.ok(eeHit(ee, ['so cool']));
  // a member's name with a space stays whole after @ (the room's names); converting again changes nothing (an edit)
  assert.equal(babyTalk('hey @Mary Lou, really', { names: ['Mary Lou', 'al'] }), 'hey @Mary Lou, weawwy uwu');
  const once = babyTalk('Hello you, the little cute food! Time to sleep. really');
  assert.equal(babyTalk(once), once);
  // converted after the 4000-character cap: a long message keeps its end
  assert.ok(chatEntry({ channel: 'general', text: 'you '.repeat(1000) }, { id: 1, name: 'al' }, {}).text.endsWith('you-wou you-wou '));
  assert.equal(babyTalk(''), '');
  assert.equal(babyTalk('😀 🍼 123'), '😀 🍼 123');
  // the servers' paths: a chat message and an edit while it's on; a poll never
  const me = { id: 1, name: 'al' };
  assert.equal(chatEntry({ channel: 'general', text: 'really' }, me, true).text, 'weawwy uwu');
  assert.equal(chatEntry({ channel: 'general', text: 'really' }, me).text, 'really');
  assert.equal(chatEntry({ channel: 'general', text: 'q', poll: { question: 'really?', options: ['red', 'blue'] } }, me, true).text, '📊 really?\n1. red\n2. blue');
  const m = { id: 2, channel: 'general', from: 1, text: 'x' };
  assert.equal(messageChange(m, { t: 'edit', channel: 'general', id: 2, text: 'really' }, me, () => 0, [], true).entry.text, 'weawwy uwu');
});

test('CHOCO (#684): "chocolate milk" in any case and spacing, and its variants; never inside another word', () => {
  const { CHOCO } = require('../renderer/beth');
  for (const s of ['chocolate milk', 'I want CHOCOLATE  MILK!', 'choco milk', 'chocolate-milk', 'chocomilk', 'a Chocolatemilk please', 'chocolate\nmilk']) assert.ok(CHOCO.test(s), s);
  for (const s of ['chocolate', 'milk', 'hotchocolate milk', 'chocolate milkshake', 'chocolate and milk', 'choc milk', 'chocolate_milk']) assert.ok(!CHOCO.test(s), s);
});
