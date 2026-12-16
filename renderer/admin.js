// Admin commands (/ in chat) and the room settings dialog.
// A classic script sharing app.js's globals (index.html's order; load-time code uses only earlier files).
// ---------- admin commands: type / in chat (with suggestions), or the buttons on a person and by Text channels ----------
const COMMANDS = [
  { name: 'kick', arg: 'person', help: 'Remove someone (they can join again)' },
  { name: 'ban', arg: 'person', help: 'Remove someone and keep their internet connection out' },
  { name: 'unban', help: 'Let everyone banned join again' },
  { name: 'admin', arg: 'person', help: 'Make someone a room admin' },
  { name: 'unadmin', arg: 'person', help: 'Take away an admin' },
  { name: 'newchannel', arg: 'name', help: 'Add a text channel' },
  { name: 'deletechannel', arg: 'channel', help: 'Delete a text channel and its messages' },
  { name: 'newvoice', arg: 'name', help: 'Add a voice channel' },
  { name: 'deletevoice', arg: 'voice channel', help: 'Delete a voice channel (its people leave voice)' },
  { name: 'password', arg: 'new password', help: 'Change the room password (people here stay)' },
  { name: 'poll', arg: 'question | option | option', help: 'Ask the channel: /poll [2h] Which song? | Wonderwall | Creep', everyone: true },
  { name: 'nick', arg: 'name', help: 'Change your name in this room', everyone: true },
  { name: 'topic', arg: 'topic', help: "Set this channel's topic (empty clears it)" },
  { name: 'babytalk', help: 'Turn every new message into baby talk, or back (/babytalk on, /babytalk off) 🍼' },
  { name: 'claim', help: 'Become the admin of a room that has none', anyone: true }
];
const amAdmin = () => !!state.members.find((m) => m.id === state.me)?.admin;
const myCommands = () => COMMANDS.filter((c) => c.everyone || (c.anyone ? !state.members.some((m) => m.admin) : amAdmin()));
const admin = (what, extra) => send({ t: 'admin', do: what, ...extra });
function notice(text) {
  const li = el('li', { className: 'notice', textContent: text });
  if ($('settings-dialog').open) $('settings-status').textContent = text; // e.g. "Admins can't be removed", seen where you clicked
  if ($('events-dialog').open && Date.now() - eventAsked < 3000) $('event-error').textContent = text; // a refused scheduled jam
  $('messages').append(li);
  li.scrollIntoView({ block: 'end' });
}

