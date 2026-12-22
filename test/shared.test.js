// The page loads shared/rules.ts as the global `rules` (build/rules.js); what it still spells out itself (Node-loaded
// files, CSS maps keyed by rules' names, pf-host's caps) is checked against it here.
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const path = require('path');
const vm = require('vm');
const { JAM, RIFF, FILE_KEEP_MAX, EMOJI_PIC_MAX, NAME_COLORS, NAME_FONTS, REACTIONS, SEND, nonceOf } = require('../shared/rules.ts');

const src = (f) => require('./classic')(f).replace(/\r\n/g, '\n'); // a Windows checkout has CRLF: the regexes below match \n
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

test('check-scripts noHtml: the HTML-from-a-string APIs, but not the word in a comment', () => {
  const { HTML_SINK } = require('../scripts/check-scripts');
  for (const bad of ['li.innerHTML = m.text', 'el.outerHTML = x', "p.insertAdjacentHTML('beforeend', s)", 'document.write(s)', 'document.writeln(s)']) assert.ok(HTML_SINK.test(bad), bad);
  assert.ok(!HTML_SINK.test('text.append(formatText(m.text)); // DOM nodes, never innerHTML'));
});

// The page's classic scripts read the rest from the global `rules` (build/rules.js): no copies to check
test("the page's rules.js is shared/rules.ts: its exports, as the global `rules`", () => {
  // loads in a browser without the regex v flag (Safari < 17): reactionOk makes its v regex on first use, servers only
  const noV = function (p, f) {
    if (/v/.test(f ?? '')) assert.fail('a v-flag RegExp at load');
    return new RegExp(p, f);
  };
  const page = vm.runInNewContext(`${require('../build/rules').rulesScript()};rules`, { RegExp: noV });
  assert.deepStrictEqual(Object.keys(page).sort(), Object.keys(require('../shared/rules.ts')).sort());
  const used = (r) => JSON.stringify([r.JAM, r.RIFF, r.FILE_KEEP_MAX, r.EMOJI_PIC_MAX, r.SEND, r.REACTIONS]); // what the page reads (another realm's arrays: compared as JSON)
  assert.equal(used(page), used({ JAM, RIFF, FILE_KEEP_MAX, EMOJI_PIC_MAX, SEND, REACTIONS }));
});

test("smf.js's and jam-timeline.js's copies (smf.js is also a Node module) match rules.ts JAM", () => {
  const smf = require('../renderer/smf.ts'); // .mid import and export
  assert.deepStrictEqual([smf.SMF_PPQ, smf.SMF_NOTES], [JAM.PPQ, JAM.NOTES]);
  assert.equal(value(src('jam-timeline.js'), /\bJAM_COLORS = (\[[^\]]*\])/).length, JAM.COLORS); // track colors 0–11
});

test("jam-pass.js's and pf-host's caps on the pieces a song plays are rules.js's JAM.SEGMENTS; pf-host's tracks JAM.TRACKS", () => {
  assert.equal(require('../renderer/jam-pass.ts').PIECES, JAM.SEGMENTS);
  const cpp = fs.readFileSync(path.join(__dirname, '../native/engine/pf-host.cpp'), 'utf8');
  assert.equal(Number(cpp.match(/\+\+clips > (\d+)\) return "(\d+) clips at most"/)?.[1]), JAM.SEGMENTS);
  assert.equal(Number(cpp.match(/MAX_TRACKS = (\d+)/)?.[1]), JAM.TRACKS);
});

test("profiles.ts's name colors and fonts are rules.ts's keys", () => {
  const profiles = src('profiles.js');
  assert.deepStrictEqual(Object.keys(value(profiles, /\bNAME_COLORS\s*= (\{[^}]*\})/)), NAME_COLORS);
  assert.deepStrictEqual(Object.keys(value(profiles, /\bNAME_FONTS\s*= (\{[^}]*\})/)), NAME_FONTS);
});

// Values the page and main (or the stylesheet, or pf-host) each spell out: one exported copy where both can load it,
// else checked here
test("Export's cap is export-file.js's MAX; the jam heads' width is style.css's --head", () => {
  const RATE = value(src('jam.js'), /\bRATE = (\d+)/);
  assert.equal(vm.runInNewContext(src('jam-export.js').match(/\bEXPORT_MAX = ([^;]+);/)[1], { RATE }), require('../desktop/export-file.ts').MAX);
  assert.equal(`${value(src('jam.js'), /\bHEAD_W = (\d+)/)}px`, src('style.css').match(/--head: (\d+px)/)[1]);
});

