// Admin commands (/ in chat) and the room settings dialog.
// A page module importing app.js's names (index.html's order; load-time code uses only earlier files).
// ---------- admin commands: type / in chat (with suggestions), or the buttons on a person and by Text channels ----------
import './scenes.js';
import { eeNorm, squeeze } from './beth.js';
import { MAGIC_STYLES, MAGIC_SOUNDS, MAGIC } from './magic.js';
import { state, send, el, $, saveRoom, listKeys, showTab, isRoom, setIcon, iconOf } from './app.js';
import { uiToggle, uiRow, uiSegments, uiInfo, uiMenu, uiPicker, uiToast } from './ui.js';
import { mentionSuggestions, emojiSuggestions, sendPoll, emojiNode, openEmoji } from './chat.js';
import { personId, tagIcon } from './people.js';
import { setView, voiceTitle } from './voice.js';
import { magicParty, magicMini } from './soundboard.js';
import { eventAsked } from './events.js';
type Command = { name: string; arg?: string; help: string; everyone?: boolean; anyone?: boolean };
const COMMANDS: Command[] = [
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
const admin = (what: string, extra?: object) => send({ t: 'admin', do: what, ...extra });
function notice(text: string) {
  const li = el('li', { className: 'notice', textContent: text });
  if ($('settings-dialog').open) $('settings-status').textContent = text; // e.g. "Admins can't be removed", seen where you clicked
  if ($('events-dialog').open && Date.now() - eventAsked < 3000) $('event-error').textContent = text; // a refused scheduled jam
  $('messages').append(li);
  li.scrollIntoView({ block: 'end' });
}

// What to suggest for the text so far: commands while typing the first word, then a person's or channel's name.
function suggestions(text: string): { text: string; label: any; help: string; pic?: string }[] {
  const m = /^\/(\S*)(?: (.*))?$/s.exec(text);
  if (!m) return mentionSuggestions(text) ?? emojiSuggestions(text) ?? [];
  const [, word = '', rest] = m;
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
  return pool.filter((s: string) => s.toLowerCase().startsWith(rest.toLowerCase()) && s !== rest).map((s) => ({ text: `/${cmd!.name} ${s}`, label: s, help: '' }));
}
// A command runs (true). /word that is no command says so and is never sent; anything else (/r/music, a path) is chat.
function runCommand(text: string) {
  const [, word = '', rest = ''] = /^\/(\S+)(?: (.*))?$/s.exec(text) ?? [];
  const cmd = COMMANDS.find((c) => c.name === word.toLowerCase());
  const arg = rest.trim();
  // /ee (admins only; .claude/notes/chat.md): no suggestion or help entry, and for anyone else just an unknown command
  if (word.toLowerCase() === 'ee' && amAdmin()) {
    const [, op = '', phrase = ''] = /^(\S*)\s*(.*)$/s.exec(arg)!;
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
    send({ t: 'rename', name: arg }); // as clicking your name (people.ts endRename): the room answers
  else admin(cmd.name, { name: arg });
  return true;
}
// our own reconnects need the new password: saved once the room says it changed (a refusal keeps the old one)
let newPassword: string | null = null;
function changePassword(password: string) {
  newPassword = password;
  admin('password', { password });
}
function passwordNotice(text: string) {
  if (newPassword === null || !text.startsWith('Password changed.')) return;
  $('password').value = newPassword;
  saveRoom(state.address!, newPassword);
  newPassword = null;
  uiToast(['Password saved']);
}
// kick, ban, admin or unadmin someone (person dialog, room settings); asks first before a kick, a ban or dropping your own admin
function act(what: string, m: { id: number; name: string } | undefined, done?: () => void) {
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
function ask(text: string, yes: string, then: (() => void) | null = null) {
  const d = $('confirm-dialog'),
    here = (window.event?.target as Node | undefined)?.ownerDocument ?? document; // the event being handled, in any of our windows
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
      li.onmousedown = (e: MouseEvent) => {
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
function choose(s: { text: string }) {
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
$('chat-input').addEventListener('keydown', (e: KeyboardEvent) => {
  if ($('suggest').hidden) return;
  const list = suggestions($('chat-input').value),
    to = listKeys(e, list.length, pick);
  if (to !== undefined) {
    pick = to;
    showSuggest();
  } else if (e.key === 'Tab' || e.key === 'Enter') {
    e.preventDefault();
    choose(list[pick]!);
  } else if (e.key === 'Escape') {
    e.preventDefault(); // only the suggestions go (chat.js: Esc marks read)
    hideSuggest();
  }
});
// a command started in the message box, its suggestions open (the + by Text and Voice channels, the / button)
function typeCommand(text: string) {
  showTab('chat');
  setView('chat');
  $('chat-input').value = text;
  $('chat-input').focus();
  showSuggest();
}
$('add-channel').onclick = () => typeCommand('/newchannel ');
const personMember = () => state.members.find((m) => m.id === personId);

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
  $('set-open-hint').textContent = isRoom(state.address!)
    ? "Anyone who knows the room's name can join and read its chat. Kick and ban still work. Admins use their admin key, not the password."
    : 'Anyone who can reach this computer (your network, Tailscale) can join and read its chat, until you stop hosting.';
  const shown = JSON.stringify([
    state.me,
    state.address,
    state.channels,
    state.voiceChannels,
    state.members.map((m) => [m.id, m.name, m.admin]),
    state.drive,
    state.emoji?.map((e) => e.name),
    state.magic
  ]);
  if (shown === adminShown) return;
  adminShown = shown;
  const focused = document.activeElement?.dataset.key; // keep keyboard focus across the redraw
  const row = (name: string | (string | Node)[], ...buttons: Node[]) => el('li', {}, el('span', { className: 'set-name' }, ...[name].flat()), ...buttons); // name: text, or text and icons
  const button = (key: string, text: string, label: string, onclick: () => void, className = 'secondary') => {
    const b = el('button', { type: 'button', className, textContent: text, title: label, onclick });
    b.setAttribute('aria-label', label);
    b.dataset.key = key;
    return b;
  };
  const trash = (key: string, label: string, question: string, then: () => void) =>
    setIcon(
      button(key, '', label, () => ask(question, 'Delete', then), 'btn-ghost set-del'),
      'trash-2',
      label
    );
  $('set-channels').replaceChildren(
    ...state.channels.map((c: string) =>
      row(
        `# ${c}`,
        trash(`text:${c}`, `Delete #${c}`, `Delete #${c}? Its messages are deleted too.`, () => admin('deletechannel', { name: c }))
      )
    )
  );
  $('set-voice').replaceChildren(
    ...state.voiceChannels.map((v: string) =>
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
    ...(state.emoji ?? []).map((e: { name: string }) =>
      row(
        [emojiNode(`:${e.name}:`), `:${e.name}:`],
        trash(`emoji:${e.name}`, `Delete :${e.name}:`, `Delete :${e.name}:? Messages using it show its name instead.`, () => send({ t: 'emoji', do: 'remove', name: e.name }))
      )
    )
  );
  renderMagic();
  $('set-password-section').hidden = !isRoom(state.address!); // a hosted room's password is set in the host's app
  $('set-delete-row').hidden = !isRoom(state.address!) && state.address !== '127.0.0.1'; // a hosted room: only the host's own app deletes it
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
  admin('magic', { op: 'get' }); // the room's magic words: sent to admins only, when asked
  $('settings-dialog').showModal();
  renderAdmin();
};
$('set-leave').onclick = () => ($('settings-dialog').close(), $('leave-room').click()); // Danger zone: Leave room asks first
$('set-delete').onclick = () =>
  ask(`Delete ${$('room-name').textContent} for everyone? Its chat, songs and settings are gone for good.`, 'Delete', () => ($('settings-dialog').close(), admin('deleteroom')));
// every dialog's × (not the mixer's or the song's: they close their own way). type="button", not the form's submit: Enter in
// a field submits with the form's first submit button, and the × comes first. The reply bar's × (#reply-cancel) is in no dialog
for (const x of document.querySelectorAll('.dialog-x:not(#mixer *, #jam-dialog *)')) x.addEventListener('click', () => x.closest('dialog')?.close());
const addFrom = (input: string, what: string) => (e: Event) => {
  e.preventDefault();
  admin(what, { name: $(input).value });
  $(input).value = '';
};
$('set-channel-form').onsubmit = addFrom('set-channel-name', 'newchannel');
$('set-voice-form').onsubmit = addFrom('set-voice-name', 'newvoice');
$('set-password-form').onsubmit = (e: Event) => {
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
const EMOJI_PIC_MAX = rules.EMOJI_PIC_MAX;
async function emojiFrom(file: Blob) {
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
$('set-emoji-form').onsubmit = async (e: Event) => {
  e.preventDefault();
  const name = $('set-emoji-name').value.trim().toLowerCase().replace(/^:|:$/g, ''),
    file = $('set-emoji-file').files[0];
  if (!file) return ($('settings-status').textContent = 'Choose a picture for it first.');
  const pic = await emojiFrom(file).catch(() => null);
  if (!pic) return ($('settings-status').textContent = "That picture couldn't be used. Try a PNG, JPEG or GIF.");
  send({ t: 'emoji', do: 'add', name, pic }); // the room checks the name and says why it can't
  $('set-emoji-form').reset();
};
// its picture: a button showing the chosen one (the native file input stays hidden)
const paintEmojiPick = () => {
  const f = $('set-emoji-file').files[0],
    b = $('set-emoji-pick');
  URL.revokeObjectURL(b.querySelector('img')?.src ?? '');
  b.replaceChildren(f ? el('img', { src: URL.createObjectURL(f), alt: '' }) : iconOf('upload'), el('span', { textContent: f?.name ?? 'Picture' }));
};
$('set-emoji-pick').onclick = () => $('set-emoji-file').click();
$('set-emoji-file').onchange = paintEmojiPick;
$('set-emoji-form').onreset = () => setTimeout(paintEmojiPick); // after the reset has cleared the file
$('set-drive-link').onclick = () => {
  if (!state.drive?.linked) {
    state.driveAsked = true;
    return send({ t: 'drive', do: 'link' });
  }
  ask("Unlink Google Drive? Recordings already there stay in that Drive, but won't play here until it is linked again.", 'Unlink', () => send({ t: 'drive', do: 'unlink' }));
};
// ---------- magic words (#721): Room settings' list (admins only: the room never sends it to anyone else) ----------
// Each word a row: its tile (a click previews it, for you only), its words and what it does, an on/off switch (the
// room's word, not the click: a refused change flips back). The room's own words first, with ⋯ to edit or delete them.
// a room's own magic word (rules.js magicOf)
type Custom = { word: string; emoji: string[]; style: string; sound: string; on: boolean };
const magicSays = (c: Custom) => `${MAGIC_STYLES.find(([s]) => s === c.style)?.[1] ?? c.style} · ${MAGIC_SOUNDS.find(([s]) => s === c.sound)?.[1] ?? 'None'} sound`;
function magicRow(label: string, desc: string, tile: string, on: boolean, change: object, marker: object, menu: HTMLElement | null = null) {
  const t = uiToggle({ checked: on, ariaLabel: `${label}: on` });
  t.dataset.key = `mw:${label}`;
  t.onchange = () => {
    const v = t.checked;
    t.checked = on;
    admin('magic', { ...change, on: v });
  };
  const play = el(
    'button',
    { type: 'button', className: 'mw-tile', title: 'Preview (only you see it)', ariaLabel: `Preview ${label}` },
    el('span', { textContent: tile }),
    el('span', { className: 'mw-tile-play' }, iconOf('play'))
  );
  play.onclick = () => magicParty(marker, true);
  const row = uiRow(label, desc, t);
  row.classList.add('mw-row');
  if (!on) row.classList.add('off');
  row.prepend(play);
  if (menu) row.querySelector('.ui-row-ctl')!.prepend(menu);
  return row;
}
function renderMagic() {
  const m = state.magic;
  if (!m) return $('set-magic').replaceChildren(el('p', { className: 'hint', textContent: 'Loading…' }));
  const allOn = !m.off.length && m.custom.every((c: Custom) => c.on),
    allOff = m.off.length === MAGIC.length && m.custom.every((c: Custom) => !c.on);
  const all = uiSegments(
    { ariaLabel: 'All magic words' },
    [
      ['on', 'All on'],
      ['off', 'All off']
    ],
    allOn ? 'on' : allOff ? 'off' : ''
  );
  all.onchange = () => admin('magic', { op: 'all', on: all.value === 'on' });
  $('set-magic-tools').replaceChildren(
    uiInfo('A word in a chat message sets off its animation for everyone (and its sound, for those with message sounds on). Only admins see this list: finding them is the fun.', 'magic words'),
    all
  );
  const add = el('button', { type: 'button', className: 'secondary mw-add' }, iconOf('plus'), ' Add magic word');
  add.onclick = () => editMagic();
  add.disabled = m.custom.length >= rules.MAGIC_MAX;
  const group = (title: string, rows: Node[]) => el('div', { className: 'mw-group', role: 'group', ariaLabel: title }, el('h4', { className: 'mw-group-h', textContent: title }), ...rows);
  $('set-magic').replaceChildren(
    group('This room’s', [
      ...m.custom.map((c: Custom) =>
        magicRow(
          c.word,
          magicSays(c),
          c.emoji.join(''),
          c.on,
          { op: 'toggle', word: c.word },
          c,
          uiMenu({ ariaLabel: `More for ${c.word}` }, [
            ['Edit', () => editMagic(c)],
            ['Delete', () => ask(`Delete the magic word "${c.word}"?`, 'Delete', () => admin('magic', { op: 'remove', word: c.word }))]
          ])
        )
      ),
      add
    ]),
    group(
      'Built in',
      MAGIC.map((b) => magicRow(b.words.filter((w) => /\p{L}/u.test(w)).join(', '), b.says, b.icon, !m.off.includes(b.id), { op: 'toggle', id: b.id }, { id: b.id }))
    )
  );
}
// + Add magic word, or a custom one's Edit (was: it): the word, a style from live tiles, one to three emoji, a sound
function editMagic(was: Custom | null = null) {
  let emoji: string[] = was ? [...was.emoji] : [];
  const word = el('input', { type: 'text', maxLength: 40, required: true, autocomplete: 'off', placeholder: 'e.g. purple monkey', value: was?.word ?? '' });
  const styles = el('div', { className: 'mw-styles', role: 'radiogroup', ariaLabel: 'Style' });
  const chips = el('div', { className: 'mw-emoji' });
  const sound = uiPicker(
    { ariaLabel: 'Sound' },
    MAGIC_SOUNDS.map(([value, label, desc], i) => ({ value, label, desc, icon: ['volume-x', 'audio-lines', 'music', 'bell-ring', 'metronome'][i] })),
    was?.sound ?? ''
  );
  const style = () => styles.querySelector('input:checked')?.value ?? 'rain';
  const paintStyles = (pick: string) =>
    styles.replaceChildren(
      ...MAGIC_STYLES.map(([value, name, desc]) =>
        el(
          'label',
          { className: 'mw-style' },
          el('input', { type: 'radio', name: 'mw-style', value, checked: value === pick }),
          magicMini(value, emoji.length ? emoji : ['✨']),
          el('b', { textContent: name }),
          el('small', { textContent: desc })
        )
      )
    );
  const paintEmoji = () => {
    chips.replaceChildren(
      ...emoji.map((e) => {
        const x = el('button', { type: 'button', className: 'ui-chip mw-chip', ariaLabel: `Remove ${e}`, title: 'Remove' }, el('span', { textContent: e }), iconOf('x'));
        x.onclick = () => {
          emoji = emoji.filter((y) => y !== e);
          paintEmoji();
        };
        return x;
      }),
      ...(emoji.length < 3 ? [pickBtn] : [])
    );
    paintStyles(style());
  };
  const pickBtn = el('button', { type: 'button', className: 'secondary mw-pick' }, iconOf('smile-plus'), ' Add emoji');
  pickBtn.onclick = () =>
    openEmoji((e: string) => {
      if (e.startsWith(':')) return ($('magic-error').textContent = "Room emoji can't be used here: pick a regular one.");
      if (!emoji.includes(e)) emoji = [...emoji, e].slice(0, 3);
      $('magic-error').textContent = '';
      paintEmoji();
    });
  paintStyles(was?.style ?? 'rain');
  paintEmoji();
  $('magic-fields').replaceChildren(
    uiRow('Word or phrase', '2–40 letters, numbers and spaces, any case', word),
    el('div', { className: 'mw-field' }, el('span', { className: 'ui-row-label', textContent: 'Style' }), styles),
    el('div', { className: 'mw-field' }, el('span', { className: 'ui-row-label', id: 'mw-emoji-label', textContent: 'Emoji (one to three)' }), chips),
    uiRow('Sound', 'For those with message sounds on', sound)
  );
  chips.setAttribute('aria-labelledby', 'mw-emoji-label');
  chips.role = 'group';
  $('magic-title').textContent = was ? 'Edit magic word' : 'Add magic word';
  $('magic-save').textContent = was ? 'Save' : 'Add';
  $('magic-error').textContent = '';
  const marker = () => ({ style: style(), emoji, sound: sound.value });
  $('magic-preview').onclick = () => (emoji.length ? magicParty(marker(), true) : ($('magic-error').textContent = 'Pick an emoji first.'));
  $('magic-cancel').onclick = () => $('magic-dialog').close();
  $('magic-form').onsubmit = (e: Event) => {
    e.preventDefault();
    const w = eeNorm(word.value);
    if (squeeze(w).length < 2) return ($('magic-error').textContent = 'A magic word is 2–40 letters, numbers and spaces.');
    if (!emoji.length) return ($('magic-error').textContent = 'Pick an emoji.');
    if (state.magic?.custom.some((c: Custom) => c.word === w && c.word !== was?.word)) return ($('magic-error').textContent = `"${w}" is already a magic word.`);
    admin('magic', { op: 'save', ...(was && { was: was.word }), word: w, ...marker() }); // the room says why if it can't
    $('magic-dialog').close();
  };
  $('magic-dialog').showModal();
  word.focus();
}
// the commands you can use, each with its help: the same list as typing "/"; picking one fills the message box
$('cmd-btn').onclick = () => typeCommand('/');

export { notice, renderAdmin, passwordNotice, ask, runCommand, hideSuggest, amAdmin, admin, showSuggest, personMember, typeCommand, act, pick, suggestions };
