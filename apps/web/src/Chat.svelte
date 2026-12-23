<script>
  import { runSlash, slashList } from './inviting.svelte.js';
  import Question from './ui/Question.svelte';
  // A text channel or a DM: the messages, who's typing, and the message box. Names and text come from other people:
  // they're only ever set as text ({…} in Svelte), never as markup.
  import { tick } from 'svelte';
  import { core, send, me, notice, isSaved, toggleSaved, shareFile, downloadFile, fileLine, fileKind, composeApply, composeActive, composeEnter, composeEnterSends, suggestions, formatMessage, inbox } from './core.svelte.js';
  import { ui, message } from './page.svelte.js';
  import { draftOf, keepDraft } from './drafts.svelte.js';
  import { longpress } from './longpress.js';
  import MessageMenu from './MessageMenu.svelte';
  import Sheet from './ui/Sheet.svelte';
  import PollCard from './PollCard.svelte';
  import TypingLine from './TypingLine.svelte';
  import { typer, reader } from './chatting.js';
  import Gifs from './Gifs.svelte';
  import Sticker from './Sticker.svelte';
  import { stickerOf } from './stickers.js';
  import Rich from './Rich.svelte';
  import EmojiPicker from './EmojiPicker.svelte';
  import Player from './Player.svelte';
  import Icon from './Icon.svelte';
  import { partied, partyKey } from './effects.svelte.js';
  import Avatar from './Avatar.svelte';
  import { nameOf } from './me.js';
  import { chatRows, firstUnread } from './chat-rows.js';
  import { uploads, store, mine, urls } from './upload.svelte.js';
  import { streamDirect } from './direct.js';


  // an inbox conversation: it stays whichever room we're in, and `member` is set while they're in this one
  const dm = $derived(ui.view.kind === 'dm' && core.inbox.thread?.key === ui.view.with ? core.inbox.thread : null);
  // where the conversation's history is kept, in the desktop's words; only an account's (`a:<id>`) is carried by yours
  function keptOn(key) {
    const a = core.account.signedIn;
    if (!a || !key.startsWith('a:') || key.includes(' ')) return 'Kept on this device only. Rooms pass direct messages on and never store them.';
    if (a.keyless) return "History isn't synced: type your password in the account dialog first. Kept on this device only.";
    return {
      not: "History isn't synced yet. Kept on this device only.",
      synced: "Kept on your devices, encrypted on your account. Pictures aren't kept.",
      busy: 'Your account takes no more direct messages for now (too many today, or its server is full). New ones are kept on this device and sync later.',
      full: "Your account is full, so the oldest messages are only on this device. The rest are on your account, encrypted. Pictures aren't kept."
    }[a.dms];
  }
  const channel = $derived(ui.view.kind === 'channel' ? core.chat.channels.find((c) => c.name === ui.view.name) : null);
  const messages = $derived(dm?.messages ?? channel?.messages ?? []);
  const admin = $derived(!!me()?.admin);

  // Room remounts this per conversation: what was half-typed here comes back (drafts.svelte.js)
  const conv = ui.view.kind === 'dm' ? `dm:${ui.view.with}` : ui.view.name;
  const draft = draftOf(conv);
  let text = $state(draft?.text ?? '');
  let reply = $state(draft?.reply ?? null); // {id, name, text}
  let editing = $state(draft?.editing ?? null); // the message being edited
  $effect(() => keepDraft(conv, { text, reply, editing }));
  let actions = $state(null); // the message whose action sheet is open
  let reactTo = $state(null); // the message the emoji picker reacts to
  let forwarding = $state(null); // the message to forward
  // its writer, when that's someone else who's still here (today's Message <name>)
  const writer = (m) => !core.inbox.off && core.people.members.find((p) => !p.isMe && (p.id === m.from || p.name === m.name));
  function forward(cmd, to) {
    const m = forwarding;
    forwarding = null;
    send(cmd, { ...to, src: { channel: m.from_channel, id: m.id } });
  }
  let picking = $state(false); // the GIF picker
  let list = $state();
  let box = $state();
  $effect(() => {
    const name = ui.mention;
    if (!name || !box) return;
    ui.mention = null;
    box.setRangeText(`@${name} `, box.selectionStart, box.selectionEnd, 'end');
    text = box.value;
    box.focus();
  });

  // read while we look at it (and the tab is visible): the dot on ☰ and the Chat tab clears
  const reading = reader();
  $effect(() => {
    if (ui.phone && ui.tab !== 'chat') return reading.leave();
    if (!ui.visible) return;
    if (channel) reading.see(channel); // a conversation: Inbox.svelte
  });

  // today's list: the New line as it was on opening, bylines from who is (or was) here
  const unreadAtOpen = channel?.unread ?? 0;
  let newKey = $state(null);
  let newSince = $state(null); // {n, at}: the New bar's words, gone once read
  $effect(() => {
    if (newKey || !unreadAtOpen || !messages.length) return;
    newKey = firstUnread(messages, unreadAtOpen);
    const m = messages.find((x) => x.key === newKey);
    if (m) newSince = { n: unreadAtOpen, at: m.ts };
  });
  const rows = $derived(chatRows(messages, newKey));
  const HISTORY = 100; // what a join brings per channel (rules.ts SEND): fewer means the channel starts here
  const people = $derived(new Map([...core.people.offline, ...core.people.members].map((p) => [p.name, p])));
  const opened = Date.now();
  let popped = $state(''); // `${id} ${emoji}`: your own click, never someone else's
  let away = $state(false); // scrolled up
  let below = $state(0); // messages that arrived meanwhile
  let newAbove = $state(false);
  function onscroll() {
    if (!list) return; // a last scroll event while the list is taken down
    away = list.scrollHeight - list.scrollTop - list.clientHeight >= 80;
    if (!away) below = 0;
    const line = list.querySelector('.new-line');
    newAbove = !!line && line.getBoundingClientRect().bottom < list.getBoundingClientRect().top;
  }
  let count = 0;
  $effect(() => {
    const n = messages.length;
    if (away && count && n > count) below += n - count;
    count = n;
  });
  const smooth = () => (matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth');
  const jump = () => list.scrollTo({ top: list.scrollHeight, behavior: smooth() });
  const jumpNew = () => list.querySelector('.new-line')?.scrollIntoView({ block: 'center', behavior: smooth() });
  const readNew = () => ((newSince = null), send('markRead', { channel: channel.name }));
  const since = (at) => {
    const d = new Date(at);
    const day = d.toDateString() === new Date().toDateString() ? {} : { month: 'short', day: 'numeric' };
    return d.toLocaleString([], { ...day, hour: 'numeric', minute: '2-digit' });
  };
  const openCard = (name) => people.get(name)?.id != null && (ui.card = people.get(name));

  // opens at the newest message and follows new ones, unless we've scrolled up to read (measured before the update,
  // so a tall new message doesn't count as scrolled up). Room remounts this per conversation.
  let stick = true;
  $effect.pre(() => {
    messages.length;
    if (list) stick = list.scrollHeight - list.scrollTop - list.clientHeight < 80;
  });
  $effect(() => {
    messages.length;
    if (stick && list) list.scrollTop = list.scrollHeight;
  });

  const typed = typer();
  const oninput = () => channel && typed(channel.name, box?.value ?? '');

  const limit = $derived(dm ? 2000 : 4000); // a direct message's is the room's
  function submit(e) {
    e.preventDefault();
    let t = text.trim();
    if (!t) return;
    if (t.length > limit) return notice(`Messages are limited to ${limit} characters.`);
    if (!editing) {
      const typed = runSlash(t, dm ? null : channel?.name); // a / line is a command, never a message (#547)
      if (typed.text === null) return typed.stay || (text = '');
      t = typed.text;
    }
    if (editing) send('edit', { channel: channel.name, id: editing.id, text: t });
    else if (dm) {
      if (!inbox('send', { key: dm.key, text: t })) return notice('Too many messages are already waiting to send here.');
    }
    else if (channel) send('sendChat', { channel: channel.name, text: t, reply });
    text = '';
    reply = editing = null;
  }

  // --- the rich message box: pf-core's compose (marks, lists, Enter) and suggestions over a plain textarea ---
  let form = $state();
  let aa = $state(false); // the formatting bar
  let on = $state([]); // marks at the caret (pressed buttons)
  let sugg = $state([]); // @ # : suggestions
  let pickAt = $state(0);
  let linkAsk = $state(null); // { url } while the link field is open
  let emojis = $state(false);
  const BAR = [
    ['bold', 'Bold', 'bold'], ['italic', 'Italic', 'italic'], ['underline', 'Underline', 'underline'], ['strike', 'Strikethrough', 'strikethrough'],
    ['code', 'Code', 'code'], ['spoiler', 'Spoiler', 'eye-off'], ['link', 'Link', 'link'], ['ul', 'Bulleted list', 'list'], ['ol', 'Numbered list', 'list-ordered'],
    ['quote', 'Quote', 'quote'], ['block', 'Code block', 'square-code'], ['h2', 'Heading', 'heading']
  ];
  const json = JSON.stringify;
  // the live preview: pf-core's format of the draft, drawn by Rich (DOM nodes) under the box; none while it is plain text
  const live = $derived.by(() => {
    if (!text.trim()) return null;
    try {
      const names = core.people.members.map((p) => p.name);
      const t = JSON.parse(formatMessage(text, core.people.members.find((p) => p.isMe)?.name ?? '', JSON.stringify(names)));
      return t.length === 1 && t[0].t === 'para' && t[0].c.every((x) => x.t === 'text') ? null : t;
    } catch {
      return null;
    }
  });
  function refresh() {
    if (!box) return;
    const [s, e] = [box.selectionStart, box.selectionEnd];
    on = JSON.parse(composeActive(text, s, e));
    sugg = s === e && s === text.length && !editing && text.startsWith('/') ? slashList(text, dm ? null : channel?.name) : s === e && /[@#:]\S*$/.test(text.slice(0, s)) ? JSON.parse(suggestions(text.slice(0, s), json(core.people.members.filter((p) => !p.isMe && !p.ghost).map((p) => p.name)), json(core.chat.channels.map((c) => c.name)), json(/:\w{2,}$/.test(text.slice(0, s)) ? core.chat.emoji.map((x) => [x.name, x.pic ?? '']) : []))) : [];
    pickAt = 0;
  }
  async function setBox({ value, start, end }) {
    text = value;
    await tick();
    box.focus();
    box.setSelectionRange(start, end);
    refresh();
  }
  const mark = (name) => setBox(JSON.parse(composeApply(text, box.selectionStart, box.selectionEnd, name)));
  const insert = (str) => {
    const [s, e] = [box?.selectionStart ?? text.length, box?.selectionEnd ?? text.length];
    return setBox({ value: text.slice(0, s) + str + text.slice(e), start: s + str.length, end: s + str.length });
  };
  function bar(name) {
    if (name !== 'link') return mark(name);
    linkAsk = linkAsk ? null : { url: '' };
  }
  function addLink(e) {
    e.preventDefault();
    const url = linkAsk.url.trim();
    if (!/^https?:\/\/[^\s)]+$/i.test(url)) return notice('A link starts with http:// or https://');
    const [s, en] = [box.selectionStart, box.selectionEnd];
    const label = text.slice(s, en).replace(/[\][\n]/g, ' ') || url;
    linkAsk = null;
    const md = `[${label}](${url})`;
    setBox({ value: text.slice(0, s) + md + text.slice(en), start: s + md.length, end: s + md.length });
  }
  function choose(g) {
    const s = box.selectionStart;
    setBox({ value: g.text + text.slice(s), start: g.text.length, end: g.text.length });
  }
  const unreply = () => ((text = editing ? '' : text), (reply = editing = null));
  function keydown(e) {
    if (e.isComposing) return; // an IME's Enter or Tab confirms its candidate
    if (sugg.length) {
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        e.preventDefault();
        pickAt = (pickAt + (e.key === 'ArrowDown' ? 1 : sugg.length - 1)) % sugg.length;
        return;
      }
      if (e.key === 'Tab' || e.key === 'Enter') return e.preventDefault(), choose(sugg[pickAt]);
      if (e.key === 'Escape') return (e.preventDefault(), (sugg = []));
    }
    if (e.key === 'Escape' && (reply || editing)) return e.preventDefault(), e.stopPropagation(), unreply();
    if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey) {
      const m = { b: 'bold', i: 'italic', u: 'underline' }[e.key.toLowerCase()];
      if (m) return e.preventDefault(), mark(m);
    }
    if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
      const [s, en] = [box.selectionStart, box.selectionEnd];
      const next = s === en && composeEnter(text, s);
      if (next) return e.preventDefault(), setBox(JSON.parse(next));
      if (composeEnterSends(text, s)) return e.preventDefault(), form.requestSubmit();
    }
  }
  // a box that grows with its lines (up to ~6), so a list or a code block shows whole
  $effect(() => {
    text;
    if (!box) return;
    const atEnd = list && list.scrollHeight - list.scrollTop - list.clientHeight < 80;
    box.style.height = 'auto';
    box.style.height = `${Math.min(box.scrollHeight + box.offsetHeight - box.clientHeight, 150)}px`;
    if (atEnd) list.scrollTop = list.scrollHeight; // the box grew: the messages above it shrank

  });

  // --- the message action sheet (#648): a long press on a phone, right-click or ⋯ on a computer ---
  function open(m, el) {
    el?.focus({ preventScroll: true }); // the sheet gives the focus back to the message
    actions = m;
  }
  const target = () => (dm ? null : channel?.name);
  const react = (m, emoji) => target() && m.id != null && ((popped = `${m.id} ${emoji}`), send('react', { channel: target(), id: m.id, emoji }));
  const startEdit = (m) => {
    editing = m;
    reply = null;
    text = m.text;
    tick().then(() => box?.focus()); // once the sheet is gone (the page behind it is inert)
  };
  const startReply = (m) => {
    reply = { id: m.id, name: m.name, text: m.text.slice(0, 100) };
    editing = null;
    tick().then(() => box?.focus());
  };
  // A GIF the picker sent: a KLIPY link alone in a message is drawn as the GIF (the link with its ?ww= &hh= &gq=
  // hints). shortcut: only the picker's own links; other image links (pics.ts imageOf) stay text until chat's
  // pictures come to the web (#998).
  function gifOf(text) {
    if (!/^https:\/\/static\.klipy\.com\/ii\/\S+$/.test(text)) return null;
    try {
      const u = new URL(text);
      const n = (k) => (Number(u.searchParams.get(k)) > 0 && Number(u.searchParams.get(k)) < 5000 ? Number(u.searchParams.get(k)) : undefined);
      return { src: u.href, w: n('ww'), h: n('hh'), q: (u.searchParams.get('gq') ?? '').slice(0, 100) };
    } catch {
      return null;
    }
  }
  function sendGif(link) {
    picking = false;
    if (dm) inbox('send', { key: dm.key, text: link });
    else if (channel) send('sendChat', { channel: channel.name, text: link, reply });
    reply = editing = null;
  }
  // --- files in chat (chat.md "Files in chat"): the paperclip, a drop on the chat, a paste with no text ---
  let picker = $state();
  const status = $state({}); // file id -> its status line
  async function sendFile(file) {
    const where = { dm, channel };
    if (where.dm) {
      // a DM is never stored and has no file to download: only a GIF small enough to go whole, to someone here now
      if (!where.dm.member) return notice("A file in a direct message goes only while you're both in this room.");
      const gif = file.type === 'image/gif' ? await previewOf(file) : {};
      if (!gif.image?.startsWith('data:image/gif')) return notice('Only a GIF under 75 KB goes in a direct message: other files go in a text channel.');
      return send('sendDm', { to: where.dm.member, text: fileLine(file.name, file.size), ...gif });
    }
    if (!where.channel) return;
    let text;
    try {
      text = shareFile(file);
    } catch (e) {
      return notice(e.message);
    }
    const id = text.match(/\[file:([\w-]+)\]$/)[1];
    mine[id] = file;
    const p = await previewOf(file);
    const direct = p.image ? ['sendImage', { channel: where.channel.name, text, image: p.image, w: p.w, h: p.h }] : ['sendChat', { channel: where.channel.name, text, reply: null }];
    // a room server stores a file up to its limit (the card says In the room); a bigger one, or a host, goes peer to peer
    const max = core.room.fileMax;
    if (max == null) return send(...direct);
    if (file.size > max) {
      notice(`${file.name} is over ${Math.round(max / 2 ** 20)} MB, so the room doesn't keep it: it's shared straight from you while you're in the room.`, true);
      return send(...direct);
    }
    store(file, { id, channel: where.channel.name, size: file.size, text, image: p.image ?? null, w: p.w ?? null, h: p.h ?? null }, direct);
  }
  // A picture's preview (files.ts previewOf): a GIF under 75 KB as itself, else a JPEG ≤ 800 px under 100 KB
  async function previewOf(file) {
    if (!file.type.startsWith('image/')) return {};
    let bmp;
    try {
      bmp = await createImageBitmap(file);
      const fit = (max) => {
        const k = Math.min(1, max / Math.max(bmp.width, bmp.height));
        return [Math.max(1, Math.round(bmp.width * k)), Math.max(1, Math.round(bmp.height * k))];
      };
      if (file.type === 'image/gif' && file.size < 74980) {
        const image = await new Promise((ok, no) => Object.assign(new FileReader(), { onload: (e) => ok(e.target.result), onerror: no }).readAsDataURL(file));
        const [w, h] = fit(800);
        return { image, w, h };
      }
      for (const [max, q] of [[800, 0.75], [800, 0.55], [600, 0.55], [400, 0.5]]) {
        const [w, h] = fit(max);
        const c = Object.assign(document.createElement('canvas'), { width: w, height: h });
        const g = c.getContext('2d');
        g.fillStyle = '#2b2d31'; // JPEG has no transparency
        g.fillRect(0, 0, w, h);
        g.drawImage(bmp, 0, 0, w, h);
        const image = c.toDataURL('image/jpeg', q);
        if (image.length <= 100000) return { image, w, h };
      }
    } catch {
      // a picture this browser can't read (HEIC): just the file
    } finally {
      bmp?.close();
    }
    return {};
  }
  function onpaste(e) {
    // a copy with only HTML (no plain text): its text, read by an inert parser, never as markup
    const html = !e.clipboardData?.files.length && !e.clipboardData?.getData('text/plain') && e.clipboardData?.getData('text/html');
    if (html) {
      e.preventDefault();
      const doc = new DOMParser().parseFromString(html.slice(0, 200_000).replace(/<br\s*\/?>|<\/(p|div|li|h[1-6])>/gi, '\n$&'), 'text/html');
      doc.querySelectorAll('script,style,template,noscript,head').forEach((n) => n.remove());
      const t = (doc.body.textContent ?? '').replace(/\n{3,}/g, '\n\n').trim();
      return insert(t.replace(/\r\n?/g, '\n').slice(0, 4000));
    }
    const file = e.clipboardData?.files[0];
    const text = e.clipboardData?.getData('text/plain').trim();
    // text pastes as text (Word copies a picture of it too); a Finder copy's text is just its name
    if (!file || (text && text !== file.name)) return;
    e.preventDefault();
    sendFile(file);
  }
  // files dropped anywhere on the page (a drop that misses would open the file in place of the room); text drops as text
  const dragsFiles = (e) => e.dataTransfer?.types.includes('Files');
  function ondragover(e) {
    if (dragsFiles(e)) e.preventDefault();
  }
  function ondrop(e) {
    if (!dragsFiles(e)) return;
    e.preventDefault();
    const file = e.dataTransfer.files[0];
    if (file) sendFile(file);
  }
  // Keep: our file goes to the room, which passes it on to its Google Drive (a typeless Blob: no preflight)
  async function keep(m) {
    const f = m.file;
    status[f.id] = "Keeping it in the room's Drive…";
    try {
      const r = await fetch(f.keepUrl, { method: 'POST', body: new Blob([mine[f.id]]) });
      if (!r.ok) throw new Error((await r.json().catch(() => ({}))).error || `The room answered ${r.status}`);
      status[f.id] = "Kept in the room's Drive";
    } catch (why) {
      status[f.id] = `${String(why?.message ?? why).replace(/\.$/, '')}. Try again`;
    }
  }
  const KEEP_MAX = 100_000_000;
  const busy = (id) => /^(Connecting|Downloading|Keeping)/.test(status[id] ?? '');
  // a friend's file straight from them into a Blob, with the card's status line
  // a stored file comes from the room; a kept one too once its sender has gone
  const here = (m) => core.people.members.some((p) => p.id === m.from && !p.ghost);
  const fromRoom = (m) => !!m.file.url && (m.file.stored || !here(m));
  async function fetchFile(m, play = false) {
    const f = m.file;
    if (fromRoom(m)) {
      status[f.id] = 'Downloading from the room…';
      try {
        const r = await fetch(f.url);
        if (!r.ok) throw new Error(`The room answered ${r.status}`);
        return await r.blob();
      } catch (why) {
        status[f.id] = `${why?.message ?? why}. Try again`;
        throw why;
      }
    }
    if (!here(m)) throw new Error('They left: ask them to send it again');
    status[f.id] = 'Connecting…';
    const progress = (pct) => (status[f.id] = `Downloading ${pct}%`);
    try {
      if (!play) return await downloadFile(m.from, f.id, f.name, f.size, progress);
      const got = await streamDirect(m.from, f, progress, (pct) => (status[f.id] = pct < 100 ? `Streaming, ${pct}% loaded` : 'Loaded'), PLAY_MB);
      if (got.url) status[f.id] = 'Streaming';
      return got;
    } catch (why) {
      status[f.id] = `${why}. Try again`;
      throw why;
    }
  }
  async function download(m) {
    const f = m.file;
    if (busy(f.id)) return;
    let blob;
    try {
      blob = await fetchFile(m);
    } catch (why) {
      return (status[f.id] ||= String(why?.message ?? why));
    }
    const url = URL.createObjectURL(blob);
    Object.assign(document.createElement('a'), { href: url, download: f.name }).click();
    setTimeout(() => URL.revokeObjectURL(url), 60000);
    status[f.id] = 'Downloaded';
  }
  // a Blob URL to play: ours from the File at once, a friend's after it downloads (kept for this page)
  async function playable(m) {
    const f = m.file;
    if (urls[f.id]) return urls[f.id];
    if (m.mine) {
      if (!mine[f.id]) {
        if (f.stored && f.url) return (urls[f.id] = f.url); // after a reload the room still has it
        throw new Error('Share the file again to play it here');
      }
      return (urls[f.id] = URL.createObjectURL(mine[f.id]));
    }
    if (fromRoom(m)) return (urls[f.id] = f.url); // the element streams it with range requests
    if (busy(f.id)) throw new Error('Still downloading');
    const got = await fetchFile(m, true);
    if (got.url) return (urls[f.id] = got.url); // the element pulls it as it plays, through the service worker
    const blob = got.blob;
    if (blob.size > PLAY_MB * 2 ** 20) throw new Error(`Over ${PLAY_MB} MB: download it instead`); // the card's size is the sender's word
    status[f.id] = 'Downloaded';
    return (urls[f.id] = URL.createObjectURL(blob));
  }
  // a card's size ("3.2 MB") in MB; a room file streams at any size, and so does a direct (peer to peer) file when its
  // sender can serve ranges (direct.js); from an older app it plays from a Blob after the whole download, up to 200 MB
  const PLAY_MB = 200;
  const playSize = (size) => (/GB/.test(size) ? Infinity : /MB/.test(size) ? parseFloat(size) : 0);
  const canPlay = (m) => (!m.mine && fromRoom(m)) || !!navigator.serviceWorker?.controller || playSize(m.file.size) <= PLAY_MB;
  let videoOn = $state({}); // file id -> asked to play
  async function watch(m) {
    videoOn[m.file.id] = true;
    try {
      await playable(m);
    } catch (e) {
      videoOn[m.file.id] = false;
      status[m.file.id] = `${e?.message ?? e}`;
    }
  }
  const timeOf = (ts) => new Date(ts).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
  let deleting = $state(null); // the message asked about
