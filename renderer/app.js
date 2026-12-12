/* global rtc */
const $ = (id) => document.getElementById(id);
const PORT = 7777;

const state = {
  ws: null, joined: false, me: null, channels: [], channel: 'general', history: {},
  members: [], inVoice: false, muted: false, deafened: false,
  speaking: new Set(),
  latency: new Map(), // peerId -> one-way ms
  media: new Map(), // streamId -> { el, peerId, stopLevel }
  stopMicLevel: null,
  roles: {}, // memberId -> role
  channelAdmins: {}, // memberId -> [channels]
  silences: {}, // channel -> { memberId -> until }
  channelTopics: {}, // channel -> topic text
};

const send = (msg) => state.ws?.readyState === 1 && state.ws.send(JSON.stringify(msg));
const nameOf = (id) => state.members.find((m) => m.id === id)?.name ?? 'someone';

// ---------- zoom: the select, or Ctrl/Cmd + = - 0 like Discord ----------
const ZOOMS = [0.67, 0.8, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2];
const setZoom = (z) => { window.pingFloyd.setZoom(z); localStorage.zoom = z; $('zoom').value = z; };
$('zoom').append(...ZOOMS.map((z) => new Option(`${Math.round(z * 100)}%`, z)));
$('zoom').onchange = (e) => setZoom(Number(e.target.value));
setZoom(ZOOMS.includes(Number(localStorage.zoom)) ? Number(localStorage.zoom) : 1);
document.addEventListener('keydown', (e) => {
  if (!(e.ctrlKey || e.metaKey) || e.altKey) return;
  const i = ZOOMS.indexOf(Number(localStorage.zoom));
  const next = { '=': i + 1, '+': i + 1, '-': i - 1, 0: ZOOMS.indexOf(1) }[e.key];
  if (next === undefined) return;
  e.preventDefault(); // also stops the built-in View-menu zoom from stepping a second time
  setZoom(ZOOMS[Math.max(0, Math.min(ZOOMS.length - 1, next))]);
});

// ---------- connect ----------
const SERVER = 'wss://ping.shittydev.com'; // the room server (server/), on Cloudflare
$('name').value = localStorage.name ?? '';
$('address').value = localStorage.address ?? '';

$('connect-form').onsubmit = (e) => {
  e.preventDefault();
  const address = $('address').value.trim();
  if (!address) return showConnectError('Enter a room name or the host\'s address, or host a server yourself.');
  if (!/[.:]/.test(address) && !/^[a-z0-9-]{1,40}$/i.test(address)) return showConnectError('Room names use letters, numbers and dashes (up to 40).');
  stopRetry();
  connect(address);
};

$('host-btn').onclick = async () => {
  if (!$('name').reportValidity()) return;
  stopRetry();
  try {
    const { ips } = await window.pingFloyd.startHost($('password').value);
    $('host-ip').textContent = ips[0] ?? 'no network found';
    $('host-info').hidden = false;
    connect('127.0.0.1');
  } catch (e) {
    showConnectError(e.message);
  }
};
$('copy-ip').onclick = () => navigator.clipboard.writeText($('host-ip').textContent);

function showConnectError(msg) { $('connect-error').textContent = msg; }
const stopRetry = () => { clearTimeout(state.retryTimer); delete sessionStorage.retry; };