test("native-pick.js's GUITARS is pf-host's strip cap, BUFFERS presets.js's range; mixer.js's DAW steps are for DAWS it knows", () => {
  const { GUITARS, BUFFERS, DAWS } = require('../renderer/native-pick.ts');
  const cpp = fs.readFileSync(path.join(__dirname, '../native/engine/pf-host.cpp'), 'utf8');
  assert.match(cpp, /list->size\(\) > Jam::MAX_TRACKS\) return "list must hold 1-(\d+) strips"/);
  assert.equal(Number(cpp.match(/MAX_TRACKS = (\d+)/)[1]), GUITARS);
  // presets.js (the Worker imports it too) keeps a range: a scene's buffer outside BUFFERS opens at BUFFERS[0] (openArgs)
  assert.deepStrictEqual(value(src('presets.js'), /\bNATIVE = (\{[^}]*\})/).buffer, [Math.min(...BUFFERS), Math.max(...BUFFERS)]);
  const steps = vm.runInNewContext(`${src('mixer.js').match(/\bDAW_STEPS = (\(\(mac\) => \{[\s\S]*?\n\}\))\(DRIVER/)[1]}(false)`);
  const names = DAWS.map(([name]) => name);
  for (const k of Object.keys(steps)) assert.ok(names.includes(k), `${k} is in DAWS`);
});