// What to suggest for the text so far: commands while typing the first word, then a person's or channel's name.
/** @returns {{ text: string, label: any, help: string, pic?: string }[]} */
function suggestions(text) {
  const m = /^\/(\S*)(?: (.*))?$/s.exec(text);
  if (!m) return mentionSuggestions(text) ?? emojiSuggestions(text) ?? [];
  const [, word, rest] = m;
  if (rest === undefined) {
    return myCommands()
      .filter((c) => c.name.startsWith(word.toLowerCase()))
      .map((c) => ({ text: `/${c.name}${c.arg ? ' ' : ''}`, label: `/${c.name}${c.arg ? ` <${c.arg}>` : ''}`, help: c.help }))
      .filter((s) => s.text !== text);
  }
  const cmd = myCommands().find((c) => c.name === word.toLowerCase());
  const pool =
    cmd?.arg === 'person'
      ? state.members.filter((x) => x.id !== state.me || cmd.name === 'unadmin').map((x) => x.name)
      : cmd?.arg === 'channel'
        ? state.channels
        : cmd?.arg === 'voice channel'
          ? state.voiceChannels
          : [];
  return pool.filter((s) => s.toLowerCase().startsWith(rest.toLowerCase()) && s !== rest).map((s) => ({ text: `/${cmd.name} ${s}`, label: s, help: '' }));
}
// A command runs (true). /word that is no command says so and is never sent; anything else (/r/music, a path) is chat.
function runCommand(text) {
  const [, word = '', rest = ''] = /^\/(\S+)(?: (.*))?$/s.exec(text) ?? [];
  const cmd = COMMANDS.find((c) => c.name === word.toLowerCase());
  const arg = rest.trim();
  // /ee (admins only; .claude/notes/chat.md): no suggestion or help entry, and for anyone else just an unknown command
  if (word.toLowerCase() === 'ee' && amAdmin()) {
    const [, op = '', phrase = ''] = /^(\S*)\s*(.*)$/s.exec(arg);
    if (!op) notice(state.ee?.length ? `Phrases: ${state.ee.join(', ')}` : 'No phrases yet.');
    else admin('ee', { op: op.toLowerCase(), phrase });
    return true;
  }
  if (!cmd) {
    if (!/^[a-z]+$/i.test(word)) return false;
    notice(`Unknown command: /${word}`);
    return true;
  }
  if (cmd.name === 'poll') {
    sendPoll(arg);
    return true;
  }
  if (cmd.name === 'babytalk') {
    const say = arg.toLowerCase();
    if (say && say !== 'on' && say !== 'off') notice('Type /babytalk, /babytalk on or /babytalk off');
    else admin('babytalk', { on: say ? say === 'on' : !state.babytalk }); // the room checks you're an admin
    return true;
  }
  if (cmd.name === 'topic') {
    if (state.dm) notice('A topic belongs to a channel.');
    else admin('topic', { name: state.channel, text: arg });
    return true;
  }
  if (cmd.arg && !arg) notice(`Type /${cmd.name} <${cmd.arg}>`);
  else if (cmd.arg === 'person') {
    const who = state.members.find((m) => m.name.toLowerCase() === arg.toLowerCase());
    if (who) admin(cmd.name, { id: who.id });
    else notice(`Nobody called "${arg}" is in the room.`);
  } else if (cmd.name === 'password') changePassword(arg);
  else if (cmd.name === 'nick')
    send({ t: 'rename', name: arg }); // as clicking your name (people.js endRename): the room answers
  else admin(cmd.name, { name: arg });
  return true;
}
// our own reconnects need the new password: saved once the room says it changed (a refusal keeps the old one)
let newPassword = null;
function changePassword(password) {
  newPassword = password;
  admin('password', { password });
}
function passwordNotice(text) {
  if (newPassword === null || !text.startsWith('Password changed.')) return;
  $('password').value = newPassword;
  saveRoom(state.address, newPassword);
  newPassword = null;
}
// kick, ban, admin or unadmin someone (person dialog, room settings); asks first before a kick, a ban or dropping your own admin
function act(what, m, done) {
  if (!m) return;
  const go = () => {
    admin(what, { id: m.id });
    done?.();
  };
  if (what === 'ban') ask(`Ban ${m.name}? Nobody on their internet connection can join until you let everyone banned back in.`, 'Ban', go);
  else if (what === 'kick') ask(`Kick ${m.name}? They can rejoin with the password.`, 'Kick', go);
  else if (what === 'unadmin' && m.id === state.me) ask("Remove your own admin? You'll lose admin in this room.", 'Remove my admin', go);
  else go();
}
// The page's own "are you sure?" (#confirm-dialog): then() runs only on its red button. It opens in the window whose
// click or key asked (the mixer's or the song's own window: popOut), else in this page; dock() brings it back.
function ask(text, yes, then) {
  const d = $('confirm-dialog'),
    here = /** @type {Node} */ (window.event?.target)?.ownerDocument ?? document; // the event being handled, in any of our windows
  if (d.open) d.close(); // open in another window: moving it would drop its modal state and showModal would throw
  if (d.ownerDocument !== here) here.body.append(d);
  $('confirm-text').textContent = text;
  $('confirm-yes').textContent = yes;
  $('confirm-yes').onclick = then; // on the click itself (the close event was sometimes missed); the form then closes the dialog
  d.showModal();
}

let pick = 0;
function showSuggest() {
  const list = suggestions($('chat-input').value);
  pick = Math.min(pick, Math.max(0, list.length - 1));
  $('suggest').hidden = !list.length;
  $('suggest').replaceChildren(
    ...list.map((s, i) => {
      const li = el(
        'li',
        { id: `suggest-${i}`, role: 'option', className: 'suggest-item' },
        el('strong', {}, ...(s.pic ? [el('img', { className: 'emoji', src: s.pic, alt: '' })] : []), s.label),
        el('span', { textContent: s.help })
      );
      li.setAttribute('aria-selected', i === pick);
      li.onmousedown = (e) => {
        e.preventDefault();
        choose(s);
      }; // before the input's blur hides the list
      return li;
    })
  );
  // the picked one, said while arrowing (a textarea can't be a combobox: its textbox role takes aria-activedescendant)
  if (list.length) $('chat-input').setAttribute('aria-activedescendant', `suggest-${pick}`);
  else $('chat-input').removeAttribute('aria-activedescendant');
  return list;
}
function hideSuggest() {
  $('suggest').hidden = true;
  $('chat-input').removeAttribute('aria-activedescendant');
}
function choose(s) {
  $('chat-input').value = s.text;
  pick = 0;
  showSuggest();
  $('chat-input').focus();
}
$('chat-input').addEventListener('input', () => {
  pick = 0;
  showSuggest();
});
$('chat-input').addEventListener('blur', hideSuggest);
$('chat-input').addEventListener('keydown', (e) => {
  if ($('suggest').hidden) return;
  const list = suggestions($('chat-input').value),
    to = listKeys(e, list.length, pick);
  if (to !== undefined) {
    pick = to;
    showSuggest();
  } else if (e.key === 'Tab' || e.key === 'Enter') {
    e.preventDefault();
    choose(list[pick]);
  } else if (e.key === 'Escape') hideSuggest();
});
// a command started in the message box, its suggestions open (the + by Text and Voice channels, the / button)
function typeCommand(text) {
  showTab('chat');
  setView('chat');
  $('chat-input').value = text;
  $('chat-input').focus();
  showSuggest();
}
$('add-channel').onclick = () => typeCommand('/newchannel ');
const personMember = () => state.members.find((m) => m.id === personId);
$('person-kick').onclick = () => act('kick', personMember(), () => $('person-dialog').close());
$('person-ban').onclick = () => act('ban', personMember(), () => $('person-dialog').close());
$('person-op').onclick = () => act(personMember()?.admin ? 'unadmin' : 'admin', personMember());

