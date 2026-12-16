// The message box's markdown (renderer/composer.ts, #723): the marks and lines chat.js formatText draws, the box's live
// look, and the edits its bar, shortcuts and Enter make.
const test = require('node:test');
const assert = require('node:assert');
// run as a classic script: Node can't load its page imports by their .js names once they are .ts (S6); these don't use them
const { mdSpans, mdLines, mdLook, mdActive, mdToggle, mdBlock, mdLang, mdLine, mdEnter, mdLink } = require('vm').runInNewContext(
  `${require('./classic')('composer.js')}\n({ mdSpans, mdLines, mdLook, mdActive, mdToggle, mdBlock, mdLang, mdLine, mdEnter, mdLink })`,
  {}
);

const kinds = (t) => mdSpans(t).map((s) => `${s.kind}:${t.slice(...s.inner)}`);
const lines = (t) => mdLines(t).map((l) => `${l.kind}|${l.mark}|${l.body}`);

test('marks: underline is __x__ (italic stays _x_, snake_case stays), masked links, nesting with bold', () => {
  assert.deepEqual(kinds('__under__ and _it_ and snake_case_name'), ['underline:under', 'italic:it']);
  assert.deepEqual(kinds('**bold [the site](https://example.com/a_b_c) here**'), ['bold:bold [the site](https://example.com/a_b_c) here', 'link:the site']);
  assert.deepEqual(kinds('__**both**__ ~~*x*~~'), ['underline:**both**', 'bold:both', 'strike:*x*', 'italic:x']);
  assert.deepEqual(kinds('[not a link](javascript:alert(1))'), []); // only web addresses
  assert.deepEqual(kinds('see https://a.com/x_y_z.'), ['link:https://a.com/x_y_z']);
});

test('marks: nothing inside code is formatted', () => {
  assert.deepEqual(kinds('`**no** __no__`'), ['code:**no** __no__']);
  assert.deepEqual(kinds('```js\n**no**\n```'), ['block:**no**']);
  assert.equal(mdSpans('```js\nx\n```')[0].lang, 'js');
});

test('lines: headings, quotes, lists; not inside a ``` block; >>> quotes the rest', () => {
  assert.deepEqual(lines('# one\n## two\n### three\n#### four\n#no'), ['h1|# |one', 'h2|## |two', 'h3|### |three', 'text||#### four', 'text||#no']);
  assert.deepEqual(lines('> q\n- a\n* b\n3. c\nplain'), ['quote|> |q', 'ul|- |a', 'ul|* |b', 'ol|3. |c', 'text||plain']);
  assert.equal(mdLines('3. c')[0].n, 3);
  assert.deepEqual(lines('```\n# not\n- not\n```\n# yes'), ['code||```', 'code||# not', 'code||- not', 'code||```', 'h1|# |yes']);
  assert.deepEqual(lines('hi\n>>> all\nof\n# this'), ['text||hi', 'quote|>>> |all', 'quote||of', 'quote||# this']);
  assert.deepEqual(lines('2 * 3\n-not a list\n>no'), ['text||2 * 3', 'text||-not a list', 'text||>no']);
});

test('the live look: runs join back to the text; marks dimmed, the text styled', () => {
  for (const t of ['', 'plain', '**b** _i_ `c`', '# h\n- **a**\n> q', '```js\nx\n```', '||s|| [t](https://a.b)'])
    assert.equal(
      mdLook(t)
        .map(([s]) => s)
        .join(''),
      t
    );
  assert.deepEqual(mdLook('a **b**'), [
    ['a ', ''],
    ['**', 'md-mark'],
    ['b', 'md-bold'],
    ['**', 'md-mark']
  ]);
  assert.deepEqual(mdLook('- *x*'), [
    ['- ', 'md-mark md-ul'],
    ['*', 'md-mark md-ul'],
    ['x', 'md-italic md-ul'],
    ['*', 'md-mark md-ul']
  ]);
});

