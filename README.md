# Ping Floyd

Small peer-to-peer voice, screen share and text chat for a few friends. Voice and video go straight between computers (WebRTC). Whoever clicks **Host** runs the text chat and connection setup inside their own app. There are no servers to run.

## For friends: install

1. Install **Tailscale** (free, https://tailscale.com/download) and join the same tailnet as the host. The host can share their tailnet with you, or everyone can sign in to one shared account.
2. Install Ping Floyd:
   - **Windows:** run `PingFloyd-0.1.0-win-x64.exe`. SmartScreen will warn because the app isn't signed: click *More info → Run anyway*.
   - **Mac:** open `PingFloyd-0.1.0-mac-arm64.dmg` (Apple Silicon) or `PingFloyd-0.1.0-mac-x64.dmg` (Intel) and drag Ping Floyd to Applications. The app isn't signed, so the first launch is blocked. To open it, go to *System Settings → Privacy & Security → Open Anyway*, or run `xattr -cr "/Applications/Ping Floyd.app"` in Terminal.
   - **Linux:** `chmod +x PingFloyd-0.1.0-linux-x86_64.AppImage && ./PingFloyd-0.1.0-linux-x86_64.AppImage`.
3. Open Ping Floyd and enter your name, the room password, and the host's Tailscale IP (`100.x.y.z`). Then click **Join**.

## Hosting

Fill in a room password (required) and click **Host a server on this computer**. The sidebar shows the IP to give friends. Your app has to stay open while people are connected. Chat history is saved on your computer.

## Using it

- **🔊 Lounge** joins voice. You can mute, deafen and leave.
- **Stereo / music mode** sends stereo Opus at 510 kbps with echo cancellation and noise suppression turned off. Use headphones with it, or others will hear themselves.
- **Share screen** lets you pick a whole screen or a single app window, plus resolution (720p, 1080p, 1440p or source), frame rate (15/30/60) and Motion or Text. Click a shared screen to view it full screen.
- **Mixer** (in the voice panel) mixes several inputs into what friends hear, for example a mic plus a guitar interface plus a DAW. Each input has its own fader, mute and meter. Click the label tape at the bottom of a strip to choose its device. With a single input the device is sent direct, with no mixing delay. The master strip has the stereo switch, and the footer chooses where friends' audio plays.
- **DAW routing:** set the DAW's output to a virtual cable (VB-Cable on Windows/Mac, BlackHole on Mac) and add that cable as a mixer input with Stereo on, so friends hear your whole DAW mix. To record friends in the DAW, choose the cable under *Play friends through*.
- The number next to each person in voice is the estimated **one-way delay** from them to you: half the network round trip, plus the receive buffer, plus one 10 ms audio packet. Sound-card buffers aren't included.
- On first launch, macOS asks for Local Network access. Allow it. If a call doesn't connect, Ping Floyd rebuilds the connection automatically after 10 s.
- App/system audio is included with the share on Windows and on macOS 14.2+. On Mac, allow *Screen & System Audio Recording* when asked. Linux shares video only.

## Latency tip

Run `tailscale ping <friend's IP>`. `via <ip>` means a direct connection (good). `via DERP` means Tailscale is relaying traffic, which adds delay. Forwarding UDP port 41641 on one router usually fixes that.

## Can we jam (play guitar together)?

Ping Floyd's voice is built for talking: about 30 ms of its own delay plus half your ping. Playing in time together needs roughly **under 25 ms one way in total**. For that, use a dedicated tool alongside Ping Floyd, such as **SonoBus** (free, peer to peer, Mac/Win/Linux, works over Tailscale) or JackTrip/Jamulus. You'll also need to live within a few hundred km of each other, use wired ethernet, and use an audio interface at a 64–128 sample buffer.

## Developing

```sh
npm install
npm start        # run the app (start it twice to test both sides on one machine)
npm test         # host relay + SDP tests
npm run e2e      # two muted copies make a full call: chat, voice, stereo, screen share
npm run dist     # builds Mac dmgs, Windows exe and Linux AppImage into dist/
```

To test the Linux build in Docker and call it from this machine: run `scripts/linux-docker/start.sh` and then `node scripts/linux-docker/call.js`.

Context for continuing with Claude Code, on any machine, is in `.claude/CLAUDE.md` and `.claude/notes/history.md`.

When running from a terminal on macOS, the *terminal app* needs Microphone, Screen Recording and System Audio Recording permissions. Shared audio comes through as silence if the dev Electron binary lacks the audio-capture plist key, but the packaged app has it.

## Limits / next steps

- **Mesh:** every viewer gets its own copy of your stream, so upload scales with viewers. Fine for 2–4 people. Past that, add an SFU (LiveKit).
- **Without Tailscale:** run `host.js` on a small VPS and add a TURN server (coturn).
- **No code signing:** installers show OS warnings until signed.