</script>

<svelte:window {ondragover} {ondrop} />

<section class="chat" aria-label={dm ? `Conversation with ${dm.name}` : `#${channel?.name ?? ''}`}>
  {#if newSince && newAbove}
    <div class="new-bar">
      <button type="button" class="new-jump" onclick={jumpNew}>{newSince.n} new message{newSince.n > 1 ? 's' : ''} since {since(newSince.at)}</button>
      <button type="button" onclick={readNew}>Mark as read</button>
    </div>
  {/if}
  <ol class="messages" bind:this={list} {onscroll}>
    {#if dm}<li class="hint kept">{keptOn(dm.key)}</li>{/if}
    {#if channel && messages.length && messages.length < HISTORY}
      <li class="channel-start">
        <span class="start-disc" aria-hidden="true"><Icon name="hash" /></span>
        <h2>Welcome to #{channel.name}!</h2>
        <p>This is the start of the #{channel.name} channel.</p>
      </li>
    {/if}
    {#each rows as row (row.key)}
      {@const m = row.m}
      {#if !m}
        <li class="divider" class:new-line={row.isNew}><span>{row.line}</span></li>
      {:else if m.system}
        <li class="notice">{m.text}</li>
      {:else}
      {@const sticker = stickerOf(m, core.chat.stickers)}
      {@const g = gifOf(m.text)}
      {@const who = people.get(m.name)}
      <li
        class="msg"
        class:cont={row.cont}
        class:arrive={m.ts > opened}
        class:pending={m.delivery === 'pending'}
        class:mine={m.mine}
        class:mention={m.mentionsMe}
        class:beth={channel && partied.has(partyKey(m.id))}
        tabindex="-1"
        use:longpress={(el) => open(m, el)}
      >
        {#if m.reply}<blockquote class="reply-quote"><strong>{m.reply.name}</strong>{m.reply.text}</blockquote>{/if}
        {#if !row.cont}<Avatar class={m.reply ? 'msg-avatar replied' : 'msg-avatar'} name={m.name} pic={who?.pic} onclick={() => openCard(m.name)} />{/if}
        <div class="msg-head">
          {#if who?.id != null && !ui.phone}<button type="button" class="who" {...nameOf(who.profile)} onclick={() => openCard(m.name)}>{m.name}</button>{:else}<span class="who" {...nameOf(who?.profile)}>{m.name}</span>{/if}<time datetime={new Date(m.ts).toISOString()} title={new Date(m.ts).toLocaleString([], { dateStyle: 'full', timeStyle: 'short' })}>{timeOf(m.ts)}</time>
          {#if m.edited && !row.cont}<span class="edited">(edited)</span>{/if}
          {#if m.pinned}<span class="pinned-mark" role="img" aria-label="pinned" title="Pinned"><Icon name="pin" /></span>{/if}
        </div>
        {#if m.edited && row.cont}<div><span class="edited">(edited)</span></div>{/if}
        {#if m.fwd}<p class="fwd">Forwarded from {m.fwd.name}</p>{/if}
        {#if sticker}
          <Sticker {sticker} />
        {:else if g}
          <img class="pic gif" src={g.src} width={g.w} height={g.h} alt={g.q ? `GIF: ${g.q}` : 'GIF'} loading="lazy" referrerpolicy="no-referrer" />
        {:else if m.text && !m.poll && !m.file && (!m.riff || m.edited)}<div class="text"><Rich text={m.text} /></div>{/if}
        {#if m.image && /^data:image\/(jpeg|gif);/.test(m.image.src)}
          <img class="pic" src={m.image.src} width={m.image.w} height={m.image.h} alt="" />
        {/if}
        {#if m.pictured && !m.image}<p class="hint">Picture (not kept)</p>{/if}
        {#if m.poll}<PollCard {m} channel={channel.name} />{/if}
        {#if m.riff}
          <Player src={m.riff.url} peaks={m.riff.peaks} length={m.riff.length} label="riff" />
        {/if}
        {#if m.file && fileKind(m.file.name) === 'video' && videoOn[m.file.id] && urls[m.file.id]}
          <!-- svelte-ignore a11y_media_has_caption -->
          <video class="pic" src={urls[m.file.id] + '#t=0.001'} controls playsinline preload="metadata"></video>
        {/if}
        {#if m.file}
          <div class="file-card" class:pic-file={!!m.image} title={m.mine ? 'Friends download it from you while you stay in the room.' : `Downloads straight from ${m.name} while they're in the room.`}>
            <div class="file-meta">
              <span class="file-name">{m.file.name}</span>
              <span class="file-size">{m.file.size}</span>
              {#if core.room.fileMax != null && (m.file.stored || m.file.drive)}<span class="chip-note">{m.file.drive ? 'In the Drive' : 'In the room'}</span>{:else if core.room.fileMax != null && m.mine}<span class="chip-note">Direct</span>{/if}
              <span class="file-status" role="status">{status[m.file.id] ?? (m.mine && mine[m.file.id] ? "Stays available while you're in the room" : '')}</span>
              {#if fileKind(m.file.name) === 'audio'}{#if canPlay(m)}<Player src={!m.mine && fromRoom(m) ? m.file.url : ''} load={() => playable(m)} label={m.file.name} />{/if}{/if}
            </div>
            {#if fileKind(m.file.name) === 'video' && canPlay(m) && !urls[m.file.id]}
              <button type="button" class="file-play icon" aria-label={`Play ${m.file.name}`} disabled={videoOn[m.file.id] || busy(m.file.id)} onclick={() => watch(m)}><Icon name="play" /></button>
            {/if}
            {#if m.mine && core.room.driveLinked && m.file.keepUrl && !m.file.drive && mine[m.file.id] && mine[m.file.id].size <= KEEP_MAX}
              <button type="button" class="file-keep" disabled={busy(m.file.id)} onclick={() => keep(m)}>Keep</button>
            {/if}
            {#if !m.mine || m.file.stored}
              <button type="button" class="file-get icon" aria-label={`Download ${m.file.name}`} disabled={busy(m.file.id)} onclick={() => download(m)}>
                <svg viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"
                  ><path d="M12 15V3" /><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" /><path d="m7 10 5 5 5-5" /></svg
                >
              </button>
            {/if}
          </div>
        {/if}
        {#if m.reactions.length}
          <div class="reactions">
            {#each m.reactions as r (r.emoji)}
              <button class="chip reaction" class:on={r.mine} class:pop={popped === `${m.id} ${r.emoji}`} onanimationend={() => (popped = '')} aria-pressed={r.mine} title={r.who.join(', ')} onclick={() => react(m, r.emoji)}>{r.emoji} {r.who.length}</button>
            {/each}
          </div>
        {/if}
        {#if m.delivery === 'failed'}
          <p class="failed">
            Not sent
            <button class="link" onclick={() => send('retry', { channel: channel.name, key: m.key })}>Retry</button>
          </p>
        {:else if m.delivery === 'pending'}
          <p class="pending">Sending…</p>
        {/if}
        <!-- what waits is always the end: said once, under it -->
        {#if m.waiting && m === messages.at(-1)}<p class="pending" role="status">Waiting to send</p>{/if}
        <button class="tools-toggle icon" aria-label="Message actions" onclick={(e) => open(m, e.currentTarget.closest('li'))}><Icon name="ellipsis" /></button>
        {#if !dm && m.id != null}
          <!-- a mouse's bar on the hovered row (today's .msg-tools); touch holds the message for the sheet -->
          <div class="msg-tools">
            {#each ['👍', '❤️', '😂'] as e (e)}<button type="button" aria-label={`React ${e}`} onclick={() => react(m, e)}>{e}</button>{/each}
            <button type="button" aria-label="Add reaction" title="Add reaction" aria-haspopup="dialog" onclick={() => (reactTo = m)}><Icon name="smile-plus" /></button>
            <span class="tools-sep"></span>
            <button type="button" aria-label="Reply" title="Reply" onclick={() => startReply(m)}><Icon name="reply" /></button>
            {#if m.mine && !m.file}<button type="button" aria-label="Edit" title="Edit" onclick={() => startEdit(m)}><Icon name="pencil" /></button>{/if}
            <button type="button" aria-label="More" title="More" onclick={(e) => open(m, e.currentTarget.closest('li'))}><Icon name="ellipsis" /></button>
          </div>
        {/if}
      </li>
      {/if}
    {/each}
  </ol>
  <div class="chat-form">
  {#if away}
    <button type="button" class="jump-pill" onclick={jump}><Icon name="chevron-down" /> <span>{below ? `${below} new message${below > 1 ? 's' : ''}` : 'Jump to present'}</span></button>
  {/if}
    {#each Object.entries(uploads) as [id, u] (id)}
      <p class="file-status" role="status">Uploading {u.name}{u.pct == null ? '…' : ` ${u.pct}%`}</p>
    {/each}
    <TypingLine names={channel?.typing} />
  <form class="composer" bind:this={form} onsubmit={submit}>
    {#if sugg.length}
      <ul class="suggest" id="suggest" role="listbox" aria-label="Suggestions">
        {#each sugg as g, i (g.text)}
          <li role="option" aria-selected={i === pickAt}>
            <button type="button" class:on={i === pickAt} onmousedown={(e) => e.preventDefault()} onclick={() => choose(g)}>
              {#if g.pic && /^data:image\/(png|gif);base64,/.test(g.pic)}<img class="emoji" src={g.pic} alt="" />{:else if g.label}<span>{g.label}</span>{/if}
              <span class="muted">{g.help}</span>
            </button>
          </li>
        {/each}
      </ul>
    {/if}
    {#if aa}
      <div class="aa" role="toolbar" aria-label="Formatting">
        {#each BAR as [name, label, icon] (name)}
          <button type="button" class="chip icon" aria-label={label} title={label} aria-pressed={name === 'link' ? !!linkAsk : on.includes(name)} onmousedown={(e) => e.preventDefault()} onclick={() => bar(name)}><Icon name={icon} /></button>
        {/each}
      </div>
      {#if linkAsk}
        <div class="link-ask">
          <input type="url" bind:value={linkAsk.url} placeholder="https://" aria-label="Link address" enterkeyhint="done" onkeydown={(e) => e.key === 'Enter' && addLink(e)} />
          <button class="primary" type="button" onclick={addLink}>Add link</button>
        </div>
      {/if}
    {/if}
    {#if reply || editing}
      <div class="replying">
        <span>{editing ? 'Editing your message' : `Replying to ${reply.name}`}</span>
        <button type="button" class="icon" aria-label="Cancel" onclick={unreply}><Icon name="x" /></button>
      </div>
    {/if}
    <textarea
      {onpaste}
      bind:this={box}
      bind:value={text}
      oninput={() => (oninput(), refresh())}
      onkeydown={keydown}
      onkeyup={(e) => !['ArrowDown', 'ArrowUp', 'Enter', 'Tab', 'Escape'].includes(e.key) && refresh()}
      onclick={refresh}
      onfocus={() => (ui.typing = true)}
      onblur={() => (ui.typing = false)}
      enterkeyhint="send"
      rows="1"
      maxlength={limit}
      aria-label="Message"
      aria-controls={sugg.length ? 'suggest' : undefined}
      placeholder={dm ? `Message @${dm.name}` : `Message #${channel?.name ?? ''}`}
    ></textarea>
    {#if live}<div class="live" role="note" aria-label="Preview" inert><Rich text={text} blocks={live} /></div>{/if}
    <!-- after the message box: `.composer input` stays the message box -->
    <input type="file" hidden bind:this={picker} onchange={(e) => (e.target.files[0] && sendFile(e.target.files[0]), (e.target.value = ''))} />
    <!-- as today's composer: GIF is a word, Send is Lucide's send-horizontal (ISC) -->
    <button type="button" class="clip-btn icon" title="Formatting" aria-label="Formatting" aria-pressed={aa} onclick={() => (aa = !aa)}><span class="aa">Aa</span></button>
    <button type="button" class="clip-btn icon" title="Emoji" aria-label="Emoji" onclick={() => (emojis = true)}><Icon name="smile" /></button>
    <button type="button" class="gif-btn" title="Send a GIF" aria-label="Send a GIF" onclick={() => (picking = true)}>GIF</button>
    <!-- Lucide's paperclip (ISC) -->
    <button type="button" class="clip-btn icon" title="Send a file" aria-label="Send a file" onclick={() => picker.click()}>
      <svg viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"
        ><path d="m16 6-8.414 8.586a2 2 0 0 0 2.829 2.829l8.414-8.586a4 4 0 1 0-5.657-5.657l-8.379 8.551a6 6 0 1 0 8.485 8.485l8.379-8.551" /></svg
      >
    </button>
    <button class="send" type="submit" aria-label="Send">
      <svg viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"
        ><path d="M3.714 3.048a.498.498 0 0 0-.683.627l2.843 7.627a2 2 0 0 1 0 1.396l-2.842 7.627a.498.498 0 0 0 .682.627l18-8.5a.5.5 0 0 0 0-.904z" /><path
          d="M6 12h16"
        /></svg
      >
    </button>
  </form>
  </div>
</section>

{#if emojis}
  <EmojiPicker onpick={(str) => ((emojis = false), insert(str))} onclose={() => (emojis = false)} />
{/if}

{#if picking}
  <Gifs onpick={sendGif} onclose={() => (picking = false)} />
{/if}

{#if actions}
  <MessageMenu
    m={actions}
    channel={target()}
    saved={!dm && isSaved(channel.name, actions.id)}
    onclose={() => (actions = null)}
    onunread={reading.hold}
    onreact={dm ? null : react}
    onreply={dm ? null : startReply}
    onpick={(m) => (reactTo = m)}
    onforward={dm ? null : (m) => (forwarding = { ...m, from_channel: channel.name })}
    other={dm ? null : writer(actions) || null}
    onmessage={message}
    onpin={dm ? null : (m) => send('pin', { channel: channel.name, id: m.id, pinned: !m.pinned })}
    onsave={dm ? null : (m) => toggleSaved(channel.name, m)}
    onedit={!dm && actions.mine && !actions.file ? startEdit : null}
    ondelete={!dm && (actions.mine || admin) ? (m) => (deleting = { channel: channel.name, id: m.id }) : null}
  />
{/if}

{#if reactTo}
  <EmojiPicker onpick={(e) => (react(reactTo, e), (reactTo = null))} onclose={() => (reactTo = null)} />
{/if}

{#if forwarding}
  <Sheet label="Forward to" title="Forward to" kind="centred" onclose={() => (forwarding = null)}>
    <div class="rows targets">
      {#each core.chat.channels.filter((c) => !c.name.startsWith('jam:')) as c (c.name)}<button onclick={() => forward('forward', { channel: c.name })}># {c.name}</button>{/each}
      {#each core.jam.songs as s (s.id)}<button onclick={() => forward('forward', { channel: `jam:${s.id}` })}>♫ {s.name}</button>{/each}
      {#each core.inbox.convs.filter((c) => c.member != null) as c (c.key)}<button onclick={() => forward('forwardDm', { to: c.member })}>@{c.name}</button>{/each}
    </div>
  </Sheet>
{/if}

{#if deleting}
  <Question text="Delete this message?" action="Delete" onaction={() => (send('delete', deleting), (deleting = null))} oncancel={() => (deleting = null)} />
{/if}

<style>
  .suggest { position: absolute; left: var(--s-4); right: var(--s-4); bottom: 100%; z-index: 5; margin-bottom: 6px; max-height: min(220px, 50vh); overflow-y: auto; padding: var(--s-1); background: var(--float); border-radius: var(--r-md); box-shadow: var(--elev-2); animation: pf-rise var(--t-2) var(--ease); }
  .suggest button { width: 100%; min-height: 40px; display: flex; gap: 10px; align-items: center; text-align: left; background: none; color: var(--text); padding: var(--s-2) 10px; border-radius: var(--r-xs); }
  .suggest button:is(:hover, .on) { background: var(--wash-2); filter: none; }
  .muted { color: var(--muted); font-size: var(--fs-md); }
  .live { order: 9; width: 100%; max-height: 30vh; overflow: auto; padding: var(--s-1) var(--s-3); margin: 0 -6px 6px 0; box-shadow: inset 4px 0 var(--secondary); color: var(--muted); font-size: var(--fs-md); }
  .aa { width: 100%; display: flex; flex-wrap: wrap; gap: 2px; padding: var(--s-1) 0 0 var(--s-1); animation: pf-rise var(--t-2) var(--ease); }
  .aa .chip { background: none; color: var(--muted); border-radius: var(--r-sm); }
  .aa .chip[aria-pressed='true'] { background: var(--wash-2); color: var(--text); }
  .link-ask { width: 100%; display: flex; gap: var(--s-2); padding: var(--s-1) 0 0 var(--s-1); }
  .link-ask input { flex: 1; }
  textarea { resize: none; }
  textarea::placeholder { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  /* an empty box shows no Send, as today's (Enter or the keyboard's own key sends) */
  .composer:has(textarea:placeholder-shown) .send { display: none; }
  .composer textarea { min-width: 170px; } /* narrower than that, the buttons wrap under it */
  /* today's .composer-btn: ghost icons inside the field */
  .clip-btn, .gif-btn, .send { flex: none; min-width: 32px; min-height: 32px; height: 32px; margin: 6px 0; padding: 0 6px; display: grid; place-items: center; background: none; color: var(--muted); border-radius: var(--r-sm); }
  .aa { font-weight: 600; letter-spacing: -0.02em; }
  .clip-btn:hover, .gif-btn:hover, .send:hover { color: var(--text); background: var(--line-2); filter: none; }
  .gif-btn { color: var(--muted-2); font-size: var(--fs-sm); font-weight: 700; letter-spacing: .5px; }
  .send { color: var(--accent-text); }
  .clip-btn :global(svg), .file-get :global(svg), .send :global(svg) { width: 20px; height: 20px; }
  @media (pointer: coarse) { .clip-btn, .gif-btn, .send { min-width: 44px; height: 44px; margin: 0; } }
  /* today's file card */
  .file-card { display: flex; align-items: center; gap: var(--s-3); max-width: 432px; margin-top: 4px; padding: 10px var(--s-2) 10px var(--s-3); background: var(--surface); border-radius: var(--r-md); box-shadow: var(--elev-1); }
  .file-card.pic-file { box-shadow: none; background: none; padding: 2px 0; gap: var(--s-1); max-width: min(100%, 320px); }
  .file-meta { display: flex; flex-direction: column; min-width: 0; flex: 1; font-size: var(--fs-sm); color: var(--muted); }
  .file-name { font-size: var(--fs-base); font-weight: 600; color: var(--text); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .pic-file .file-name { font-size: var(--fs-sm); }
  .file-play, .file-get { background: none; color: var(--muted); display: grid; place-items: center; }
  video.pic { max-width: min(440px, 100%); }
  .chip-note { align-self: flex-start; min-height: 16px; margin-top: 2px; padding: 0 6px; border-radius: var(--r-pill); background: var(--wash-2); color: var(--muted); font-size: var(--fs-sm); font-weight: 600; line-height: 16px; }
  .file-keep { min-height: 32px; padding: 0 var(--s-3); border-radius: var(--btn-r); background: var(--secondary); font-size: var(--fs-sm); font-weight: 600; }
  .chat-form > .file-status { margin: 0; padding: var(--s-1) 0; color: var(--muted); font-size: var(--fs-sm); }
</style>
