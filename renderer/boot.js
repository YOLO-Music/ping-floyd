// Joins the last room at launch (or resumes a reconnect). Loaded last, so every script is in place before a welcome.
// A page module importing app.js's names.
import './rooms.js';
import { renderRooms, showConnectError, roomShell, storedJson, invite, $, isRoom, savedRoom, connect } from './app.js';
import { phoneLayout } from './people.js';
import { discordBack, accountReady } from './account.js';
import * as appMod from './app.js';
import * as connectMod from './connect.js';
import * as roomsMod from './rooms.js';
import * as liveMod from './rooms-live.js';
import * as files from './files.js';
import * as peopleMod from './people.js';
import * as profilesMod from './profiles.js';
import * as dmsMod from './dms.js';
import * as meMod from './me.js';
import * as accountMod from './account.js';
import * as accountDiscord from './account-discord.js';
import * as accountDialog from './account-dialog.js';
import * as rtcMod from './rtc.js';
import * as mixMod from './mix.js';
import * as nativeMixMod from './native-mix.js';
import * as chatMod from './chat.js';
import * as chatFormat from './chat-format.js';
import * as chatMedia from './chat-media.js';
import * as chatSend from './chat-send.js';
import * as messageActions from './message-actions.js';
import * as songChat from './song-chat.js';
import * as unreadMod from './unread.js';
import * as jamPass from './jam-pass.js';
import * as jamMod from './jam.js';
import * as syncMod from './sync.js';
import * as sdpMod from './sdp.js';
import * as nativePick from './native-pick.js';
import * as smfMod from './smf.js';
import * as clipRing from './clip-ring.js';
import * as eventsMod from './events.js';
import * as togetherMod from './together.js';
import * as riffMod from './riff.js';
import * as clipMod from './clip.js';
import * as voiceMod from './voice.js';
import * as voiceEars from './voice-ears.js';
import * as callMedia from './call-media.js';
import * as cameraMod from './camera.js';
import * as cuesMod from './cues.js';
import * as effectsMod from './effects.js';
import * as soundboardMod from './soundboard.js';
import * as menuMod from './menu.js';
import * as adminMod from './admin.js';
import * as shortcutsMod from './shortcuts.js';
import * as nativeStrip from './native-strip.js';
import * as presetsMod from './presets.js';
import * as scenesMod from './scenes.js';
import * as alertsMod from './alerts.js';
import * as inviteMod from './invite.js';
import * as clockMod from './clock.js';
import * as whatsNew from './whats-new.js';
import * as picsMod from './pics.js';
import * as bethMod from './beth.js';
import * as msgSound from './msg-sound.js';
import * as magicMod from './magic.js';
// The modules S6 took off S4's global bridge, for the e2e (scripts/e2e-lib.js PAGE_SCOPE reads and stubs their names).
// A module moved to a lazy chunk (#508) pushes its own namespace when it loads, instead of being imported here.
globalThis.pfModules = [
  appMod,
  connectMod,
  roomsMod,
  files,
  syncMod,
  peopleMod,
  profilesMod,
  dmsMod,
  meMod,
  accountMod,
  accountDiscord,
  accountDialog,
  rtcMod,
  mixMod,
  nativeMixMod,
  chatMod,
  chatFormat,
  chatMedia,
  chatSend,
  messageActions,
  songChat,
  unreadMod,
  jamPass,
  jamMod,
  sdpMod,
  nativePick,
  smfMod,
  clipRing,
  eventsMod,
  togetherMod,
  riffMod,
  clipMod,
  voiceMod,
  voiceEars,
  callMedia,
  cameraMod,
  cuesMod,
  effectsMod,
  soundboardMod,
  menuMod,
  adminMod,
  shortcutsMod,
  nativeStrip,
  presetsMod,
  scenesMod,
  liveMod,
  alertsMod,
  inviteMod,
  clockMod,
  whatsNew,
  picsMod,
  bethMod,
  msgSound,
  magicMod
];
renderRooms(); // the join screen's rooms, drawn before .joining comes off (needs railLabel and profiles.ts's colorOf: here every script is in)
if (sessionStorage.removed) {
  showConnectError(sessionStorage.removed);
  delete sessionStorage.removed;
  sessionStorage.left = 1;
}
if (document.documentElement.classList.contains('switching')) roomShell(storedJson('retry', {}, sessionStorage).address); // a room switch (theme.js)
// Launch straight into the last room (saved, so its password worked) through the retry path: a server that's down is
// retried, a rejection shows the join screen. Not after you left (Leave, Cancel, removed) until this app/tab closes.
// only named rooms: a friend's hosted IP is often off, and would sit retrying every launch
function launch() {
  if (invite) {
    // an invite link (app.js takeInvite): its room, joined at once under your saved name, else filled in
    delete sessionStorage.left;
    delete sessionStorage.invite;
    $('address').value = invite.address;
    $('password').value = invite.password;
    if (localStorage.name)
      sessionStorage.retry = JSON.stringify({ ...invite, n: 0, switch: true }); // refused: the join screen, as a switch
    else {
      delete sessionStorage.retry;
      $('invite-app').hidden = phoneLayout.matches;
    } // the desktop app is for computers
  }
  const last = !sessionStorage.left && localStorage.name && isRoom(localStorage.address ?? '') && savedRoom(localStorage.address ?? '');
  const resume = storedJson('retry', null, sessionStorage) ?? (last && { address: last.address, password: last.password, n: 0 });
  $('connect').classList.toggle('joining', !!resume);
  // --bench-log (main.ts): the join screen's first frame (a task after its rAF runs once it's drawn); joining at launch,
  // the room view's (connect.ts, on the welcome)
  if (!resume) requestAnimationFrame(() => setTimeout(() => window.pingFloyd?.benchLog?.('interactive')));
  if (resume) {
    sessionStorage.retry = JSON.stringify(resume);
    $('password').value = resume.password;
    connect(resume.address);
  }
}
// signed in (account.js): the account's settings first (≤ 5 s; a reload if any changed); a guest starts at once, as always
// (and back from Discord on the web: account-discord.ts discordReturn)
if (localStorage.account || discordBack !== null) accountReady.then((reloading) => reloading || launch());
else launch();

// S4's global bridge: the e2e scripts' page.evaluate and theme.js (a classic script) reach these as globals (shrink it)
Object.entries({ launch: { get: () => launch } }).forEach(([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true }));