// A name is a room on the room server; a dot or colon means a friend hosting (Tailscale or LAN); ws:// is used as is.
const isRoom = (address) => !/[.:]/.test(address);
function urlFor(address) {
  if (/^wss?:\/\//.test(address)) return address;
  if (isRoom(address)) return `${SERVER}/room/${address.toLowerCase()}`;
  return address.includes(':') ? `ws://${address}` : `ws://${address}:${PORT}`;
}

function connect(address) {
  localStorage.name = $('name').value.trim();
  if (address !== '127.0.0.1') localStorage.address = address;
  showConnectError('Connecting…');
  const ws = new WebSocket(urlFor(address));
  state.ws = ws;
  const ping = setInterval(() => ws.readyState === 1 && ws.send('ping'), 30000); // so a quiet connection isn't dropped as idle
  ws.onopen = () => send({ t: 'join', name: $('name').value.trim(), password: $('password').value });
  ws.onmessage = (e) => e.data !== 'pong' && handleMsg(JSON.parse(e.data));
  ws.onclose = () => {
    clearInterval(ping);
    if (state.joined) {
      // Start clean: reload, then join again (and rejoin voice) from sessionStorage, which lasts until the app closes.
      sessionStorage.retry = JSON.stringify({ address, password: $('password').value, voice: state.inVoice, n: 0 });
      return location.reload();
    }
    const retry = sessionStorage.retry && JSON.parse(sessionStorage.retry);
    if (retry) {
      const wait = Math.min(60, 2 ** retry.n); // 1, 2, 4 … 60 s, so a server that's down isn't hammered
      sessionStorage.retry = JSON.stringify({ ...retry, n: retry.n + 1 });
      showConnectError(`Lost the connection. Trying again in ${wait} s…`);
      state.retryTimer = setTimeout(() => connect(address), wait * 1000);
    } else if ($('connect-error').textContent === 'Connecting…') {
      showConnectError(isRoom(address) ? 'Could not reach the room server. Check your internet connection.'
        : `Could not reach ${address}. Is the host's app open and Tailscale on?`);
    }
  };
}

const resume = sessionStorage.retry && JSON.parse(sessionStorage.retry);
if (resume) { $('password').value = resume.password; connect(resume.address); }

function handleMsg(msg) {
  switch (msg.t) {
    case 'error': stopRetry(); return showConnectError(msg.msg);
    case 'welcome':
      state.joined = true;
      state.me = msg.id;
      rtc.myId = msg.id;
      state.channels = msg.channels;
      state.history = msg.history;
      state.roles = msg.roles || {};
      state.channelAdmins = msg.channelAdmins || {};
      state.silences = {}; // silences not sent in welcome; learned from chat events
      state.channelTopics = {}; // topics learned from chat events
      $('connect').hidden = true;
      $('app').hidden = false;
      $('me-name').textContent = $('name').value.trim();
      renderChannels();
      renderMessages();
      $('chat-input').focus();
      if (msg.iceServers) rtc.iceServers = msg.iceServers; // the room server's TURN logins
      if (JSON.parse(sessionStorage.retry ?? '{}').voice) setTimeout(() => $('voice-channel').click()); // after the roster
      stopRetry();
      return;
    case 'members':
      state.members = msg.members;
      // Update roles and channelAdmins from roster
      for (const m of msg.members) {
        if (m.role) state.roles[m.id] = m.role;
        if (m.channelAdmins) state.channelAdmins[m.id] = m.channelAdmins;
      }
      renderMembers();
      renderVoice();
      if (state.inVoice) rtc.syncPeers(msg.members.filter((m) => m.voice).map((m) => m.id));
      return;
    case 'chat':
      state.history[msg.msg.channel].push(msg.msg);
      if (msg.msg.channel === state.channel) appendMessage(msg.msg);
      // Parse system messages for silences, topics
      if (msg.msg.from === 0 && msg.msg.name === 'System') {
        const text = msg.msg.text;
        // 🔇 silenced for X min
        const silenced = text.match(/^🔇 (.+?) silenced in #(\w+) for (\d+) min/);
        if (silenced) {
          const [, targetName, channel, mins] = silenced;
          if (!state.silences[channel]) state.silences[channel] = {};
          const target = state.members.find(m => m.name === targetName);
          if (target) state.silences[channel][target.id] = Date.now() + parseInt(mins) * 60 * 1000;
          renderMembers();
        }
        // 🔊 unsilenced
        const unsilenced = text.match(/^🔊 (.+?) unsilenced in #(\w+)/);
        if (unsilenced) {
          const [, targetName, channel] = unsilenced;
          const target = state.members.find(m => m.name === targetName);
          if (target && state.silences[channel]) delete state.silences[channel][target.id];
          renderMembers();
        }
        // 📌 Topic set
        const topicMatch = text.match(/^📌 Topic set by .+?: (.+)$/);
        if (topicMatch) {
          // Topic is in the channel the message was sent to
          state.channelTopics[msg.msg.channel] = topicMatch[1];
          renderChannels();
        }
      }
      return;
    case 'signal':
      return rtc.handleSignal(msg.from, msg.data);
  }
}

rtc.sendSignal = (to, data) => send({ t: 'signal', to, data });

// ---------- text chat ----------
function renderChannels() {
  $('channels').replaceChildren(...state.channels.map((c) => {
    const li = document.createElement('li');
    const b = document.createElement('button');
    b.className = 'channel';
    b.textContent = `# ${c}`;
    b.setAttribute('aria-current', c === state.channel);
    b.onclick = () => { state.channel = c; renderChannels(); renderMessages(); };
    li.append(b);
    return li;
  }));
  const topic = state.channelTopics[state.channel];
  $('channel-title').innerHTML = `# ${state.channel}${topic ? ` <span class="channel-topic" title="${escapeHtml(topic)}">${escapeHtml(topic)}</span>` : ''}`;
  $('chat-input').placeholder = `Message #${state.channel}`;
}

function renderMessages() {
  $('messages').replaceChildren();
  state.history[state.channel].forEach(appendMessage);
}

function appendMessage(m) {
  const box = $('messages');
  const nearBottom = box.scrollHeight - box.scrollTop - box.clientHeight < 80;
  const li = document.createElement('li');
  const who = document.createElement('strong');
  who.textContent = m.name;
  const time = document.createElement('time');
  time.textContent = new Date(m.ts).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
  const text = document.createElement('p');
  text.textContent = m.text; // never innerHTML: text comes from other people
  li.append(who, time, text);
  box.append(li);
  if (nearBottom || m.from === state.me) box.scrollTop = box.scrollHeight;
}

// ------ Command autocomplete ------
const COMMANDS = [
  { cmd: 'files', desc: 'Switch to Files tab', admin: false },
  { cmd: 'peers', desc: 'List connected peers', admin: false },
  { cmd: 'kick', desc: 'Kick a user (admins only)', admin: true, usage: '@name [reason]' },
  { cmd: 'silence', desc: 'Silence a user in channel (admin/group_admin)', admin: true, usage: '@name [minutes] [channel]' },
  { cmd: 'unsilence', desc: 'Remove silence (admin/group_admin)', admin: true, usage: '@name [channel]' },
  { cmd: 'add', desc: 'Promote user to admin/group_admin (admins only)', admin: true, usage: '@name <admin|group_admin> [channel]' },
  { cmd: 'demote', desc: 'Demote user to member (admins only)', admin: true, usage: '@name' },
  { cmd: 'topic', desc: 'Set channel topic (admin/group_admin)', admin: true, usage: '<text>' },
];

let cmdDropdown = null;
let cmdSelectedIndex = -1;
let cmdFiltered = [];

function showCmdDropdown(input) {
  const text = input.value;
  const match = text.match(/^\/(\S*)?$/);
  if (!match) return hideCmdDropdown();
  const prefix = (match[1] || '').toLowerCase();

  const myRole = state.roles[state.me] || 'member';
  const myIsAdmin = myRole === 'owner' || myRole === 'admin';
  const myIsGroupAdmin = state.channelAdmins[state.me]?.includes(state.channel) || false;

  cmdFiltered = COMMANDS.filter(c => {
    if (!c.cmd.startsWith(prefix)) return false;
    if (c.admin && !myIsAdmin && !myIsGroupAdmin) return false;
    if (c.cmd === 'add' && !myIsAdmin) return false; // only admins can promote
    if (c.cmd === 'demote' && !myIsAdmin) return false;
    return true;
  });

  if (!cmdFiltered.length) return hideCmdDropdown();

  hideCmdDropdown();
  cmdDropdown = document.createElement('div');
  cmdDropdown.className = 'cmd-dropdown';
  cmdDropdown.style.cssText = `
    position: absolute;
    bottom: 100%; left: 0; right: 0;
    background: var(--bg-2); border: 1px solid #3a3c42; border-radius: 6px;
    margin-bottom: 4px; max-height: 200px; overflow-y: auto; z-index: 100;
  `;
  cmdFiltered.forEach((c, i) => {
    const item = document.createElement('div');
    item.className = 'cmd-item' + (i === 0 ? ' selected' : '');
    item.style.cssText = 'padding: 8px 12px; cursor: pointer; display: flex; gap: 10px; align-items: center;';
    item.innerHTML = `<kbd style="font-family: monospace; background: var(--bg-3); padding: 2px 6px; border-radius: 3px; font-size: 12px;">/${c.cmd}</kbd>
      <span style="flex:1; color: var(--muted); font-size: 13px;">${c.desc}</span>
      ${c.usage ? `<span style="color: var(--muted); font-size: 12px; font-family: monospace;">${c.usage}</span>` : ''}`;
    item.onmousedown = () => { selectCmd(i); input.value = `/${c.cmd} `; hideCmdDropdown(); input.focus(); };
    cmdDropdown.append(item);
  });
  cmdSelectedIndex = 0;
  document.body.append(cmdDropdown);
  positionDropdown(input);
}

function positionDropdown(input) {
  if (!cmdDropdown) return;
  const rect = input.getBoundingClientRect();
  cmdDropdown.style.top = `${rect.top - cmdDropdown.offsetHeight - 4}px`;
  cmdDropdown.style.left = `${rect.left}px`;
  cmdDropdown.style.width = `${rect.width}px`;
}

function hideCmdDropdown() {
  cmdDropdown?.remove();
  cmdDropdown = null;
  cmdSelectedIndex = -1;
}

function selectCmd(index) {
  if (!cmdDropdown) return;
  const items = cmdDropdown.querySelectorAll('.cmd-item');
  items.forEach((el, i) => el.classList.toggle('selected', i === index));
  cmdSelectedIndex = index;
}

$('chat-input').addEventListener('input', (e) => {
  const text = e.target.value;
  if (text.startsWith('/') && !text.includes(' ')) {
    showCmdDropdown(e.target);
  } else {
    hideCmdDropdown();
  }
});

$('chat-input').addEventListener('keydown', (e) => {
  if (!cmdDropdown) return;
  if (e.key === 'ArrowDown') {
    e.preventDefault();
    selectCmd(Math.min(cmdSelectedIndex + 1, cmdFiltered.length - 1));
  } else if (e.key === 'ArrowUp') {
    e.preventDefault();
    selectCmd(Math.max(cmdSelectedIndex - 1, 0));
  } else if (e.key === 'Enter' || e.key === 'Tab') {
    e.preventDefault();
    if (cmdSelectedIndex >= 0 && cmdFiltered[cmdSelectedIndex]) {
      const c = cmdFiltered[cmdSelectedIndex];
      e.target.value = `/${c.cmd} `;
      hideCmdDropdown();
    }
  } else if (e.key === 'Escape') {
    e.preventDefault();
    hideCmdDropdown();
  }
});

document.addEventListener('click', (e) => {
  if (!e.target.closest('.cmd-dropdown') && e.target !== $('chat-input')) hideCmdDropdown();
});

$('chat-form').onsubmit = (e) => {
  e.preventDefault();
  const text = $('chat-input').value;
  if (!text.trim()) return;
  hideCmdDropdown();
  if (text.startsWith('/')) {
    const parts = text.slice(1).split(/\s+/);
    const cmd = parts[0].toLowerCase();
    const args = parts.slice(1);
    send({ t: 'cmd', cmd, args });
  } else {
    send({ t: 'chat', channel: state.channel, text });
  }
  $('chat-input').value = '';
};

// ---------- members ----------
function renderMembers() {
  $('members').replaceChildren(...state.members.map((m) => {
    const li = document.createElement('li');
    const role = state.roles[m.id] || 'member';
    const isAdmin = role === 'owner' || role === 'admin';
    const isGroupAdmin = state.channelAdmins[m.id]?.includes(state.channel) || false;
    const badge = isAdmin ? (role === 'owner' ? '👑' : '⭐') : (isGroupAdmin ? '🛡️' : '');
    // Silence indicator for current channel
    const silenced = state.silences[state.channel]?.[m.id];
    const silenceBadge = silenced && Date.now() < silenced ? ' 🔇' : '';
    li.innerHTML = `<span class="member-name">${escapeHtml(m.name)}</span>${m.id === state.me ? ' <span class="you">(you)</span>' : ''}${m.voice ? ' <span class="voice-icon">🔊</span>' : ''}${badge ? ` <span class="role-badge" title="${role}">${badge}</span>` : ''}${silenceBadge ? ` <span class="silence-badge" title="Silenced">${silenceBadge}</span>` : ''}`;
    li.dataset.memberId = m.id;
    li.oncontextmenu = (e) => showMemberMenu(e, m);
    // Drag & drop for direct file transfer (DCC-style)
    if (m.id !== state.me) {
      li.ondragover = (e) => { e.preventDefault(); li.classList.add('drag-over'); };
      li.ondragleave = () => li.classList.remove('drag-over');
      li.ondrop = async (e) => {
        e.preventDefault();
        li.classList.remove('drag-over');
        const files = Array.from(e.dataTransfer.files);
        if (!files.length) return;
        // Direct transfer: open a dedicated data channel to this peer
        for (const file of files) await startDirectTransfer(file, m.id);
      };
    }
    return li;
  }));
}

function renderVoice() {
  $('voice-members').replaceChildren(...state.members.filter((m) => m.voice).map((m) => {
    const li = document.createElement('li');
    li.textContent = m.name;
    const ms = state.latency.get(m.id);
    if (ms != null) {
      const tag = document.createElement('span');
      tag.className = 'latency';
      tag.textContent = `${ms} ms`;
      tag.title = 'Estimated one-way delay from them to you (network + buffer)';
      li.append(tag);
    }
    li.classList.toggle('speaking', state.speaking.has(m.id));
    return li;
  }));
}

// Right-click member context menu
let memberMenu = null;
function showMemberMenu(e, member) {
  e.preventDefault();
  if (member.id === state.me) return; // no menu for yourself
  memberMenu?.remove();
  const role = state.roles[member.id] || 'member';
  const isAdmin = role === 'owner' || role === 'admin';
  const isGroupAdmin = state.channelAdmins[member.id]?.includes(state.channel) || false;
  const myRole = state.roles[state.me] || 'member';
  const myIsAdmin = myRole === 'owner' || myRole === 'admin';
  const myIsGroupAdmin = state.channelAdmins[state.me]?.includes(state.channel) || false;

  memberMenu = document.createElement('div');
  memberMenu.className = 'member-menu';
  memberMenu.style.left = `${e.clientX}px`;
  memberMenu.style.top = `${e.clientY}px`;
  const items = [
    { label: 'Message', action: () => { $('chat-input').value = `@${member.name} `; $('chat-input').focus(); } },
    { label: 'Voice call', action: () => { if (!state.inVoice) $('voice-channel').click(); } },
    { type: 'sep' },
  ];
  if (myIsAdmin) {
    items.push(
      { label: 'Kick…', action: () => kickMember(member) },
      { label: 'Silence…', action: () => silenceMember(member) },
      { type: 'sep' },
      { label: 'Promote to Admin', action: () => sendCmd('add', [member.name, 'admin']) },
      { label: 'Promote to Group Admin…', action: () => promoteGroupAdmin(member) }
    );
  } else if (myIsGroupAdmin) {
    items.push(
      { label: 'Silence…', action: () => silenceMember(member) },
      { type: 'sep' },
      { label: 'Promote to Group Admin…', action: () => promoteGroupAdmin(member) }
    );
  }
  if (myIsAdmin && (isAdmin || isGroupAdmin)) {
    items.push({ type: 'sep' }, { label: 'Demote', action: () => sendCmd('demote', [member.name]) });
  }
  items.push({ type: 'sep' }, { label: 'Copy ID', action: () => navigator.clipboard.writeText(String(member.id)) });

  memberMenu.replaceChildren(...items.map(item => {
    if (item.type === 'sep') return document.createElement('hr');
    const btn = document.createElement('button');
    btn.textContent = item.label;
    btn.onclick = () => { item.action(); memberMenu?.remove(); };
    return btn;
  }));
  document.body.append(memberMenu);
  const close = (e) => { if (!memberMenu?.contains(e.target)) { memberMenu?.remove(); document.removeEventListener('click', close); } };
  setTimeout(() => document.addEventListener('click', close), 0);
}

function kickMember(member) {
  const reason = prompt(`Kick ${member.name}? Reason:`);
  if (reason !== null) sendCmd('kick', [member.name, reason]);
}

function silenceMember(member) {
  const mins = prompt(`Silence ${member.name} in #${state.channel} for how many minutes?`, '10');
  if (mins !== null) sendCmd('silence', [member.name, mins, state.channel]);
}

function promoteGroupAdmin(member) {
  const channel = prompt(`Make ${member.name} group admin for which channel?`, state.channel);
  if (channel) sendCmd('add', [member.name, 'group_admin', channel]);
}

function sendCmd(cmd, args) {
  send({ t: 'cmd', cmd, args });
}

// ---------- voice ----------
function watchLevel(stream, id) {
  const actx = rtc.audio();
  const analyser = actx.createAnalyser();
  analyser.fftSize = 512;
  const src = actx.createMediaStreamSource(stream);
  src.connect(analyser);
  const buf = new Uint8Array(analyser.fftSize);
  const timer = setInterval(() => {
    analyser.getByteTimeDomainData(buf);
    let peak = 0;
    for (const v of buf) peak = Math.max(peak, Math.abs(v - 128));
    const on = peak > 8; // about -24 dBFS
    if (on !== state.speaking.has(id)) { on ? state.speaking.add(id) : state.speaking.delete(id); renderVoice(); }
  }, 100);
  return () => { clearInterval(timer); src.disconnect(); state.speaking.delete(id); renderVoice(); };
}

$('voice-channel').onclick = async () => {
  if (state.inVoice) return;
  try {
    const mic = await rtc.startMic();
    state.stopMicLevel = watchLevel(mic, state.me);
  } catch (e) {
    return alert(`Could not use your microphone: ${e.message}`);
  }
  state.inVoice = true;
  $('voice-bar').hidden = false;
  send({ t: 'voice', joined: true });
};

$('leave-btn').onclick = () => {
  rtc.leave();
  state.stopMicLevel?.();
  state.inVoice = false;
  $('voice-bar').hidden = true;
  send({ t: 'voice', joined: false });
};

function setPressed(btn, on) { btn.setAttribute('aria-pressed', on); }
function applyMicState() {
  rtc.setMicOn(!state.muted && !state.deafened);
  setPressed($('mute-btn'), state.muted || state.deafened);
  setPressed($('deafen-btn'), state.deafened);
  setPressed($('master-mute'), state.muted || state.deafened);
  state.media.forEach(({ el }) => { if (!el.dataset.local) el.muted = state.deafened; });
}
$('mute-btn').onclick = () => { state.muted = !state.muted; applyMicState(); };
$('deafen-btn').onclick = () => { state.deafened = !state.deafened; applyMicState(); };

async function swapMic(change) {
  try {
    const mic = await change();
    if (mic) { state.stopMicLevel?.(); state.stopMicLevel = watchLevel(mic, state.me); }
  } catch (err) {
    alert(`Could not update your inputs: ${err.message}`);
  }
}
$('stereo').onchange = (e) => swapMic(() => rtc.setStereo(e.target.checked)).then(renderMixer);

// ---------- mixer ----------
// Inputs (one or more, mixed) and output. A virtual cable (VB-Cable, BlackHole) as an input
// sends a DAW mix; as the output it lets a DAW record friends.
try {
  const saved = JSON.parse(localStorage.inputs ?? 'null');
  if (Array.isArray(saved) && saved.length) {
    rtc.inputs = saved.map((i) => ({ id: String(i?.id ?? ''), app: i?.app ? String(i.app) : undefined, gain: Number.isFinite(+i?.gain) ? +i.gain : 1, muted: !!i?.muted })); // Listen/Solo aren't restored: Listen on speakers would feed back at launch
  }
} catch {} // bad saved value: keep the default input
const saveInputs = () => { localStorage.inputs = JSON.stringify(rtc.inputs); };
state.outputId = localStorage.outputId ?? '';
state.devices = [];
state.apps = []; // [{ name, label }] open apps whose sound can be mixed (Windows)

async function fillDevices() {
  window.pingFloyd.listApps().then((apps) => { state.apps = apps; renderMixer(); }).catch(() => {}); // Windows only; slow-ish, so not awaited
  state.devices = await navigator.mediaDevices.enumerateDevices();
  $('output-device').replaceChildren(...state.devices.filter((d) => d.kind === 'audiooutput')
    .map((d) => new Option(d.label || 'Unnamed device', d.deviceId, false, d.deviceId === state.outputId)));
  renderMixer();
}
navigator.mediaDevices.ondevicechange = fillDevices;
const routeOutput = (el) => state.outputId && el.setSinkId(state.outputId).catch((e) => console.warn('setSinkId', e));

function changeInputs(edit) {
  edit();
  if (rtc.inputs.length === 1) Object.assign(rtc.inputs[0], { gain: 1, muted: false }); // a lone input is sent as-is
  saveInputs();
  renderMixer();
  swapMic(() => rtc.restartMic()).then(renderMixer);
}

const toDb = (gain) => (gain <= 0.001 ? -60 : 20 * Math.log10(gain));
const fromDb = (db) => (db <= -60 ? 0 : 10 ** (db / 20));
const dbText = (db) => (db <= -60 ? '−∞' : `${db > 0 ? '+' : db < 0 ? '−' : ''}${Math.abs(db).toFixed(1)} dB`);
const shortLabel = (label) => label.replace(/^(Default|Communications) - /, '').replace(/\s*\([0-9a-f]{4}:[0-9a-f]{4}\)$/i, '').replace(/\s*\((Built-in|Virtual|Bluetooth|Aggregate)\)$/, '').replace(/ Microphone$/, ' Mic').replace(/^MacBook (Pro|Air) /, '');

let meters = []; // [{ el, analyser }] while the mixer is open
let streamTaps = []; // analysers we made on whole streams, disconnected on re-render

function tap(stream) {
  const actx = rtc.audio();
  const analyser = new AnalyserNode(actx, { fftSize: 512 });
  const src = actx.createMediaStreamSource(stream);
  src.connect(analyser);
  streamTaps.push(src);
  return analyser;
}

function el(tag, props = {}, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
}

function lamp(kind, label, title, pressed, toggle) {
  const b = el('button', { className: `lamp ${kind}`, textContent: label, title });
  b.setAttribute('aria-pressed', !!pressed);
  b.onclick = () => { toggle(); saveInputs(); renderMixer(); };
  return b;
}

function renderMixer() {
  if (!$('mixer').open) return;
  streamTaps.forEach((s) => s.disconnect());
  streamTaps = [];
  meters = [];
  const mics = state.devices.filter((d) => d.kind === 'audioinput');
  const mixing = rtc.inputs.length > 1 || rtc.inputs.some((x) => x.app);

  const strips = rtc.inputs.map((input, i) => {
    const n = i + 1;
    const meter = el('div', { className: 'meter', ariaHidden: 'true' }, el('i'));
    const analyser = mixing ? rtc.mixParts[i]?.meter : rtc.mic && tap(rtc.mic);
    if (analyser) meters.push({ el: meter, analyser });

    const body = el('div', { className: 'strip-body' }, meter);
    const error = rtc.mixParts[i]?.error;
    if (error) body.append(el('p', { className: 'strip-error', textContent: error }));
    let readout = null;
    if (mixing) {
      const db = toDb(input.gain);
      readout = el('output', { className: 'db', value: dbText(db) });
      const fader = el('input', { type: 'range', className: 'fader', min: -60, max: 6, step: 0.5, value: db, ariaLabel: `Input ${n} level` });
      fader.oninput = () => {
        rtc.setGain(i, fromDb(+fader.value));
        readout.value = dbText(+fader.value);
        saveInputs();
      };
      fader.ondblclick = () => { fader.value = 0; fader.oninput(); }; // console habit: double-click resets to unity
      body.append(el('div', { className: 'fader-slot' }, fader));
    } else {
      body.append(el('p', { className: 'direct', textContent: 'Sent direct, no mixing delay. Add an input to mix.' }));
    }

    const strip = el('section', { className: 'strip', ariaLabel: `Input ${n}` });
    if (mixing) {
      const rm = el('button', { className: 'strip-remove', textContent: '×', ariaLabel: `Remove input ${n}`, title: 'Remove input' });
      rm.onclick = () => changeInputs(() => rtc.inputs.splice(i, 1));
      strip.append(rm);
    }
    strip.append(body);
    if (readout) strip.append(readout);
    // Listen and Solo change only what you hear yourself; Mute changes what friends hear
    strip.append(
      lamp('listen', 'Listen', 'Hear this input yourself, after its fader. Not sent to friends. Use headphones.', input.listen, () => rtc.setListen(i, !input.listen)),
      lamp('solo', 'Solo', 'Hear only soloed inputs yourself, before fader and mute. Friends still hear the normal mix.', input.solo, () => rtc.setSolo(i, !input.solo)),
      mixing
        ? lamp('mute', 'Mute', 'Friends stop hearing this input.', input.muted, () => rtc.setInputMuted(i, !input.muted))
        : lamp('mute', 'Mute', 'Friends stop hearing you (same as the master Mute).', state.muted || state.deafened, () => { state.muted = !state.muted; applyMicState(); }),
    );
    // the console tape doubles as the device picker
    const tape = el('select', { className: 'tape', ariaLabel: `Input ${n} ${input.app ? 'app' : 'device'}`, title: `Choose the ${input.app ? 'app' : 'device'} for this input` });
    if (input.app) {
      const apps = state.apps.some((a) => a.name === input.app) ? state.apps : [{ name: input.app, label: input.app }, ...state.apps];
      tape.append(...apps.map((a) => new Option(`♪ ${a.label}`, a.name, false, a.name === input.app)));
      tape.onchange = () => changeInputs(() => { input.app = tape.value; });
    } else {
      tape.append(...mics.map((d) => new Option(shortLabel(d.label || 'Unnamed device'), d.deviceId, false, d.deviceId === input.id)));
      tape.onchange = () => changeInputs(() => { input.id = tape.value; });
    }
    strip.append(tape);
    return strip;
  });

  const add = el('button', { className: 'strip add', ariaLabel: 'Add an input to the mix' }, el('span', { textContent: '+' }), 'Add input');
  add.onclick = () => changeInputs(() => {
    // Windows lists one mic as "default", "communications" and its own name: skip hardware already in the mix
    const groupOf = (id) => mics.find((d) => d.deviceId === (id || 'default'))?.groupId;
    const used = new Set(rtc.inputs.map((x) => groupOf(x.id)).filter(Boolean));
    const unused = mics.find((d) => !['default', 'communications'].includes(d.deviceId)
      && !rtc.inputs.some((x) => x.id === d.deviceId) && !used.has(d.groupId));
    rtc.inputs.push({ id: unused?.deviceId ?? '', gain: 1, muted: false });
  });
  const addApp = el('button', { className: 'strip add', ariaLabel: 'Add an app\'s sound to the mix' }, el('span', { textContent: '♪' }), 'Add app');
  addApp.onclick = async () => {
    try { state.apps = await window.pingFloyd.listApps(); } catch (e) { return alert(e.message); }
    const unused = state.apps.find((a) => !rtc.inputs.some((x) => x.app === a.name));
    if (!unused) return alert('No other open apps found. Open the app (Apple Music, Chrome…) and try again.');
    changeInputs(() => rtc.inputs.push({ id: '', app: unused.name, gain: 1, muted: false }));
  };
  $('strips').replaceChildren(...strips, add, addApp);

  if (rtc.mic) meters.push({ el: $('master-meter'), analyser: tap(rtc.mic) });
  $('master-mute').setAttribute('aria-pressed', state.muted || state.deafened);
  $('stereo').checked = rtc.stereo;
}

const meterBuf = new Float32Array(512);
function drawMeters() {
  if (!$('mixer').open) return;
  for (const m of meters) {
    m.analyser.getFloatTimeDomainData(meterBuf);
    let peak = 0;
    for (const v of meterBuf) peak = Math.max(peak, Math.abs(v));
    const level = Math.min(1, Math.max(0, (20 * Math.log10(peak || 1e-6) + 60) / 60)); // -60..0 dBFS
    m.shown = Math.max(level, (m.shown ?? 0) - 0.025); // fast attack, slow fall, like a real meter
    m.el.style.setProperty('--level', m.shown.toFixed(3));
  }
  requestAnimationFrame(drawMeters);
}

$('mixer-btn').onclick = async () => {
  $('mixer').showModal();
  await fillDevices(); // renders the mixer
  requestAnimationFrame(drawMeters);
};
$('mixer-close').onclick = () => $('mixer').close();
$('mixer').onclose = () => { streamTaps.forEach((s) => s.disconnect()); streamTaps = []; meters = []; };
$('master-mute').onclick = () => { state.muted = !state.muted; applyMicState(); };

$('output-device').onchange = (e) => {
  state.outputId = localStorage.outputId = e.target.value;
  state.media.forEach(({ el }) => routeOutput(el));
};

// ---------- remote media ----------
rtc.onRemoteStream = (peerId, stream) => {
  const existing = state.media.get(stream.id);
  const hasVideo = stream.getVideoTracks().length > 0;
  if (existing && (existing.el.tagName === 'VIDEO' || !hasVideo)) return;
  if (existing) removeMedia(stream.id); // an audio-only stream gained video: show it as a tile

  if (hasVideo) {
    addTile(stream.id, stream, `${nameOf(peerId)}'s screen`, peerId);
  } else {
    const el = document.createElement('audio');
    el.autoplay = true;
    el.srcObject = stream;
    el.muted = state.deafened;
    routeOutput(el);
    $('audio-sink').append(el);
    state.media.set(stream.id, { el, peerId, stopLevel: watchLevel(stream, peerId) });
  }
};
rtc.onRemoteStreamEnded = (_peerId, stream) => removeMedia(stream.id);
rtc.onPeerClosed = (peerId) => state.media.forEach((m, id) => { if (m.peerId === peerId) removeMedia(id); });

function addTile(key, stream, label, peerId, local = false) {
  const tile = document.createElement('figure');
  tile.className = 'tile';
  const video = document.createElement('video');
  video.autoplay = true;
  video.playsInline = true;
  video.srcObject = stream;
  video.muted = local || state.deafened; // never play our own shared audio back to us
  if (!local) routeOutput(video);
  if (local) video.dataset.local = '1';
  video.title = 'Click for full screen';
  video.onclick = () => video.requestFullscreen();
  const cap = document.createElement('figcaption');
  cap.textContent = label;
  tile.append(video, cap);
  $('stage').append(tile);
  $('stage').hidden = false;
  state.media.set(key, { el: video, tile, peerId });
}

function removeMedia(key) {
  const m = state.media.get(key);
  if (!m) return;
  m.stopLevel?.();
  m.el.srcObject = null;
  (m.tile ?? m.el).remove();
  state.media.delete(key);
  $('stage').hidden = !$('stage').children.length;
}

// ---------- screen share ----------
let selectedSource = null;

$('share-btn').onclick = async () => {
  if (rtc.share) return rtc.stopShare();
  selectedSource = null;
  $('share-start').disabled = true;
  $('share-error').textContent = '';
  $('sources').replaceChildren();
  $('share-dialog').showModal();
  try {
    const sources = await window.pingFloyd.listSources();
    if (!sources.length) {
      $('share-error').textContent = 'No screens or windows to share. If a system picker opened, choose a screen there. On macOS, allow Screen Recording for Ping Floyd in System Settings.';
    }
    $('sources').replaceChildren(...sources.map((s) => {
      const b = document.createElement('button');
      b.type = 'button';
      b.className = 'source';
      b.setAttribute('role', 'option');
      b.setAttribute('aria-selected', 'false');
      const img = document.createElement('img');
      img.src = s.thumb;
      img.alt = '';
      const span = document.createElement('span');
      span.textContent = s.name;
      b.append(img, span);
      b.onclick = () => {
        selectedSource = { id: s.id, name: s.name };
        $('sources').querySelectorAll('.source').forEach((x) => x.setAttribute('aria-selected', x === b));
        $('share-start').disabled = false;
      };
      return b;
    }));
  } catch (e) {
    $('share-error').textContent = `Could not list screens: ${e.message}. On macOS, allow Screen Recording in System Settings.`;
  }
};

$('share-start').onclick = async () => {
  try {
    const stream = await rtc.startShare(selectedSource, {
      height: Number($('res').value) || null,
      fps: Number($('fps').value),
      motion: $('optimize').value === 'motion',
      sound: $('share-sound').checked,
    });
    addTile('local-share', stream, 'Your screen', state.me, true);
    $('share-btn').textContent = 'Stop sharing';
    $('share-dialog').close();
  } catch (e) {
    $('share-error').textContent = `Could not start sharing: ${e.message}`;
  }
};

rtc.onShareEnded = () => {
  removeMedia('local-share');
  $('share-btn').textContent = 'Share screen';
};

setInterval(async () => {
  if (!state.inVoice) return state.latency.clear();
  for (const [id, peer] of rtc.peers) {
    const ms = await rtc.latency(peer).catch(() => null);
    if (ms != null) state.latency.set(id, ms);
  }
  for (const id of state.latency.keys()) if (!rtc.peers.has(id)) state.latency.delete(id);
  renderVoice();
}, 2000);

// ============================================================================
// FILE SHARING (torrent-lite over WebRTC data channels)
// ============================================================================

const PIECE_SIZE = 256 * 1024; // 256 KB

state.files = new Map(); // fileId -> { meta, seeders, downloaders, localPath, handle }
state.seeding = new Map(); // fileId -> FileSeeder
state.downloading = new Map(); // fileId -> FileDownloader

// ---------- SHA-256 helpers ----------
async function sha256(buffer) {
  const hash = await crypto.subtle.digest('SHA-256', buffer);
  return new Uint8Array(hash);
}
function hashToHex(bytes) {
  return [...bytes].map(b => b.toString(16).padStart(2, '0')).join('');
}
function hexToBytes(hex) {
  return new Uint8Array(hex.match(/.{2}/g).map(b => parseInt(b, 16)));
}

// ---------- FileSeeder: we have the file, send pieces on request ----------
class FileSeeder {
  constructor(fileId, file, pieceHashes, rootHash) {
    this.fileId = fileId;
    this.file = file;
    this.pieceHashes = pieceHashes; // Uint8Array[] (SHA-256 each)
    this.rootHash = rootHash;       // SHA-256 of concatenated piece hashes
    this.pieceCount = pieceHashes.length;
    this.pending = new Map(); // pieceIndex -> Set<peerId> waiting
  }

  async handleRequest(peerId, pieceIndex) {
    if (pieceIndex >= this.pieceCount) return;
    const start = pieceIndex * PIECE_SIZE;
    const end = Math.min(start + PIECE_SIZE, this.file.size);
    const chunk = await this.file.slice(start, end).arrayBuffer();
    // Verify before sending (defensive)
    const hash = await sha256(chunk);
    if (hashToHex(hash) !== hashToHex(this.pieceHashes[pieceIndex])) {
      console.error('Seeder: piece hash mismatch', pieceIndex);
      return;
    }
    rtc.sendPiece(peerId, this.fileId, pieceIndex, chunk);
  }

  // Called when a peer sends 'have' - they now have this piece
  onPeerHave(peerId, pieceIndex) {
    const waiters = this.pending.get(pieceIndex);
    if (waiters) waiters.delete(peerId);
  }
}

// ---------- FileDownloader: we want the file, request pieces ----------
class FileDownloader {
  constructor(fileId, meta, saveHandle) {
    this.fileId = fileId;
    this.meta = meta; // { name, size, pieceCount, pieceHashes, rootHash }
    this.saveHandle = saveHandle; // FileSystemFileHandle for writing
    this.have = new Uint8Array(meta.pieceCount); // 0/1
    this.requested = new Uint8Array(meta.pieceCount); // 0/1 (avoid duplicate requests)
    this.peers = new Map(); // peerId -> { have: Uint8Array, lastRequest: 0 }
    this.complete = false;
    this.onProgress = null; // (haveCount, total) callback
    this.startTime = Date.now();
  }

  // A peer announced they have this file (or sent bitfield/have)
  onPeerAnnounce(peerId, haveBitfield) {
    if (!this.peers.has(peerId)) this.peers.set(peerId, { have: haveBitfield, lastRequest: 0 });
    else this.peers.get(peerId).have = haveBitfield;
    this.requestNext();
  }

  onPeerHave(peerId, pieceIndex) {
    const p = this.peers.get(peerId);
    if (p) p.have[pieceIndex] = 1;
    this.requestNext();
  }

  async onPieceReceived(pieceIndex, data) {
    // Verify hash
    const expectedHash = this.meta.pieceHashes[pieceIndex];
    const actualHash = await sha256(data);
    if (hashToHex(actualHash) !== hashToHex(expectedHash)) {
      console.error('Downloader: piece hash mismatch', pieceIndex, 're-requesting');
      this.have[pieceIndex] = 0;
      this.requested[pieceIndex] = 0;
      this.requestNext();
      return;
    }
    // Write to file
    await this.writePiece(pieceIndex, data);
    this.have[pieceIndex] = 1;
    this.requested[pieceIndex] = 0;
    rtc.markPieceHave(null, this.fileId, pieceIndex); // broadcast 'have' to all peers
    if (this.onProgress) this.onProgress(this.haveCount(), this.meta.pieceCount);

    if (this.haveCount() === this.meta.pieceCount) {
      this.complete = true;
      console.log(`Downloaded ${this.meta.name} in ${(Date.now() - this.startTime) / 1000}s`);
      if (this.onComplete) this.onComplete();
    } else {
      this.requestNext();
    }
  }

  haveCount() {
    let c = 0;
    for (const v of this.have) c += v;
    return c;
  }

  // Rarest-first piece selection
  requestNext() {
    if (this.complete) return;

    // Score each piece: rarity (fewest seeders) + not requested + not have
    let bestIndex = -1, bestScore = Infinity;
    for (let i = 0; i < this.meta.pieceCount; i++) {
      if (this.have[i] || this.requested[i]) continue;
      let seeders = 0;
      for (const p of this.peers.values()) if (p.have[i]) seeders++;
      if (seeders === 0) continue; // no one has it yet
      // Score: fewer seeders = higher priority; add small random to break ties
      const score = seeders + Math.random() * 0.1;
      if (score < bestScore) { bestScore = score; bestIndex = i; }
    }
    if (bestIndex === -1) return; // nothing available right now

    // Pick a peer that has it (prefer one with oldest lastRequest)
    let bestPeer = null, bestPeerTime = Infinity;
    for (const [peerId, p] of this.peers) {
      if (p.have[bestIndex] && p.lastRequest < bestPeerTime) {
        bestPeer = peerId; bestPeerTime = p.lastRequest;
      }
    }
    if (!bestPeer) return;

    this.requested[bestIndex] = 1;
    this.peers.get(bestPeer).lastRequest = Date.now();
    rtc.requestPiece(bestPeer, this.fileId, bestIndex);
  }

  async writePiece(index, data) {
    if (!this.saveHandle) return; // in-memory only (not implemented)
    const writable = await this.saveHandle.createWritable({ keepExistingData: true });
    await writable.seek(index * PIECE_SIZE);
    await writable.write(data);
    await writable.close();
  }
}

// ---------- Wire up rtc callbacks ----------
rtc.onFileAnnounce = (peerId, fileId, meta) => {
  console.log('File announced:', meta.name, 'from', peerId, meta.pieceCount, 'pieces in #' + (meta.channel || 'general'));
  // Store file metadata
  if (!state.files.has(fileId)) {
    state.files.set(fileId, { meta, seeders: new Set([peerId]), downloaders: new Set(), local: false, channel: meta.channel || 'general' });
    renderFiles();
  } else {
    state.files.get(fileId).seeders.add(peerId);
  }
  // If we're downloading this file, notify downloader
  const dl = state.downloading.get(fileId);
  if (dl) dl.onPeerAnnounce(peerId, new Uint8Array(meta.pieceCount).fill(1)); // seeder has all
};

rtc.onFilePiece = async (peerId, fileId, pieceIndex, data) => {
  const dl = state.downloading.get(fileId);
  if (dl) await dl.onPieceReceived(pieceIndex, data);
};

rtc.onFileHave = (peerId, fileId, pieceIndex) => {
  const dl = state.downloading.get(fileId);
  if (dl) dl.onPeerHave(peerId, pieceIndex);
  const seeder = state.seeding.get(fileId);
  if (seeder) seeder.onPeerHave(peerId, pieceIndex);
};

rtc.onFileRequest = (peerId, fileId, pieceIndex) => {
  const seeder = state.seeding.get(fileId);
  if (seeder) seeder.handleRequest(peerId, pieceIndex);
};

rtc.onFileBitfield = (peerId, fileId, bitfield) => {
  const dl = state.downloading.get(fileId);
  if (dl && bitfield.length) dl.onPeerAnnounce(peerId, bitfield);
};

// ---------- Start seeding a local file ----------
async function startSeeding(file, channel = state.channel) {
  const pieceCount = Math.ceil(file.size / PIECE_SIZE);
  const pieceHashes = [];
  for (let i = 0; i < pieceCount; i++) {
    const start = i * PIECE_SIZE;
    const end = Math.min(start + PIECE_SIZE, file.size);
    const chunk = await file.slice(start, end).arrayBuffer();
    pieceHashes.push(await sha256(chunk));
  }
  // Root hash = hash of all piece hashes concatenated
  const allHashes = new Uint8Array(pieceCount * 32);
  pieceHashes.forEach((h, i) => allHashes.set(h, i * 32));
  const rootHash = await sha256(allHashes);

  const fileId = hashToHex(rootHash).slice(0, 16); // short ID
  const meta = { name: file.name, size: file.size, pieceCount, pieceHashes, rootHash: hashToHex(rootHash), channel };

  const seeder = new FileSeeder(fileId, file, pieceHashes, rootHash);
  state.seeding.set(fileId, seeder);
  state.files.set(fileId, { meta, seeders: new Set([state.me]), downloaders: new Set(), local: true, channel });
  rtc.announceFile(fileId, meta);
  renderFiles();
  console.log('Seeding:', file.name, fileId, pieceCount, 'pieces in #' + channel);
  return fileId;
}

// ---------- Direct transfer (DCC-style): drag file onto member ----------
async function startDirectTransfer(file, peerId) {
  const peer = rtc.peers.get(peerId);
  if (!peer) return alert('Peer not connected');
  if (!peer.fileDC || peer.fileDC.readyState !== 'open') {
    return alert('File data channel not ready. Try again in a moment.');
  }

  const pieceCount = Math.ceil(file.size / PIECE_SIZE);
  const pieceHashes = [];
  for (let i = 0; i < pieceCount; i++) {
    const start = i * PIECE_SIZE;
    const end = Math.min(start + PIECE_SIZE, file.size);
    const chunk = await file.slice(start, end).arrayBuffer();
    pieceHashes.push(await sha256(chunk));
  }
  const allHashes = new Uint8Array(pieceCount * 32);
  pieceHashes.forEach((h, i) => allHashes.set(h, i * 32));
  const rootHash = await sha256(allHashes);
  const fileId = hashToHex(rootHash).slice(0, 16);
  const meta = { name: file.name, size: file.size, pieceCount, pieceHashes, rootHash: hashToHex(rootHash), channel: 'direct' };

  // Announce only to this peer
  peer.fileDC.send(JSON.stringify({ type: 'announce', fileId, ...meta }));

  // Set up as seeder for this peer only
  const seeder = new FileSeeder(fileId, file, pieceHashes, rootHash);
  state.seeding.set(fileId + ':' + peerId, seeder);
  state.files.set(fileId, { meta, seeders: new Set([state.me]), downloaders: new Set([peerId]), local: true, channel: 'direct' });
  renderFiles();
  console.log('Direct transfer started:', file.name, 'to', peerId, pieceCount, 'pieces');

  // Notify the downloader on the other side (they'll request pieces)
  // We just wait for requests via rtc.onFileRequest
}

// ---------- Start downloading a file ----------
async function startDownloading(fileId) {
  const fileEntry = state.files.get(fileId);
  if (!fileEntry) return;
  const { meta } = fileEntry;

  // Ask for a file handle to save to
  let handle;
  try {
    handle = await window.showSaveFilePicker({
      suggestedName: meta.name,
      types: [{ description: 'All files', accept: { '*/*': ['.*'] } }],
    });
  } catch (e) {
    if (e.name !== 'AbortError') alert('Save cancelled or failed: ' + e.message);
    return;
  }

  const downloader = new FileDownloader(fileId, meta, handle);
  downloader.onProgress = (have, total) => renderFileProgress(fileId, have, total);
  downloader.onComplete = () => {
    state.downloading.delete(fileId);
    fileEntry.local = true;
    fileEntry.handle = handle;
    renderFiles();
    alert(`Downloaded ${meta.name}`);
  };
  state.downloading.set(fileId, downloader);
  fileEntry.downloaders.add(state.me);
  renderFiles();

  // Request from all current seeders
  for (const seederId of fileEntry.seeders) {
    if (seederId !== state.me) downloader.onPeerAnnounce(seederId, new Uint8Array(meta.pieceCount).fill(1));
  }
}

// ---------- UI: Files tab ----------
function renderFiles() {
  const channelName = state.channel;
  $('drop-channel').textContent = channelName;
  const list = $('files-list');
  list.replaceChildren();

  for (const [fileId, entry] of state.files) {
    const { meta, seeders, downloaders, local, handle, channel = 'general' } = entry;
    // Only show files for current channel
    if (channel !== state.channel) continue;
    const seeding = state.seeding.has(fileId);
    const downloading = state.downloading.has(fileId);
    const haveCount = downloading ? state.downloading.get(fileId).haveCount() : (local ? meta.pieceCount : 0);

    const row = document.createElement('div');
    row.className = 'file-row' + (downloading ? ' downloading' : '') + (seeding ? ' seeding' : '');
    row.innerHTML = `
      <span class="file-name">${escapeHtml(meta.name)}</span>
      <span class="file-size">${formatBytes(meta.size)}</span>
      <span class="file-seeders">${seeders.size} seeder${seeders.size !== 1 ? 's' : ''}</span>
      <span class="file-progress" id="progress-${fileId}">${downloading ? `${haveCount}/${meta.pieceCount}` : (local ? '✓' : '⬇')}</span>
    `;
    if (downloading) {
      const bar = document.createElement('div');
      bar.className = 'progress-bar';
      bar.style.setProperty('--progress', `${haveCount / meta.pieceCount * 100}%`);
      row.append(bar);
    }
    const actions = document.createElement('div');
    actions.className = 'file-actions';
    if (!local && !downloading) {
      const btn = document.createElement('button');
      btn.className = 'link';
      btn.textContent = 'Download';
      btn.onclick = () => startDownloading(fileId);
      actions.append(btn);
    }
    if (seeding) {
      const btn = document.createElement('button');
      btn.className = 'link danger';
      btn.textContent = 'Stop seeding';
      btn.onclick = () => stopSeeding(fileId);
      actions.append(btn);
    }
    if (local && handle) {
      const btn = document.createElement('button');
      btn.className = 'link';
      btn.textContent = 'Open';
      btn.onclick = () => handle.getFile().then(f => window.open(URL.createObjectURL(f)));
      actions.append(btn);
    }
    row.append(actions);
    list.append(row);
  }
}

function renderFileProgress(fileId, have, total) {
  const el = $(`progress-${fileId}`);
  if (el) el.textContent = `${have}/${total}`;
  const row = $(`progress-${fileId}`)?.closest('.file-row');
  if (row) {
    const bar = row.querySelector('.progress-bar');
    if (bar) bar.style.setProperty('--progress', `${have / total * 100}%`);
  }
}

function stopSeeding(fileId) {
  state.seeding.delete(fileId);
  const entry = state.files.get(fileId);
  if (entry) entry.seeders.delete(state.me);
  renderFiles();
}

// ---------- Drag & drop ----------
$('files-dropzone').ondragover = (e) => { e.preventDefault(); e.currentTarget.classList.add('drag-over'); };
$('files-dropzone').ondragleave = (e) => { e.currentTarget.classList.remove('drag-over'); };
$('files-dropzone').ondrop = async (e) => {
  e.preventDefault();
  e.currentTarget.classList.remove('drag-over');
  const files = Array.from(e.dataTransfer.files);
  for (const file of files) await startSeeding(file);
};

// ---------- Tab switching ----------
$('tab-chat').onclick = () => switchTab('chat');
$('tab-files').onclick = () => switchTab('files');

function switchTab(tab) {
  $('tab-chat').setAttribute('aria-selected', tab === 'chat');
  $('tab-files').setAttribute('aria-selected', tab === 'files');
  $('panel-chat').hidden = tab !== 'chat';
  $('panel-files').hidden = tab !== 'files';
  if (tab === 'files') renderFiles();
}

// ---------- Chat command parser (for /files, /seed, etc.) ----------
function handle(msg) {
  // Check for /commands in chat messages
  if (msg.t === 'chat' && msg.msg.text.startsWith('/')) {
    const parts = msg.msg.text.slice(1).split(/\s+/);
    const cmd = parts[0].toLowerCase();
    const args = parts.slice(1);
    if (cmd === 'files') return switchTab('files');
    if (cmd === 'seed' && args[0]) {
      // /seed <fileId> - not directly usable, but kept for symmetry
      return;
    }
    if (cmd === 'peers') {
      const lines = ['Peers:'];
      for (const [id, peer] of rtc.peers) {
        lines.push(`${id}: ${nameOf(id)} ${peer.fileDC ? '📁' : ''}`);
      }
      appendMessage({ name: 'System', text: lines.join('\n'), ts: Date.now(), channel: state.channel, from: 0 });
      return;
    }
  }
  return handleMsg(msg);
}

// ---------- Helpers ----------
function escapeHtml(s) {
  return s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
}
function formatBytes(bytes) {
  if (bytes < 1024) return bytes + ' B';
  if (bytes < 1024 * 1024) return (bytes / 1024).toFixed(1) + ' KB';
  if (bytes < 1024 * 1024 * 1024) return (bytes / 1024 / 1024).toFixed(1) + ' MB';
  return (bytes / 1024 / 1024 / 1024).toFixed(1) + ' GB';
}