test('toggle: wraps the selection (its spaces outside), the caret between the marks; again removes them', () => {
  assert.deepEqual(mdToggle({ value: 'say hi there', start: 4, end: 7 }, 'bold'), { value: 'say **hi** there', start: 6, end: 8 }); // "hi " selected
  assert.deepEqual(mdToggle({ value: 'say **hi** there', start: 6, end: 8 }, 'bold'), { value: 'say hi there', start: 4, end: 6 });
  assert.deepEqual(mdToggle({ value: 'say **hi** there', start: 7, end: 7 }, 'bold'), { value: 'say hi there', start: 5, end: 5 }); // the caret inside
  assert.deepEqual(mdToggle({ value: 'x', start: 1, end: 1 }, 'underline'), { value: 'x____', start: 3, end: 3 });
  assert.deepEqual(mdToggle({ value: 'x____', start: 3, end: 3 }, 'underline'), { value: 'x', start: 1, end: 1 }); // pressed again at once
  assert.deepEqual(mdToggle({ value: 'a\nb', start: 0, end: 3 }, 'code'), { value: '```\na\nb\n```', start: 4, end: 7 }); // over lines: a block
});

test('active: what the caret is in, for the pressed buttons', () => {
  const on = (value, start) => [...mdActive({ value, start })].sort().join();
  assert.equal(on('**b _i_**', 5), 'bold,italic,text');
  assert.equal(on('- **b**', 4), 'bold,ul');
  assert.equal(on('x ****', 4), 'bold,text'); // the empty pair just pressed
  assert.equal(on('`a` b', 4), 'text');
});

test('code blocks: on lines of their own, off again, and their language', () => {
  const on = mdBlock({ value: 'see x now', start: 4, end: 5 });
  assert.deepEqual(on, { value: 'see \n```\nx\n```\n now', start: 9, end: 10 });
  assert.equal(mdBlock(on).value, 'see \nx\n now');
  assert.deepEqual(mdLang(on, 'py'), { value: 'see \n```py\nx\n```\n now', start: 11, end: 12 });
  assert.equal(mdLang({ value: '```py\nx\n```', start: 7, end: 7 }, '').value, '```\nx\n```');
  assert.equal(mdLang({ value: 'no block', start: 1, end: 1 }, 'js'), null);
});

test('lines from the bar: a list over the selected lines, numbered; again removes it; another mark is replaced', () => {
  assert.deepEqual(mdLine({ value: 'a\nb\nc', start: 0, end: 3 }, 'ol'), { value: '1. a\n2. b\nc', start: 0, end: 9 });
  assert.deepEqual(mdLine({ value: '1. a\n2. b', start: 0, end: 9 }, 'ol'), { value: 'a\nb', start: 0, end: 3 });
  assert.deepEqual(mdLine({ value: 'x\n- item', start: 5, end: 5 }, 'quote'), { value: 'x\n> item', start: 5, end: 5 });
  assert.deepEqual(mdLine({ value: 'title', start: 0, end: 0 }, 'h2'), { value: '## title', start: 3, end: 3 });
});

test('Enter in a list: the next item (numbers count on); on an empty item the list ends; elsewhere nothing', () => {
  assert.deepEqual(mdEnter({ value: '- a', start: 3, end: 3 }), { value: '- a\n- ', start: 6, end: 6 });
  assert.deepEqual(mdEnter({ value: '1. a\n2. b', start: 9, end: 9 }), { value: '1. a\n2. b\n3. ', start: 13, end: 13 });
  assert.deepEqual(mdEnter({ value: '- a\n- ', start: 6, end: 6 }), { value: '- a\n', start: 4, end: 4 });
  assert.equal(mdEnter({ value: 'plain', start: 5, end: 5 }), null);
  assert.equal(mdEnter({ value: '```\n- a', start: 7, end: 7 }), null); // in code
});

test('links from the popover: text and address, a bare address, https added, nothing else', () => {
  assert.equal(mdLink('the site', 'https://a.com/x'), '[the site](https://a.com/x)');
  assert.equal(mdLink('', 'a.com'), 'https://a.com');
  assert.equal(mdLink('https://a.com', 'https://a.com'), 'https://a.com');
  assert.equal(mdLink('x]y', 'https://a.com'), '[x y](https://a.com)');
  assert.equal(mdLink('x', 'javascript:alert(1)'), null);
  assert.equal(mdLink('x', ''), null);
});
