<p align="center">
  <img src="renderer/icon-512.png" width="96" alt="">
</p>
<h1 align="center">Ping Floyd</h1>
<p align="center"><b>Voice, chat and a jam room for a few musician friends.</b><br>Like Discord, but with a real mixer, low-latency guitar and a shared song timeline.</p>

<p align="center">
  <a href="https://github.com/YOLO-Music/ping-floyd/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/YOLO-Music/ping-floyd?label=release"></a>
  <a href="https://github.com/YOLO-Music/ping-floyd/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/YOLO-Music/ping-floyd/actions/workflows/ci.yml/badge.svg"></a>
  <a href="#license"><img alt="pf-host: AGPL-3.0" src="https://img.shields.io/badge/pf--host-AGPL--3.0-blue"></a>
</p>

<p align="center">
  <a href="https://github.com/YOLO-Music/ping-floyd/releases/latest"><img alt="Download for Windows" src="https://img.shields.io/badge/Download-Windows-5865F2?style=for-the-badge"></a>
  <a href="https://github.com/YOLO-Music/ping-floyd/releases/latest"><img alt="Download for Mac" src="https://img.shields.io/badge/Download-Mac-5865F2?style=for-the-badge"></a>
</p>

<p align="center"><img src="docs/screenshots/chat.png" width="820" alt="Ping Floyd's chat on a computer"></p>

Voice and video go straight between your computers. One of you **hosts a room** in the desktop app and everyone else joins it; the host's app keeps the chat and connects the calls. Nothing else to install, and the app updates itself.

> **The official server is private.** ping.shittydev.com is for the project's developers only (people on its list, by Discord account). Everyone else hosts their own room in the desktop app: it has every feature and nothing to set up. See [First join](#first-join).