test("every emoji in the picker's list (renderer/emoji.ts) is one the servers take as a reaction, and the quick picks are in it", () => {
  const { reactionOk } = require('../shared/rules.ts');
  const all = require('../renderer/emoji.ts').flatMap(([, list]) => list.split('|').map((s) => s.split(' ')[0]));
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

test("status: rules.js's DAW_NAMES are native-pick.js's DAWS (the only activities); statusOf keeps only valid parts", () => {
  const { DAW_NAMES, STATUS_MAX, statusOf } = require('../shared/rules.ts');
  assert.deepStrictEqual(
    DAW_NAMES,
    require('../renderer/native-pick.ts').DAWS.map(([name]) => name)
  );
  assert.equal(src('index.html').match(/id="status-text" maxlength="(\d+)"/)[1], String(STATUS_MAX)); // the field's cap
  assert.deepStrictEqual(statusOf({ status: ' tracking\nvocals‮ ', emoji: '🎸', presence: 'idle', activity: 'Reaper' }), {
    status: 'tracking vocals',
    emoji: '🎸',
    presence: 'idle',
    activity: 'Reaper'
  });
  assert.deepStrictEqual(statusOf({ status: 5, emoji: 'x', presence: 'away', activity: 'chrome.exe' }), {}); // junk: left out
  assert.deepStrictEqual([statusOf(null), statusOf('x'), statusOf({ status: '   ' })], [{}, {}, {}]);
  assert.equal([...statusOf({ status: '𝄞'.repeat(200) }).status].length, STATUS_MAX); // capped by characters: 128
  // one emoji (a flag, a ZWJ family count as one), never text, two emoji or a room's :name:
  assert.deepStrictEqual(
    ['🎸', '🏳️‍🌈', '👨‍👩‍👧', '🎸🎸', 'a', ':party:', '🎸'.repeat(20)].map((e) => statusOf({ emoji: e }).emoji ?? null),
    ['🎸', '🏳️‍🌈', '👨‍👩‍👧', null, null, null, null]
  );
  assert.deepStrictEqual(statusOf({ status: 'secret', emoji: '🎸', presence: 'invisible', activity: 'Reaper' }), { presence: 'invisible' }); // says nothing more
});

test('status: Clear after (#743) is 30 minutes, an hour, 4 hours, the end of today or never', () => {
  const { CLEAR_AFTER, clearAt } = require('../shared/rules.ts');
  const now = new Date(2026, 11, 16, 15, 20).getTime();
  assert.deepStrictEqual(Object.keys(CLEAR_AFTER), ['never', '30m', '1h', '2h', '4h', 'today']);
  assert.deepStrictEqual(
    ['30m', '1h', '4h'].map((k) => (clearAt(k, now) - now) / 60000),
    [30, 60, 240]
  );
  assert.equal(clearAt('today', now), new Date(2026, 11, 17).getTime()); // the next local midnight
  assert.deepStrictEqual([clearAt('never', now), clearAt('soon', now)], [null, null]);
});

// Read by script, so a message or IPC channel added on one side only fails here instead of doing nothing at run time.
const file = (f) => fs.readFileSync(path.join(__dirname, '..', f), 'utf8');
const names = (text, re) => new Set([...text.matchAll(re)].map((m) => m[1]));
const minus = (a, b) => [...a].filter((x) => !b.has(x)).sort();

test('both room servers handle the same socket messages, but for the declared differences', () => {
  // the message types each one's switch takes, and admin and jam requests; plus the shared core's (#504), which both answer
  const core = require('../shared/room-core.ts').createRoom({ kv: {} });
  const kinds = (f) => new Set([...names(file(f), /msg\.t [!=]== '(\w+)'/g), ...core.types]);
  const doRe = /(?:(?<!typeof )msg\.do [!=]== |case )'(\w+)'/g;
  const dos = (f) => new Set([...names(file(f), doRe), ...names(file('shared/room-core.ts'), doRe), ...core.adminOps]);
  const host = kinds('desktop/host.ts'),
    worker = kinds('server/worker.ts');
  assert.ok(host.size > 15 && worker.has('join'), 'the patterns still find the switches');
  // worker only: drive (a room's Google Drive: status, link, unlink), a jam take uploaded to it (do: 'uploaded'). A chat
  // file stored in the room (do: 'file', #642) is the core's upload on both, but only the room server stores one: a
  // self-hosted room sends no welcome.fileMax, so its apps never ask (its jamChange refuses one); leave (#610: forget the account), since a host remembers no accounts (it checks no identities yet, #549); sticker (#623: Next's own host, pf-relay, has it); link and invite (#545, #547: access by who, which a host doesn't keep: it has its password)
  assert.deepStrictEqual({ host: minus(host, worker), worker: minus(worker, host) }, { host: [], worker: ['drive', 'invite', 'leave', 'link', 'sticker'] });
  assert.deepStrictEqual({ host: minus(dos('desktop/host.ts'), dos('server/worker.ts')), worker: minus(dos('server/worker.ts'), dos('desktop/host.ts')) }, { host: [], worker: ['uploaded'] });
});

test('IPC: every channel preload.js uses has a main-side handler, and every event main sends, a preload listener', () => {
  const preload = ['desktop/preload.ts', 'desktop/overlay-preload.ts'].map(file).join('\n'),
    main = ['desktop/main.ts', 'desktop/native-host.ts', 'desktop/jam-files.ts', 'desktop/overlay.ts'].map(file).join('\n');
  const asks = names(preload, /(?:\bcall|ipcRenderer\.(?:invoke|send))\('([\w-]+)'/g);
  const handled = names(main, /\b(?:ipcMain|ipc)\.(?:handle|on)\('([\w-]+)'/g);
  const heard = names(preload, /ipcRenderer\.on\('([\w-]+)'/g);
  const sent = names(main, /\.(?:send|postMessage)\('([\w-]+)'/g);
  assert.ok(asks.size > 20 && sent.size > 4, 'the patterns still find the channels');
  assert.deepStrictEqual({ unhandled: minus(asks, handled), unused: minus(handled, asks) }, { unhandled: [], unused: [] });
  assert.deepStrictEqual({ unheard: minus(sent, heard), neverSent: minus(heard, sent) }, { unheard: [], neverSent: [] });
});

test("main.js's UPDATES is package.json's build.publish.url (electron-builder drops `build` from the packed copy)", () => {
  assert.equal(value(file('desktop/main.ts'), /\bUPDATES = ('[^']*')/), require('../package.json').build.publish.url);
});

test("direction overrides (U+202A–202E, U+2066–2069) leave names (both servers' nameFrom) and files.ts's file names alike", () => {
  const { nameFrom } = require('../shared/rules.ts');
  const unBidi = value(src('files.js'), /\bconst unBidi = (\(s\s*\) => [^\n]+);/); // \s*: its stripped type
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

test("people.ts peopleOf (#560): one account's devices are one row (us if one is), in voice, admin or active if any is; guests a row each", () => {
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
  const { publicPage } = require('../shared/rules.ts');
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
  const { imageOf, imagesIn, gifLookup } = require('../renderer/pics.ts');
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

test('babyTalk (#683, #718): swaps, sounds, stutters, interjections, endings, caps; code, links, mentions, channels, emoji, files and chat-effect phrases left as typed; junk as it was', () => {
  const { babyTalk, chatEntry, messageChange } = require('../shared/rules.ts');
  const TEXT_MAX = 4000; // rules.js: a chat message's cap
  const { BETH, CHOCO, eeHit } = require('../renderer/beth.ts');
  const SAYS = ['*giggles*', '*hic*', '*sucks thumb*', '*dwools*', 'goo goo ga ga', '*bwows waspbewwy*', 'waaah', '*cwaps hands*'];
  const saysIn = (s) => SAYS.filter((x) => s.toLowerCase().includes(x));
  // the swap table: each word alone (a third of one word is still one)
  for (const [w, baby] of Object.entries({
    little: 'widdle',
    love: 'wuv',
    yes: 'yesh',
    no: 'no-no',
    mom: 'mama',
    mother: 'mama',
    dad: 'dada',
    father: 'dada',
    food: 'num-nums',
    eat: 'nom',
    sleep: 'sleepy-weepy',
    tired: 'sweepy',
    hungry: 'hungwy',
    scared: 'scawed',
    stomach: 'tummy',
    cat: 'kitty',
    bottle: 'ba-ba',
    blanket: 'bankie',
    diaper: 'nappy',
    friend: 'fwiend',
    guitar: 'geetaw',
    drums: 'bang-bangs',
    song: 'songy-wongy',
    mixer: 'mixy-wixy',
    record: 'wecowd',
    milk: 'miwkies',
    snack: 'snackie',
    cute: 'cutie-wootie',
    the: 'da',
    this: 'dis',
    that: 'dat',
    these: 'dese',
    those: 'dose',
    with: 'wif',
    think: 'fink'
  }))
    assert.ok(babyTalk(w).startsWith(baby), `${w}: ${babyTalk(w)}`);
  assert.match(babyTalk('dog'), /^(doggo|puppers)/);
  assert.match(babyTalk('thank you'), /^fank yew/);
  assert.match(babyTalk('I am'), /^me is/);
  assert.match(babyTalk("I'm"), /^me is/);
  assert.match(babyTalk('my hat is here'), /^my widdle hat is hewe/);
  assert.equal(babyTalk('Thanks for the three rolls'), 'Fankies fow da dwee wowws owo waaah');
  // deterministic: the same message always comes out the same (an edit matches); r/l → w and th → d on every word
  const msg = 'My dog is scared of the blanket. Thank you! I think the drums are too loud.';
  assert.equal(babyTalk(msg), babyTalk(msg));
  assert.equal(babyTalk(msg), 'My puppers is scawed of da bankie 🧸. *bwows waspbewwy* Fank yew owo! I fink da bang-bangs awe too woud 🍼.');
  // at most a third of the words change beyond the sounds; 1–2 interjections, never the same twice, never side by side
  const sentences = 'Hello there friend. Can you bring the snack. Do not forget my bottle. The cat is sleeping now. Time for a nap. Good night all.';
  for (let i = 0; i < 40; i++) {
    const t = `${sentences} ${'x'.repeat(i)}`;
    const out = babyTalk(t);
    const said = saysIn(out);
    assert.ok(said.length >= 1 && said.length <= 2 && new Set(said).size === said.length, out);
    assert.ok(!SAYS.some((a) => SAYS.some((b) => out.toLowerCase().includes(`${a} ${b}`))), out);
    const words = t.match(/\p{L}+/gu).length;
    const swapped = out.match(/\b(?:hewwo|you-wou|fwiend|snackie|ba-ba|kitty|goodie-goodie|me|my widdle|\p{L}-\p{L}-\p{L}+)\b/giu) ?? [];
    assert.ok(swapped.length <= Math.floor(words / 3), `${swapped} in ${out}`);
  }
  // a stutter on some words, at most two per message
  const stutter = Array.from({ length: 30 }, (_, i) => babyTalk(`maybe the baby needs some cookies now ${i}`)).filter((o) => /\b(\p{L})-\1-\1\p{L}+/iu.test(o));
  assert.ok(stutter.length > 0, 'some stutter');
  for (const o of stutter) assert.ok((o.match(/\b(\p{L})-\1-/giu) ?? []).length <= 2, o);
  // ALL CAPS stays caps and gets a WAAAH
  const caps = babyTalk('I AM SO HUNGRY FOR MY BOTTLE');
  assert.equal(caps, caps.toUpperCase());
  assert.match(caps, /WAAAH$/);
  // left as typed: code, links, mentions, channels, emoji names, files and spoiler markup
  const kept = 'look `real code` and ```js\nreal()\n``` at https://example.com/really for @Larry in #general :real_one: ||';
  assert.ok(babyTalk(kept).startsWith(kept.replace('look', 'wook').replace(' for ', ' fow ')), babyTalk(kept));
  const file = 'my real song\n📎 real.wav (2 MB)\n[file:abcdef12-3456]';
  assert.ok(babyTalk(file).endsWith('\n📎 real.wav (2 MB)\n[file:abcdef12-3456]'), babyTalk(file)); // nothing after a file's tag
  assert.equal(babyTalk('||really||'), '||weawwy||');
  // chat effects still fire: "chocolate milk" turns into baby talk the matcher knows; the others stay as typed
  for (const t of ['i really want chocolate milk', 'more Choco-Milk please', 'CHOCOLATE MILK!!']) {
    const out = babyTalk(t);
    assert.match(out, /choccy miwkies/i, out);
    assert.ok(CHOCO.test(out), out);
  }
  assert.ok(BETH.test(babyTalk('beths so gay lol')));
  for (const junk of [undefined, null, 5, {}, ['r']]) assert.equal(babyTalk(junk), junk);
  // a room's /ee phrase stays as typed (any case, letters held, any gap), so it still sets the effect off
  const ee = babyTalk('really, Sooo  COOL!! right', { ee: ['so cool', 7, ''] });
  assert.ok(ee.startsWith('weawwy, Sooo  COOL!! wight'), ee);
  assert.ok(eeHit(ee, ['so cool']));
  // a member's name with a space stays whole after @ (the room's names); converting again changes nothing (an edit)
  assert.ok(babyTalk('hey @Mary Lou, really', { names: ['Mary Lou', 'al'] }).startsWith('hewwo @Mary Lou, weawwy'));
  for (const t of [msg, sentences, kept, 'Hello you, the little cute food! Time to sleep. really', 'I WANT CHOCOLATE MILK NOW']) {
    const once = babyTalk(t);
    assert.equal(babyTalk(once), once, once);
  }
  // never over the length cap: converted after the cap, and a message the treatment would make too long gets only the sounds
  for (const text of ['you '.repeat(1000), 'Hello my little friend! '.repeat(166), 'x'.repeat(3990) + ' hi you', 'chocomilk '.repeat(400)]) {
    const out = chatEntry({ channel: 'general', text }, { id: 1, name: 'al' }, {}).text;
    assert.ok(out.length <= TEXT_MAX, `${out.length}`);
  }
  assert.equal(babyTalk(''), '');
  assert.equal(babyTalk('😀 🍼 123'), '😀 🍼 123');
  // the servers' paths: a chat message and an edit while it's on; a poll never
  const me = { id: 1, name: 'al' };
  assert.match(chatEntry({ channel: 'general', text: 'really' }, me, true).text, /^weawwy /);
  assert.equal(chatEntry({ channel: 'general', text: 'really' }, me).text, 'really');
  assert.equal(chatEntry({ channel: 'general', text: 'q', poll: { question: 'really?', options: ['red', 'blue'] } }, me, true).text, '📊 really?\n1. red\n2. blue');
  const m = { id: 2, channel: 'general', from: 1, text: 'x' };
  assert.equal(messageChange(m, { t: 'edit', channel: 'general', id: 2, text: 'really' }, me, () => 0, [], true).entry.text, babyTalk('really'));
});

test('chatEffects (#718): a message that matches several chat effects gets all of them', () => {
  const { chatEffects } = require('../renderer/beth.ts');
  const beth = { kind: 'beth', text: undefined };
  assert.deepEqual(chatEffects('beths so gay, have some chocolate milk'), [beth, { kind: 'choco' }]);
  assert.deepEqual(chatEffects('so cool, choccy miwkies', ['so cool']), [{ kind: 'beth', text: 'so cool' }, { kind: 'choco' }]);
  // #734: the first match carries its phrase for the banner: the original trigger first, then the room's in stored order
  assert.deepEqual(chatEffects('banana so cool', ['so cool', 'banana']), [{ kind: 'beth', text: 'so cool' }]);
  assert.deepEqual(chatEffects('beths gay, banana', ['banana']), [beth]);
  assert.deepEqual(chatEffects('chocolate milk'), [{ kind: 'choco' }]);
  assert.deepEqual(chatEffects('hello'), []);
  assert.deepEqual(chatEffects('hello', [], ['rain']), [{ kind: 'magic', fx: 'rain' }]); // the room's magic word markers (#721)
  // #735: both, whichever comes first, from an /ee phrase too, and after baby talk
  const { babyTalk } = require('../shared/rules.ts');
  for (const m of ['chocolate milk, beth is really gay', 'Beth is gay! chocolate milk', 'so cool chocolate milk', 'gay beth chocomilk'])
    for (const t of [m, babyTalk(m, { ee: ['so cool'] })])
      assert.deepEqual(
        chatEffects(t, ['so cool']).map((f) => f.kind ?? f),
        ['beth', 'choco'],
        t
      );
});

test('babyFace (#718): babies built from parts, at least 30 of them; the same for a seed and name, reshuffled by a new seed', () => {
  const { babyFace, BABY_PARTS } = require('../renderer/beth.ts');
  const P = BABY_PARTS;
  assert.ok(P.skin.length * P.hair.length * P.hat.length * P.eyes.length * P.mouth.length * P.extra.length >= 30);
  const names = ['alice', 'bob', 'carol', 'dave', 'erin', 'frank'];
  const faces = new Set();
  for (let seed = 1; seed < 40; seed++) for (const n of names) faces.add(babyFace(seed, n));
  assert.ok(faces.size >= 30, `${faces.size}`);
  for (const f of faces) assert.ok(!f.includes('undefined'), f);
  for (const f of faces) assert.match(f, /^<svg xmlns="http:\/\/www\.w3\.org\/2000\/svg" viewBox="0 0 64 64">[\s\S]*<\/svg>$/);
  assert.equal(babyFace(7, 'alice'), babyFace(7, 'alice'));
  // two activations (two seeds): at least one of the same names gets another baby
  assert.ok(names.some((n) => babyFace(12345, n) !== babyFace(67890, n)));
});

test('CHOCO (#684): "chocolate milk" in any case and spacing, and its variants; never inside another word', () => {
  const { CHOCO } = require('../renderer/beth.ts');
  for (const s of ['chocolate milk', 'I want CHOCOLATE  MILK!', 'choco milk', 'chocolate-milk', 'chocomilk', 'a Chocolatemilk please', 'chocolate\nmilk', 'choccy miwkies', 'CHOCCY MIWKIES 🍼'])
    assert.ok(CHOCO.test(s), s);
  for (const s of ['chocolate', 'milk', 'hotchocolate milk', 'chocolate milkshake', 'chocolate and milk', 'choc milk', 'chocolate_milk']) assert.ok(!CHOCO.test(s), s);
});

test('magic words (#721): whole words, any case, plurals and -y forms, phrases and emoji; never inside another word', () => {
  const { magicFx, magicOf } = require('../shared/rules.ts');
  const ids = (text, magic = magicOf()) => magicFx(text, magic).map((m) => m.id ?? m.style);
  for (const [text, want] of [
    ['RAIN!', ['rain']],
    ['such a rainy day', ['rain']],
    ['it is snowing', ['snow']],
    ['Happy  Birthday Sam', ['birthday']],
    ['happy-birthday', ['birthday']],
    ['two ice-creams', ['icecream']],
    ['this is 🔥', ['fire']],
    ['I ❤️ it', ['love']],
    ['cats and dogs', ['cat', 'dog']],
    ['gg', ['gg']],
    ['pizza, taco, donut and cookies', ['pizza', 'taco', 'donut']] // at most 3
  ])
    assert.deepEqual(ids(text), want, text);
  for (const text of ['brain', 'train', 'trains', 'catalog', 'lightningbolt', 'eggs', 'sunday', 'firework', 'spacebar', 'boot', '', 5]) assert.deepEqual(ids(text), [], String(text));
  // toggled off: no marker; custom words first, as { style, emoji, sound }: never the word itself
  const magic = magicOf({
    off: ['rain', 'nope'],
    custom: [
      { word: 'purple monkey', style: 'burst', emoji: ['🐒'], sound: 'pop' },
      { word: 'quiet', style: 'rain', emoji: ['🤫'], on: false }
    ]
  });
  assert.deepEqual(magic.off, ['rain']);
  assert.deepEqual(magicFx('sooo  PURPLE monkeyyy in the rain, quiet', magic), [{ style: 'burst', emoji: ['🐒'], sound: 'pop' }]);
});

test('magic words (#721): custom words cleaned and checked, at most 50 per room; toggles, all on or off, edit, remove', () => {
  const { magicOf, magicChange, MAGIC_MAX } = require('../shared/rules.ts');
  const { MAGIC } = require('../renderer/magic.ts');
  let m = magicOf(undefined);
  assert.deepEqual(m, { off: [], custom: [] });
  const save = (x) => magicChange(m, { op: 'save', ...x });
  const ok = { word: '  Purple  Monkey!! ', style: 'float', emoji: ['🐒', '🍌'], sound: 'chime' };
  m = save(ok).magic;
  assert.deepEqual(m.custom, [{ word: 'purple monkey', style: 'float', emoji: ['🐒', '🍌'], sound: 'chime', on: true }]);
  for (const bad of [
    { ...ok, word: 'x' },
    { ...ok, word: 'a'.repeat(41) },
    { ...ok, word: 'aaaa' }, // "a" once held letters are squeezed
    { ...ok, word: { toString: 1 } },
    { ...ok, style: 'spin' },
    { ...ok, emoji: [] },
    { ...ok, emoji: ['🐒', '🍌', '🎉', '🔥'] },
    { ...ok, emoji: ['abc'] },
    { ...ok, emoji: '🐒' }
  ])
    assert.match(save({ ...bad, word: bad.word === ok.word ? 'other' : bad.word }).error, /2–40/, JSON.stringify(bad));
  assert.match(save(ok).error, /already a magic word/);
  assert.equal(save({ ...ok, word: 'x y', sound: 'airhorn' }).magic.custom[1].sound, ''); // an unknown sound: none
  // edit: the same word or a new one; its toggle kept
  m = magicChange(m, { op: 'toggle', word: 'PURPLE MONKEY', on: false }).magic;
  m = save({ ...ok, was: 'purple monkey', word: 'blue monkey', style: 'walk' }).magic;
  assert.deepEqual([m.custom.length, m.custom[0].word, m.custom[0].style, m.custom[0].on], [1, 'blue monkey', 'walk', false]);
  assert.match(save({ ...ok, was: 'nope' }).error, /gone/);
  // built-ins toggled by id; all on and all off
  m = magicChange(m, { op: 'toggle', id: 'rain', on: false }).magic;
  assert.deepEqual(m.off, ['rain']);
  m = magicChange(m, { op: 'all', on: true }).magic;
  assert.deepEqual([m.off, m.custom[0].on], [[], true]);
  m = magicChange(m, { op: 'all', on: false }).magic;
  assert.deepEqual([m.off.length, m.custom[0].on], [MAGIC.length, false]);
  assert.match(magicChange(m, { op: 'toggle', id: 'nope', on: true }).error, /gone/);
  assert.match(magicChange(m, { op: 'zap' }).error, /Unknown/);
  m = magicChange(m, { op: 'remove', word: 'blue monkey' }).magic;
  assert.deepEqual(m.custom, []);
  // the cap; a stored list keeps only valid, unique words, at most 50
  for (let i = 0; i < MAGIC_MAX; i++) m = save({ ...ok, word: `word ${i}` }).magic;
  assert.match(save({ ...ok, word: 'one more' }).error, /50 magic words/);
  const stored = magicOf({ custom: [...m.custom, { ...ok, word: 'extra' }, m.custom[0], null, 'x'] });
  assert.equal(stored.custom.length, MAGIC_MAX);
});

test('magicLook (#721): a marker as its look; junk is none', () => {
  const { magicLook, MAGIC, MAGIC_STYLES } = require('../renderer/magic.ts');
  assert.equal(magicLook({ id: 'rain' }).key, 'rain');
  for (const [style] of MAGIC_STYLES) assert.ok(magicLook({ style, emoji: ['🐒'] })?.fx.length, style);
  for (const junk of [null, 'rain', { id: 'nope' }, { style: 'spin', emoji: ['🐒'] }, { style: 'rain', emoji: [] }, { style: 'rain', emoji: [{}] }])
    assert.equal(magicLook(junk), null, JSON.stringify(junk));
  assert.equal(magicLook({ style: 'rain', emoji: ['🐒'], sound: 'airhorn' }).sound, '');
  for (const m of MAGIC) assert.ok(m.words.length && m.says && m.icon && m.fx.length && m.re.test(m.words[0]), m.id);
});

test('read state (#744): readsOf keeps only good entries; newerReads keeps what is newer (the newest read position wins)', () => {
  const { readsOf, newerReads, READS_MAX } = require('../shared/rules.ts');
  const now = Date.now();
  assert.deepEqual(
    readsOf({ a: 5, b: 0, c: -1, d: 1.5, e: '7', f: now + 3600e3, ['x'.repeat(101)]: 5, g: now }, (c) => c !== 'g'),
    { a: 5 }
  );
  assert.deepEqual([readsOf(null), readsOf([1]), readsOf('x')], [{}, {}, {}]);
  assert.equal(Object.keys(readsOf(Object.fromEntries(Array.from({ length: READS_MAX + 5 }, (_, i) => [`c${i}`, 1])))).length, READS_MAX);
  assert.deepEqual(newerReads({ a: 10, b: 10 }, { a: 5, b: 11, c: 1 }), { b: 11, c: 1 });
  assert.deepEqual(newerReads(undefined, { a: 1 }), { a: 1 });
  assert.deepEqual({ ...{ a: 10 }, ...newerReads({ a: 10 }, { a: 9 }) }, { a: 10 }); // an older time never moves it back
});

test('dict (#765): a lookup by a name someone chose never finds Object.prototype (pf:toString/1, a channel named constructor)', () => {
  const { dict } = require('../shared/rules.ts');
  const history = dict(JSON.parse('{"general":[{"id":1}],"__proto__":[{"id":2}]}'));
  assert.equal(history.toString, undefined);
  assert.equal(history.constructor, undefined);
  assert.equal(
    history.toString?.find((m) => m.id === 1),
    undefined
  ); // chat.js msgLink: threw "find is not a function"
  assert.deepEqual([history.general[0].id, history.__proto__[0].id], [1, 2]); // __proto__ is an ordinary key
  assert.ok(!('hasOwnProperty' in dict({ a: 1 })) && 'a' in dict({ a: 1 }));
  assert.deepEqual({ ...dict(undefined) }, {});
});

test('room core (#504): a type it has is handled through the port (a click kept on the members, then cleared), any other is left to the server', () => {
  const { createRoom } = require('../shared/room-core.ts');
  const sent = [];
  const members = [
    { id: 1, ip: 'a', name: 'ann', voice: 'lounge' },
    { id: 2, ip: 'b', name: 'bob', voice: 'lounge' },
    { id: 3, ip: 'c', name: 'cat', voice: false }
  ];
  const core = createRoom({
    members: () => members,
    send: (m, msg) => sent.push([m.id, msg]),
    update: (m, patch) => Object.assign(m, patch),
    exempt: () => false,
    chats: () => ['general']
  });
  assert.equal(core.message(members[0], { t: 'grant', who: 'x' }), false); // not the core's: each server's own
  assert.equal(core.message(members[0], { t: '__proto__' }), false);
  const at = Date.now();
  assert.equal(core.message(members[0], { t: 'click', bpm: 120, beats: 4, at }), true);
  const click = { t: 'click', bpm: 120, beats: 4, at, id: 1 };
  assert.deepEqual(sent, [
    [1, click],
    [2, click]
  ]); // the voice channel only, the sender too
  assert.deepEqual([members[0].click, members[1].click, members[2].click], [click, click, undefined]);
  core.message(members[1], { t: 'click' }); // stopped: kept no more
  assert.deepEqual([members[0].click, members[1].click], [undefined, undefined]);
  sent.length = 0;
  core.message(members[0], { t: 'typing', channel: 'general' });
  core.message(members[0], { t: 'typing', channel: 'nope' }); // not a channel: nothing
  assert.deepEqual(sent, [
    [2, { t: 'typing', id: 1, channel: 'general' }],
    [3, { t: 'typing', id: 1, channel: 'general' }]
  ]);
});

test("room core (#504): mic, clip and status share LIMITS.state with each server's voice (core.limit), the host's own app exempt", () => {
  const { createRoom } = require('../shared/room-core.ts');
  const { LIMITS } = require('../shared/rules.ts');
  const sent = [];
  let rosters = 0;
  const me = { id: 1, ip: 'a', name: 'ann', voice: 'lounge', own: false };
  const core = createRoom({
    members: () => [me],
    send: (m, msg) => sent.push(msg),
    update: (m, patch) => Object.assign(m, patch),
    exempt: (m) => m.own,
    chats: () => ['general'],
    roster: () => rosters++
  });
  for (let i = 0; i < LIMITS.state.n; i++) assert.equal(core.limit('state', me, LIMITS.state), null); // voice joins
  core.message(me, { t: 'clip', on: true });
  assert.deepEqual([sent.at(-1).text, me.clip, rosters], [LIMITS.state.error, undefined, 0]);
  me.own = true; // the host's own app: no ration
  core.message(me, { t: 'clip', on: true });
  assert.deepEqual([me.clip, rosters], [true, 1]);
});
