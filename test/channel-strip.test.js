// renderer/channel-strip.svelte (S7 #837), rendered on the server side in Node: its zones in Logic's order, an empty one
// not drawn, the name as text (never HTML), the fader's top on its body
const test = require('node:test');
const assert = require('assert');
const fs = require('fs');
const path = require('path');
const { compile } = require('svelte/compiler');

test('channel strip: the zones in Logic order, empty ones skipped, the name as text', async () => {
  const src = path.join(__dirname, '../renderer/channel-strip.svelte'),
    out = path.join(__dirname, '../out/test/channel-strip.server.mjs'); // under the repo: its svelte/internal import resolves
  fs.mkdirSync(path.dirname(out), { recursive: true });
  fs.writeFileSync(out, compile(fs.readFileSync(src, 'utf8'), { filename: src, generate: 'server' }).js.code);
  const { render } = await import('svelte/server');
  const { default: ChannelStrip } = await import(require('url').pathToFileURL(out).href); // a file: URL (Windows: a bare D:\\ path is a URL scheme)
  const zone = [{}]; // a zone's nodes go in on the client (an attachment); here only whether it is drawn
  const { body } = render(ChannelStrip, {
    props: {
      label: 'Input 1',
      name: '<b>Bass</b>',
      color: '#f23f43',
      max: 18,
      head: zone,
      source: zone,
      inserts: zone,
      output: zone,
      pan: zone,
      readouts: zone,
      body: zone,
      lamps: zone,
      popover: zone
    }
  });
  const order = [...body.matchAll(/<div class="([\w-]+)/g)].map((m) => m[1]);
  assert.deepStrictEqual(order, ['strip-head', 'cs-source', 'cs-inserts', 'cs-output', 'cs-pan', 'readouts', 'strip-body', 'lamps', 'cs-name', 'cs-pops']); // no sends: none given
  assert.match(body, /<section class="strip cs\s*" aria-label="Input 1" style="--strip-color: #f23f43;"/);
  assert.match(body, /class="strip-body" style="--max: 18;"/);
  assert.ok(body.includes('&lt;b>Bass&lt;/b>') && !body.includes('<b>'), 'the name went in as HTML');
});
