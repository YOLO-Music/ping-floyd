// #772 (f)'s spec check, run by web-e2e.js's spec group: the person card, a profile popout like Discord's. B (bob, a
// 1280 px computer, not an admin) opens ann's card (the admin), with ann put in voice with a custom status and a delay
// for the shots; A (ann, a 390 px phone, the admin) opens bob's and its ⋯. One row of actions (Message, the Volume row fader, ⋯; the fader on a line of its own on a phone), the
// chips under the name, and the ⋯ is the shared menu (openMenu): a Moderation group only for an admin, Kick and Ban in
// red. Dark and light, and the phone. Leaves both tabs as they were (members, theme, the card and menu closed).
module.exports = async ({ A, B, check, shot }) => {
  // in the page: put NAME in voice with a status and a 38 ms delay (the shots), open their card; back as they were
  const open = (name) => `const m = state.members.find((x) => x.name === '${name}');
    window.specWas = { m, was: { voice: m.voice, status: m.status, emoji: m.emoji }, ms: state.latency.get(m.id) };
    Object.assign(m, { voice: state.voiceChannels[0], status: 'Tracking guitars', emoji: '🎸' }); state.latency.set(m.id, 38); openPerson(m.id);`;
  const close = `document.querySelector('.jam-menu[role="menu"]:popover-open')?.hidePopover(); $('person-dialog').close(); const { m, was, ms } = window.specWas;
    Object.assign(m, was); if (ms == null) state.latency.delete(m.id); else state.latency.set(m.id, ms); applyTheme()`;
  // the card: its actions shown, in one row; its chips; the ⋯ opened by a pointer: the shared menu's headings and rows
  const READ = `const shown = (b) => !b.hidden && b.checkVisibility(), row = [...$('person-dm').parentElement.children].filter(shown).filter((b) => innerWidth > 700 || b.id !== 'person-vol');
    const r = { actions: row.map((b) => b.id), oneRow: new Set(row.map((b) => Math.round(b.getBoundingClientRect().top))).size === 1,
      chips: [...($('person-chips')?.children ?? [])].map((c) => c.textContent), status: $('person-status').textContent, fader: $('person-vol')?.querySelector('input')?.getBoundingClientRect().width,
      fits: $('person-dialog').getBoundingClientRect().right <= innerWidth };
    $('person-ring').hidden = false; r.withCall = $('person-more').getBoundingClientRect().right <= $('person-dialog').getBoundingClientRect().right - 16; $('person-ring').hidden = true; // in voice, they in another channel
    $('person-more').dispatchEvent(new MouseEvent('click', { bubbles: true, detail: 1 }));
    const m = document.querySelector('.jam-menu[role="menu"]:popover-open');
    r.menu = !!m && $('person-dialog').contains(m) && $('person-more').ariaExpanded === 'true';
    r.headings = m ? [...m.querySelectorAll('.jam-menu-h')].map((h) => h.textContent) : [];
    r.rows = m ? [...m.querySelectorAll('button')].map((b) => (b.classList.contains('danger') ? '!' : '') + b.textContent) : [];
    return r`;
  const card = {};
  for (const theme of ['dark', 'light']) {
    await B.run(`document.documentElement.dataset.theme = document.documentElement.dataset.scheme = '${theme}'; ${open('ann')}`);
    await shot(B, `spec-person-${theme}.png`);
    card[theme] = await B.run(READ);
    await shot(B, `spec-person-more-${theme}.png`);
    await B.run(close);
  }
  await A.run(open('bob'));
  await shot(A, 'spec-person-phone.png');
  const phone = await A.run(READ);
  await shot(A, 'spec-person-more-phone.png');
  await A.run(close);
  const b = card.dark;
  check(
    'person card (#772 f): one row of Message, the Volume row fader (120 px) and ⋯ (with Call too, inside the card); chips for voice, delay and Admin; the custom status under the name; the ⋯ is the shared menu, no Moderation for a non-admin',
    b.oneRow &&
      ['person-dm', 'person-vol', 'person-more'].every((id) => b.actions.includes(id)) &&
      b.fader === 120 &&
      b.withCall &&
      ['In Lounge', '38 ms', 'Admin'].every((c) => b.chips.includes(c)) &&
      b.status === '🎸 Tracking guitars' &&
      b.menu &&
      b.rows.includes('Mute for me') &&
      !b.headings.includes('Moderation') &&
      JSON.stringify(card.light) === JSON.stringify(b),
    JSON.stringify(card)
  );
  check(
    "person card (#772 f): an admin's ⋯ on a phone has a Moderation group (Make admin, Kick, Ban…), Kick and Ban in red; the card fits 390 px with its buttons in one row, the row fader under them",
    phone.menu && phone.headings.includes('Moderation') && ['Make admin', '!Kick', '!Ban…'].every((x) => phone.rows.includes(x)) && phone.fits && phone.oneRow && phone.fader === 120,
    JSON.stringify(phone)
  );
};
