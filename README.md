# Ping Floyd

A small Discord-style app for a few friends: voice chat, screen sharing and text chat. Voice and video go straight between your computers. Whoever clicks **Host** runs the text chat and connection setup inside their own copy of the app, so there are no servers to rent or run.

Runs on Windows, macOS and Linux.

## What you need

| App | Who needs it | Why |
|---|---|---|
| **[Tailscale](https://tailscale.com/download)** (free) | Everyone | Connects your computers to each other privately, without opening router ports. |
| **Ping Floyd** | Everyone | This app. One installer per operating system (see below). |
| Headphones | Recommended | Needed for *Stereo / music mode* (it turns echo cancellation off). |
| [VB-Audio Virtual Cable](https://vb-audio.com/Cable/) (Windows/Mac) or [BlackHole](https://existential.audio/blackhole/) (Mac) | Optional | Sends your DAW's output into the call, or records friends in your DAW. |
| [SonoBus](https://sonobus.net) | Optional | For playing music *in time* together. See [Can we jam?](#can-we-jam-play-guitar-together) |

## Install

### 1. Set up Tailscale (everyone)

1. Install Tailscale from https://tailscale.com/download and sign in.
2. Get everyone into **the same tailnet** (Tailscale's name for your private network). The person hosting invites the others from the Tailscale admin console (*Users → Invite users*). Alternatively, everyone can sign in to one shared account.
   Everyone needs to be in it, not only the host: voice goes directly between every pair of people in the call.
3. Check it works: everyone's computer shows up in the Tailscale app, and each has an IP address starting with `100.`.

### 2. Install Ping Floyd

Get the installer for your system from whoever runs your group. To build the installers yourself, see [Developing](#developing).

- **Windows:** run `PingFloyd-0.1.0-win-x64.exe`. The app isn't signed, so SmartScreen warns you: click *More info → Run anyway*. It installs for your user only and starts right away.
- **Mac:** open `PingFloyd-0.1.0-mac-arm64.dmg` (Apple Silicon: M1 and later) or `PingFloyd-0.1.0-mac-x64.dmg` (Intel), then drag Ping Floyd to Applications. The app isn't signed, so macOS blocks the first launch. To open it, go to *System Settings → Privacy & Security → Open Anyway*, or run `xattr -cr "/Applications/Ping Floyd.app"` in Terminal.
- **Linux:** `chmod +x PingFloyd-0.1.0-linux-x86_64.AppImage && ./PingFloyd-0.1.0-linux-x86_64.AppImage`. If it complains about FUSE on Ubuntu 22.04 or later, install `libfuse2` (`libfuse2t64` on 24.04).

### 3. First launch: allow access

- **Windows:** the first time you host, Windows asks whether Ping Floyd may use the network. Click **Allow**, or friends can't connect to you.
- **Mac:** allow **Microphone** and **Local Network** when asked. When you first share your screen, allow **Screen & System Audio Recording** in System Settings and reopen the app.
- **Linux:** on Wayland desktops, screen sharing may open your desktop's own picker first.

## Use it

### Start a room (one person: the host)

1. Open Ping Floyd, type your name and a **room password** (required), then click **Host a server on this computer**.
2. The sidebar shows **Friends join with** and an address. If you're on Tailscale it starts with `100.`. Click **Copy** and send it to your friends along with the password.
3. Keep the app open: the room closes when the host quits. Chat history is saved on the host's computer.

### Join a room (everyone else)

Open Ping Floyd, type your name, the room password and the host's address (`100.x.y.z`), then click **Join**.

### In the room

- **Text:** pick `# general` or `# random` on the left and type at the bottom.
- **Voice:** click **🔊 Lounge** to join. The buttons are **Mute**, **Deafen** (mute and stop hearing others) and **Leave**. The number next to each person is the estimated one-way delay from them to you.
- **Share screen:** click **Share screen** and pick a whole screen or one app window. Then choose the resolution (720p, 1080p, 1440p or source), frame rate (15, 30 or 60) and **Motion** (games, video) or **Text** (code, documents). Click **Go live**. Anyone can click a shared screen to watch it full screen.
  - **Include computer sound** sends what your computer is playing (Windows and macOS 14.2+; Linux shares video only). It sends *everything* you hear, including friends' voices, so friends may hear themselves echo. Turn it on only for a game or video.
- **Zoom / text size:** use the **Zoom** menu next to your name (bottom left), or **Ctrl** `+` / `-` / `0` (**Cmd** on Mac). Your choice is remembered.
- **Stereo / music mode** (in the Mixer): sends stereo at studio quality (510 kbps) with echo cancellation and noise suppression off. Use headphones, or others will hear themselves.

### Mixer: mic, instrument and DAW together

Click **Mixer** in the voice panel. Each input strip has a fader, a mute button and a meter. Click the label at the bottom of a strip to choose its device, and **+ Add input** to add another (for example mic + guitar interface). With one input, the device is sent directly with no added delay.

- **Send your DAW mix:** set your DAW's output to the virtual cable (VB-Cable or BlackHole), add that cable as a mixer input, and turn on **Stereo**.
- **Record friends in your DAW:** choose the virtual cable under **Play friends through** at the bottom of the mixer, and record that cable in your DAW.

## Troubleshooting

- **"Could not reach …":** check that the host's app is open, both of you are connected in Tailscale, and the address is right. A host on Windows must have clicked **Allow** on the firewall prompt. If they didn't, open *Windows Security → Firewall & network protection → Allow an app through firewall* and tick Ping Floyd.
- **Voice doesn't connect:** Ping Floyd rebuilds a stuck connection automatically after 10 seconds. If it never connects, check that everyone is in the same tailnet.
- **High delay:** run `tailscale ping <friend's 100.x IP>`. `via <ip>` means a direct connection (good). `via DERP` means Tailscale is relaying your traffic, which adds delay. Forwarding UDP port 41641 on one router usually fixes that.
- **Friends hear an echo of themselves:** the person sharing has **Include computer sound** on, or isn't wearing headphones in Stereo mode.
- **No screens listed when sharing (Mac):** allow Screen Recording for Ping Floyd in *System Settings → Privacy & Security*, then reopen the app.

## Can we jam (play guitar together)?

Ping Floyd's voice is built for talking: about 30 ms of its own delay plus half your ping. Playing in time together needs roughly **under 25 ms one way in total**. For that, run a dedicated tool alongside Ping Floyd: **SonoBus** (free, peer to peer, Mac/Windows/Linux, works over Tailscale), JackTrip or Jamulus. You'll also need to live within a few hundred km of each other, use wired ethernet, and use an audio interface at a 64–128 sample buffer.

## Developing

You need [Node.js](https://nodejs.org) 22 or newer and git.

```sh
npm install
npm start        # run the app (start it twice to test both sides on one machine)
npm test         # host relay + SDP tests
npm run e2e      # two muted copies make a full call: chat, zoom, mixer, voice, stereo, screen share
npm run dist     # installers for this system into dist/
```

- `npm run dist` builds the installers for the system you run it on. macOS can also build the Windows and Linux ones.
- To test the Linux build in Docker and call it from this machine: run `scripts/linux-docker/start.sh` and then `node scripts/linux-docker/call.js` (needs Docker; on Windows run the `.sh` from Git Bash or WSL).
- On macOS, when running from a terminal, the *terminal app* needs Microphone, Screen Recording and System Audio Recording permissions.
- Context for continuing with Claude Code, on any machine, is in `.claude/CLAUDE.md` and `.claude/notes/history.md`.

## Limits

- **Group size:** everyone sends their own copy of their audio and video to each other person, so upload use grows with each viewer. Fine for 2–4 people.
- **Needs Tailscale:** to drop it, `host.js` would run on a small server, plus a TURN relay (coturn).
- **Not code-signed:** installers show security warnings until they are signed.