**Contents:** [Install](#install) · [First join](#first-join) · [Host a room](#host-a-room) · [Features](#features) · [How to record](#how-to-record) · [FAQ](#faq) · [Troubleshooting](#troubleshooting) · [For developers](#for-developers) · [License](#license)

## Install

Get the file for your computer from the **[latest release](https://github.com/YOLO-Music/ping-floyd/releases/latest)** (under *Assets*). No GitHub account needed.

| Computer | File | Notes |
|---|---|---|
| **Windows** | `PingFloyd-<version>-win-x64.exe` | SmartScreen warns once: *More info → Run anyway*. |
| **Mac, Apple Silicon** (M1 and later) | `PingFloyd-<version>-mac-arm64.dmg` | Drag to Applications, then *Open Anyway* once (below). |
| **Mac, Intel** | `PingFloyd-<version>-mac-x64.dmg` | Same as above. |
| **Phone or any browser** | [ping.shittydev.com](https://ping.shittydev.com) | Only for people on the official server's list (below). |

<details>
<summary><b>Windows</b> step by step</summary>

1. Run `PingFloyd-<version>-win-x64.exe`. The app isn't code-signed, so SmartScreen says "Windows protected your PC": click **More info → Run anyway**.
2. It installs for your user only and opens right away.
3. Only if you host a room on your own computer: click **Allow** when Windows asks about the network.

</details>

<details>
<summary><b>Mac</b> step by step, and the one-time "Open Anyway"</summary>

1. Open the `.dmg` and drag **Ping Floyd** to **Applications**.
2. Open it. macOS says "Apple could not verify…" (the app isn't notarized by Apple). Click **Done**.
3. Go to **System Settings → Privacy & Security**, scroll down and click **Open Anyway** next to Ping Floyd. Or run `xattr -cr "/Applications/Ping Floyd.app"` in Terminal.
4. Allow **Microphone** and **Local Network** when asked (and **Camera** the first time you turn it on). Sharing your screen asks for **Screen & System Audio Recording**; reopen the app after allowing it.

You only do this once: updates install themselves without the warning and keep your microphone permission. Keep the app in Applications (not the `.dmg` or Downloads), or it can't update itself.

</details>

<details>
<summary><b>Phone or browser</b> (official server only)</summary>

The web app runs on the official server, which is private: it lets in only the Discord accounts on its list. A browser can't join a room hosted in the desktop app, so friends of a hosted room use the desktop app.

On the list? Open **https://ping.shittydev.com**, **Sign in with Discord** and join by room name. On a phone, add it to your home screen (iPhone: Safari → Share → *Add to Home Screen*; Android: Chrome menu → *Add to Home screen*). It's always the latest version.

Chat, voice, your phone's camera, the mixer and watching shares and the jam room all work. Hosting, *Add app*, low-latency guitar and recording need the desktop app. On an iPhone, **Speaker** switches between the loudspeaker and the earpiece.

</details>

**Updates:** the app checks every 30 minutes and downloads in the background. A green **Restart to update** button appears when it's ready, or it installs the next time you quit.

## First join

**Host a room** (everyone, desktop app):

1. Open Ping Floyd and click **Or host a server on this computer** at the bottom of the join card.
2. The sidebar shows **Friends join with** and an address. Send it to your friends.
3. Friends open the desktop app and type that address instead of a room name. Click **Lounge** to join voice. Use headphones.

Over the internet, everyone needs [Tailscale](https://tailscale.com/download) in the same tailnet (the address starts with `100.`); on one network it just works. Keep your app open: the room closes when you quit. [More on hosting](#host-a-room).

**On the official server** (the project's developers): **Sign in with Discord**, type the **room name** and **room password**, then **Join**. Not on the list? The app says *You're not on this server's list* and offers **Host a room**. Anyone already on the list can add a Discord username in their account's **Server access** section.

Next time the app opens straight into your last room. Add more rooms with **+** on the left; right-click a room to forget it.

## Features

<table>
<tr>
<td width="50%"><img src="docs/screenshots/call.png" width="400" alt="A call with the dock of call buttons"><br><b>Calls.</b> Voice, cameras and screen or app sharing with sound, straight between computers.</td>
<td width="50%"><img src="docs/screenshots/mixer.png" width="400" alt="The mixer with a Low latency strip"><br><b>Your own mixer.</b> Mic, instrument, vocal, a DAW or an app, each with Trim, a pan dial, To call, Hear, Solo and Mute. Meters have dB numbers and a peak readout like a DAW (click it to reset). Drag strips into any order, and save scenes to bring a whole setup back in one click.</td>
</tr>
<tr>
<td><img src="docs/screenshots/jam.png" width="400" alt="The jam room's song timeline"><br><b>Jam room.</b> A shared song with its own chat: record takes, add MIDI instrument tracks, pan and reorder tracks by dragging, comp, edit, and export WAV or MP3.</td>
<td><img src="docs/screenshots/phone.png" width="200" alt="A call on a phone"><br><b>On your phone.</b> The same rooms in the browser, with tabs for Chat, Voice and People.</td>
</tr>
<tr>
<td><img src="docs/screenshots/person.png" width="400" alt="A friend's profile card"><br><b>Your own mix of friends.</b> Click someone for their volume, instrument volume, Mute for me or a message.</td>
<td><img src="docs/screenshots/settings.png" width="400" alt="User settings"><br><b>Settings.</b> Profile, notifications, Do Not Disturb, keyboard shortcuts and audio quality.</td>
</tr>
</table>

**Also in the box**

- **Chat:** text channels, DMs, a chat inside every jam song, GIFs, pictures, files sent straight from your computer (up to 1 GB), and 60-second **riffs** of your mix.
- **Low latency** (Windows and Mac): your interface through ASIO, WASAPI or CoreAudio, with the free TONE3000 amp and any VST3 effects. A **vocal strip** can use a second input beside the interface.
- **DAW hookup:** add a DAW / Music input and the app finds your virtual cable or your interface's loopback, checks the signal and shows the steps for your DAW.
- **Protect and built-in effects:** **Protect** (on by default) turns loud peaks down so a hot guitar or a shout doesn't distort for your friends. Low latency strips come with Reverb, Delay, EQ and Compressor: no plug-ins to install.
- **MIDI in the jam room:** drop in a MIDI file (or make a Keys, Bass, Pad or Drums track) and the parts play through a built-in synth or your own instrument plug-in. When you change a part, your desktop app turns it into audio a moment later (you'll see "Bouncing…" on the track) and everyone hears it, even on the web. Drag a region out to get the .mid back.
- **Scenes and presets:** save your whole mixer, or one strip's settings, under a name and load it back later. Signed in, they follow you to your other computers.
- **Audio quality:** **Max** (default), **High** or **Data saver**, in User settings.
- **Playing together:** a click for everyone in time, **Plays for** to play a jam song to everyone, and **Clip that** to keep the last few minutes of a call.
- **MIDI:** a pedal or controller for Mute, push-to-talk, and the jam room's Play and Record.
- **Accounts (optional):** sign in with a username and password, or with Discord, to keep your settings on every device. New accounts are made on the official server, so they are for the people on its list; everyone else uses the app as a guest, which has every feature. Your saved room passwords and admin keys are scrambled with a strong lock, so only your own computers can read them. You get a recovery code when you sign up: keep it. If you already use Ping Floyd as a guest, a small card tells you sign-in is here; **Not now** hides it for good. Guests work as before.
- **Statuses and unread, like Discord:** Online, Idle, Do Not Disturb or Invisible with a custom status, a status dot on every picture, unread channels in bold with "N new messages since …", and read state that follows you between devices.
- **Looks:** themes in User settings > Appearance, including **Blurple**, which matches Discord's dark look.
- **Jam room extras:** notes on parts of a song (press **N**) with @mentions, track heights (S, M, L, XL or Fit), a Console view with full mixer strips, and recording set up per track like a DAW.
- **Notifications:** pop-ups, a sound and the unread badge (on the Dock on a Mac), set like Discord's: each channel, room or song chat can be on, off or muted for a while, plus Do Not Disturb. The new **Uh-oh** message sound is the default; you can switch to the **Classic** blips or pick **your own sound file**.
- **In-game overlay** (desktop, off by default; User settings > Voice and audio): who's in the call, with a ring on whoever's talking, in a corner over your game. **Ctrl/⌘ + Shift + O** (change it in Keyboard shortcuts) makes its Mute and Deafen clickable; press it again or click your game to go back. It shows over windowed and borderless games, not over games in exclusive full screen. On a Mac it is made to float over full-screen apps too, but that hasn't been checked by hand yet.
- **Small things:** server updates don't drop your call, a right-click menu with spelling fixes, a tray icon, global Mute and Deafen hotkeys, push-to-talk, a soundboard and admin tools.

## Host a room

Hosting is how everyone outside the developer list uses Ping Floyd, and it is fully supported.

- **Start:** click **Or host a server on this computer** on the join card (or **Host a room** when the official server says you're not on its list). The sidebar shows **Friends join with** and an address.
- **Friends join** by typing that address in the desktop app. A browser or phone can't join a hosted room.
- **Over the internet:** everyone joins the same [Tailscale](https://tailscale.com/download) tailnet (free); the address starts with `100.`. On one home network nothing else is needed.
- **The room lives on the host's computer:** its chat and jam songs are kept there, and the room is open only while the host's app is.
- **Windows:** click **Allow** the first time Windows asks about the network.

<details>
<summary><b>Low-latency guitar setup</b> (Windows and Mac)</summary>

1. Install the free [TONE3000 plug-in](https://www.tone3000.com/plugin/download). Optional free effects (VST3): [ChowDSP BYOD](https://github.com/Chowdhury-DSP/BYOD/releases) and [Dragonfly Reverb](https://github.com/michaelwillis/dragonfly-reverb/releases), or **Install free effects** in the mixer.
2. Plug in your interface. On a Mac, set it to **48 kHz** in *Audio MIDI Setup*. On Windows, its ASIO driver is best; without one, Windows audio works too.
3. Open the **Mixer**, **+ Add input**, pick **Instrument**, then your interface and input. Choose a tone with **Open TONE3000** and add effects with **+**. Turn on **Hear**, with headphones on the interface.

</details>

## How to record

Jam takes line up only as well as the app knows the delay between it and your ears and mic. It knows that exactly only when it runs your sound card itself (**Low latency**) or measures it through a cable (**Measure**). Takes are recorded in the desktop app (the web app and phones listen and play along). Use the first setup you can:

- **Best: an audio interface and wired headphones, through Low latency** (desktop app). Takes land to the sample, with nothing to set. *Why:* the app opens the interface itself and knows its round trip, the way a DAW uses the delay the driver reports ([REAPER's guide](https://www.reaper.fm/userguide/ReaperUserGuide681c.pdf), p. 74; Logic's [Resulting Latency](https://support.apple.com/guide/logicpro/audio-devices-settings-lgcpbb81aca5/mac)).
- **Also good:** **DAW hookup** (press **Measure** in the jam room's ⚙ once: a click goes round the cable and comes back), or a **vocal strip** on a second input beside your interface.
- **Works, less exact: a built-in or USB mic with speakers, without Low latency** (desktop app). Takes land within about ±10 ms; nudge them with **Recording offset** in ⚙. For exact takes with the same mic, press **Low latency** on its strip: it runs a built-in or USB mic too. *Why:* without Low latency the app hears you through its built-in browser, which only gets [an estimate](https://developer.mozilla.org/en-US/docs/Web/API/AudioContext/outputLatency) of its output delay.
- **Not supported for recording** (fine for listening):
  - **Bluetooth headphones, earbuds or headsets.** They add 100–300 ms that the system often doesn't report, and using their mic drops the sound to phone-call quality. *Why:* Apple says to use Bluetooth with Logic ["for mixing or listening only"](https://support.apple.com/105040), and a headset mic switches Bluetooth to an [8 or 16 kHz call mode](https://learn.microsoft.com/windows-hardware/drivers/bluetooth/bluetooth-classic-audio).
  - **A built-in or laptop mic while you listen on headphones, with no interface.** *Why:* nothing measures that delay, and the mic can't hear your headphones to check it. Use Low latency instead.

## FAQ

<details>
<summary><b>Is it free? Do my friends need an account?</b></summary>

Free, and no account is needed: host a room and send your friends its address. An account is optional and only keeps your settings across devices.

</details>

<details>
<summary><b>Can we play music in time together?</b></summary>

Talking, yes; tight playing, only nearby. A call has about 40 ms of delay plus half your ping, and playing in time needs under about 25 ms. Use the jam room instead (record your parts over a shared song), or run SonoBus, JackTrip or Jamulus beside Ping Floyd.

</details>

<details>
<summary><b>Who can hear me?</b></summary>

Only the people in your voice channel. Each mixer input has **To call**: turn it off to practise privately while you still hear yourself. The jam room mutes you in voice while you record a take.

</details>

<details>
<summary><b>How many people fit in a call?</b></summary>

Everyone sends their own copy to each other person, so 2 to 4 people work best.

</details>

<details>
<summary><b>Why can't I join ping.shittydev.com?</b></summary>

The official server is private: it's for the project's developers, by Discord account. Host your own room in the desktop app instead ([how](#host-a-room)); it has every feature.

</details>

<details>
<summary><b>Where are my messages kept?</b></summary>

In a hosted room, on the host's computer. On the official server, on its room server (Cloudflare). Files you send stay on your computer until a friend downloads them: keep the app open until they download it. A room nobody joins for 90 days deletes itself.

</details>

## Troubleshooting

<details>
<summary>Show the common fixes</summary>

- **"This server is private" / "You're not on this server's list":** the official server only lets in its developers. Click **Host a room** instead, or ask someone on the list to add your Discord username.
- **"Could not reach the room server":** check your internet. Some office, school and VPN networks block it.
- **Voice doesn't connect but chat works:** the app retries a stuck call after 10 seconds. If it never connects, both networks block direct connections (some hotspots and offices do).
- **Friends hear an echo of themselves:** someone isn't on headphones, or a Mac user shares with **Include computer sound** on.
- **"Too many wrong passwords":** after 5 wrong tries the room ignores that computer for a minute.
- **Windows: "Windows protected your PC" with no *Run anyway* button:** click **More info** first: the button only shows after it. Still none? *Smart App Control* or a work/school policy blocks every unsigned app; check *Windows Security → App & browser control → Smart App Control*.
- **Mac: "Ping Floyd is damaged and can't be opened" or no *Open Anyway* button:** run `xattr -cr "/Applications/Ping Floyd.app"` in Terminal, then open it again.
- **The warning came back after an update:** the app showed **Download** instead of **Restart to update** (its own update failed), so the new installer came through your browser. Do the one-time steps under [Install](#install) again.
- **No screens listed when sharing (Mac):** allow Screen Recording for Ping Floyd in *System Settings → Privacy & Security*, then reopen the app.
- **Hosting:** "Could not reach <address>" means the host's app is closed, someone isn't in the same tailnet, or Windows' firewall wasn't allowed (*Windows Security → Firewall & network protection → Allow an app through firewall*).

</details>

## For developers

<details>
<summary>Build, test and release</summary>

You need [Node.js](https://nodejs.org) 22 or newer and git. Project rules and architecture are in [`.claude/CLAUDE.md`](.claude/CLAUDE.md).

```sh
npm install
npm start          # run the app
npm test           # unit tests (pf-host's skip when it isn't built)
npm run e2e:web    # the web app in two headless Chrome tabs (needs Chrome and `cd server && npm install`)
npm run e2e        # two muted desktop copies make a full call (one run at a time)
npm run shots      # the README's screenshots into docs/screenshots (from the web e2e, made-up people)
npm run native:build  # pf-host, the native guitar engine (JUCE, CMake; Windows and Mac)
npm run dist       # installers for this system into dist/
```

- **Layout:** `desktop/` (Electron main process), `renderer/` (the page, also the web app), `server/` (room server), `shared/` (rules both servers and the desktop use), `native/` (pf-host), `test/` (unit tests), `scripts/` (e2e, release, tools).
- **Room server and web app:** `server/` (a Cloudflare Worker, one Durable Object per room, the same messages as `desktop/host.ts`). `cd server && npm test`; try it locally with `npx wrangler dev`.
- **Continuous deployment:** every merge to `main` runs CI, then `cd.yml` deploys the room server and web app (health-checked, rolled back if it fails) and, when `changes/*.md` notes are waiting, releases a patch on its own. A failed release opens a `release-failure` issue. The repo variable `AUTO_RELEASE=off` pauses automatic releases.
- **Release by hand:** `gh workflow run release.yml -f bump=minor` (or `patch`, `major`). It bumps the version, writes the notes from `changes/*.md`, builds the installers, deploys the room server and publishes the release. Feature PRs add a `changes/<branch>.md` and leave `CHANGELOG.md` alone.
- **Private server:** the official Worker is private when its `ALLOWED_DISCORD` secret (Discord usernames, set from the GitHub secret of the same name by `deploy.yml`) is set; unset, a deployed Worker is open to all. Hosting in the desktop app never asks.
- `main` takes pull requests only.

</details>

## License

- **pf-host** (`native/engine/`, the native guitar engine) is AGPL-3.0, because it is built on JUCE under its AGPL option; see [native/LICENSE.md](native/LICENSE.md). The app talks to it only as a separate process.
- The rest of the app is MIT ([LICENSE](LICENSE)) and uses no GPL, LGPL or AGPL code: CI checks every dependency's license.
- The TONE3000 plug-in isn't part of Ping Floyd; you install it yourself under TONE3000's terms.