// ---------- room settings: what the admin commands do, as a dialog (the gear by the room name), like Discord's ----------
// renderAdmin runs after every message from the room (signals and chat too, several a second in a call), so the open
// dialog is rebuilt only when what it shows changed: a rebuild between press and release would swallow the click.
let adminShown = '';
function renderAdmin() {
  $('settings-btn').hidden = !amAdmin();
  $('cmd-btn').hidden = !myCommands().some((c) => !c.everyone); // /poll is everyone's: it doesn't show the admin button
  if (!$('settings-dialog').open) return;
  if (!amAdmin()) return $('settings-dialog').close();
  $('set-open').checked = state.open; // the room's word, not the click: a refused or cancelled change flips back
  $('set-open-hint').textContent = isRoom(state.address)
    ? "Anyone who knows the room's name can join and read its chat. Kick and ban still work. Admins use their admin key, not the password."
    : 'Anyone who can reach this computer (your network, Tailscale) can join and read its chat, until you stop hosting.';
  const shown = JSON.stringify([state.me, state.address, state.channels, state.voiceChannels, state.members.map((m) => [m.id, m.name, m.admin]), state.drive, state.emoji?.map((e) => e.name)]);
  if (shown === adminShown) return;
  adminShown = shown;
  const focused = document.activeElement?.dataset.key; // keep keyboard focus across the redraw
  const row = (name, ...buttons) => el('li', {}, el('span', { className: 'set-name' }, ...[name].flat()), ...buttons); // name: text, or text and icons
  const button = (key, text, label, onclick, className = 'secondary') => {
    const b = el('button', { type: 'button', className, textContent: text, title: label, onclick });
    b.setAttribute('aria-label', label);
    b.dataset.key = key;
    return b;
  };
  const trash = (key, label, question, then) =>
    setIcon(
      button(key, '', label, () => ask(question, 'Delete', then), 'btn-ghost set-del'),
      'trash-2',
      label
    );
  $('set-channels').replaceChildren(
    ...state.channels.map((c) =>
      row(
        `# ${c}`,
        trash(`text:${c}`, `Delete #${c}`, `Delete #${c}? Its messages are deleted too.`, () => admin('deletechannel', { name: c }))
      )
    )
  );
  $('set-voice').replaceChildren(
    ...state.voiceChannels.map((v) =>
      row(
        [el('span', { className: 'tag-icon' }, iconOf('volume-2')), ' ', voiceTitle(v)],
        trash(`voice:${v}`, `Delete voice channel ${v}`, `Delete the voice channel ${v}?`, () => admin('deletevoice', { name: v }))
      )
    )
  );
  $('set-members').replaceChildren(
    ...state.members.map((m) => {
      const op = m.admin
        ? button(`${m.id}:unadmin`, 'Remove admin', `Remove admin from ${m.name}`, () => act('unadmin', m), m.id === state.me ? 'btn-ghost' : 'secondary')
        : button(`${m.id}:admin`, 'Make admin', `Make ${m.name} admin`, () => act('admin', m));
      // admins can't be kicked or banned (take their admin first); you can only drop your own admin
      return row(
        [`${m.name}${m.id === state.me ? ' (you)' : ''}`, ...(m.admin ? [' ', tagIcon('crown', 'Admin', 'admin')] : [])],
        op,
        ...(m.admin ? [] : [button(`${m.id}:kick`, 'Kick', `Kick ${m.name}`, () => act('kick', m)), button(`${m.id}:ban`, 'Ban', `Ban ${m.name}`, () => act('ban', m), 'danger')])
      );
    })
  );
  $('set-emoji').replaceChildren(
    ...(state.emoji ?? []).map((e) =>
      row(
        [emojiNode(`:${e.name}:`), `:${e.name}:`],
        trash(`emoji:${e.name}`, `Delete :${e.name}:`, `Delete :${e.name}:? Messages using it show its name instead.`, () => send({ t: 'emoji', do: 'remove', name: e.name }))
      )
    )
  );
  $('set-password-section').hidden = !isRoom(state.address); // a hosted room's password is set in the host's app
  const drive = state.drive;
  $('set-drive-section').hidden = !drive;
  if (drive) {
    $('set-drive-status').textContent = drive.linked
      ? `Linked${drive.email ? ` to ${drive.email}` : ''}: new jam recordings go to its "Ping Floyd: <room>" folder.`
      : (drive.error ?? "Not linked: jam recordings use the room server's storage (200 MB).");
    $('set-drive-link').textContent = drive.linked ? 'Unlink Google Drive' : 'Link Google Drive';
    if (drive.linked) $('set-drive-go').hidden = true;
  }
  if (focused)
    $('settings-dialog')
      .querySelector(`[data-key="${CSS.escape(focused)}"]`)
      ?.focus();
}
$('settings-btn').onclick = () => {
  $('settings-status').textContent = '';
  adminShown = '';
  $('settings-dialog').showModal();
  renderAdmin();
};
// every dialog's × (not the mixer's or the song's: they close their own way). type="button", not the form's submit: Enter in
// a field submits with the form's first submit button, and the × comes first. The reply bar's × (#reply-cancel) is in no dialog
for (const x of document.querySelectorAll('.dialog-x:not(#mixer *, #jam-dialog *)')) x.addEventListener('click', () => x.closest('dialog')?.close());
const addFrom = (input, what) => (e) => {
  e.preventDefault();
  admin(what, { name: $(input).value });
  $(input).value = '';
};
$('set-channel-form').onsubmit = addFrom('set-channel-name', 'newchannel');
$('set-voice-form').onsubmit = addFrom('set-voice-name', 'newvoice');
$('set-password-form').onsubmit = (e) => {
  e.preventDefault();
  if ($('set-password').value !== $('set-password2').value) return ($('settings-status').textContent = "The passwords don't match.");
  changePassword($('set-password').value);
  $('set-password-form').reset();
};
$('set-unban').onclick = () => admin('unban');
$('set-open').onchange = () => {
  const on = $('set-open').checked;
  $('set-open').checked = state.open;
  if (!on) return admin('open', { open: false });
  ask("Let anyone join without the password? Anyone who finds the room can come in. The room's password stays, for when you turn this off.", 'Let anyone join', () => admin('open', { open: true }));
};
// a room emoji (#288): the picture made small on a canvas (a PNG; a GIF's first frame), under rules.js's 8 KB
const EMOJI_PIC_MAX = 8192; // rules.js's (shared.test.js)
async function emojiFrom(file) {
  const bmp = await createImageBitmap(file);
  try {
    for (const size of [64, 48, 32]) {
      const c = el('canvas', { width: size, height: size }),
        k = size / Math.max(bmp.width, bmp.height),
        w = bmp.width * k,
        h = bmp.height * k;
      c.getContext('2d').drawImage(bmp, (size - w) / 2, (size - h) / 2, w, h); // the whole picture, centered (transparent around it)
      const pic = c.toDataURL('image/png');
      if (pic.length <= EMOJI_PIC_MAX) return pic;
    }
    return null;
  } finally {
    bmp.close();
  }
}
$('set-emoji-form').onsubmit = async (e) => {
  e.preventDefault();
  const name = $('set-emoji-name').value.trim().toLowerCase().replace(/^:|:$/g, ''),
    file = $('set-emoji-file').files[0];
  const pic = file && (await emojiFrom(file).catch(() => null));
  if (!pic) return ($('settings-status').textContent = "That picture couldn't be used. Try a PNG, JPEG or GIF.");
  send({ t: 'emoji', do: 'add', name, pic }); // the room checks the name and says why it can't
  $('set-emoji-form').reset();
};
$('set-drive-link').onclick = () => {
  if (!state.drive?.linked) {
    state.driveAsked = true;
    return send({ t: 'drive', do: 'link' });
  }
  ask("Unlink Google Drive? Recordings already there stay in that Drive, but won't play here until it is linked again.", 'Unlink', () => send({ t: 'drive', do: 'unlink' }));
};
// the commands you can use, each with its help: the same list as typing "/"; picking one fills the message box
$('cmd-btn').onclick = () => typeCommand('/');
