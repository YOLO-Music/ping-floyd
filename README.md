# Ping Floyd

A small Discord-style app for a few friends: voice chat, screen sharing and text chat. Voice and video go straight between your computers. Everyone types the same **room name** and password, and a small room server (on Cloudflare) handles the text chat and connection setup. Nothing else to install.

Runs on Windows, macOS and Linux.

## What you need

| App | Who needs it | Why |
|---|---|---|
| **Ping Floyd** | Everyone | This app. One installer per operating system (see below). |
| [Tailscale](https://tailscale.com/download) (free) | Only to host on your own computer | Not needed for rooms. See [Host on your own computer](#host-on-your-own-computer-no-internet-server). |
| Headphones | Recommended | Needed for *Stereo / music mode* (it turns echo cancellation off). |
| [VB-Audio Virtual Cable](https://vb-audio.com/Cable/) (Windows/Mac) or [BlackHole](https://existential.audio/blackhole/) (Mac) | Optional | Sends your DAW's output into the call, or records friends in your DAW. Not needed for apps like Apple Music or Chrome on Windows 11: the mixer's **Add app** does that. |
| [SonoBus](https://sonobus.net) | Optional | For playing music *in time* together. See [Can we jam?](#can-we-jam-play-guitar-together) |

## Install

### 1. Install Ping Floyd

Download the installer for your system from the **[latest release](https://github.com/awgibson/ping-floyd/releases/latest)** (under *Assets*). No GitHub account needed. To build the installers yourself, see [Developing](#developing).

- **Windows:** run `PingFloyd-<version>-win-x64.exe`. The app isn't signed, so SmartScreen warns you: click *More info → Run anyway*. It installs for your user only and starts right away.
- **Mac:** open `PingFloyd-<version>-mac-arm64.dmg` (Apple Silicon: M1 and later) or `PingFloyd-<version>-mac-x64.dmg` (Intel), then drag Ping Floyd to Applications. The app is self-signed but not notarized by Apple, so macOS blocks the first launch ("Apple could not verify…"). To open it, go to *System Settings → Privacy & Security → Open Anyway*, or run `xattr -cr "/Applications/Ping Floyd.app"` in Terminal.
- **Linux:** `chmod +x PingFloyd-*-linux-x86_64.AppImage && ./PingFloyd-*-linux-x86_64.AppImage`. If it complains about FUSE on Ubuntu 22.04 or later, install `libfuse2` (`libfuse2t64` on 24.04), or start it with `--appimage-extract-and-run`. Note: where Ubuntu blocks user namespaces (24.04), the AppImage starts Chromium without its sandbox.

**Updates:** you only download the installer once. Your version is shown under the Join form and next to your name (bottom left). On **Windows and Linux**, Ping Floyd checks for a new version when it starts (and every 30 minutes while open) and downloads it in the background, showing *Downloading update… 42%*. Then a green **Restart to update** button appears: click it to restart into the new version, or just keep going and it installs the next time you quit. On **Mac** it works the same way from version 0.2.35, and the new version opens without the "Apple could not verify…" warning (only the very first install needs *Open Anyway*). Ping Floyd must be in a folder you can write to, like Applications: if it runs from the `.dmg` or from Downloads, or the update fails, a **Download Ping Floyd x.y.z** button appears instead, with the reason under it; drag the new app to Applications. Coming from 0.2.34 or older, that Download button is how you get 0.2.35 once (then clear the warning with *Open Anyway* or `xattr -cr` one last time).

**On a phone (or any browser):** open **https://ping.shittydev.com**, join by room name, and on a phone add it to your home screen (iPhone: Safari → Share → *Add to Home Screen*; Android: Chrome menu → *Add to Home screen*). Nothing to install, and it is always the latest version. The tabs at the bottom switch between **Chat**, **Voice** (tap the green *Lounge* button to join) and **People**; during a call, Mute, Deafen and Leave stay at the bottom. Voice, chat, the mixer, your phone's camera (front or back, with **Flip** to switch) and watching screen shares and cameras work. In a browser on a computer you can also share your screen (the browser asks what to share; tick *Share audio* there for sound). Hosting, *Add app*, zoom, and screen sharing from a phone need the desktop app, and a browser can't join a server on someone's computer. The screen stays on during a call: phone browsers may cut the mic when the phone sleeps. On an iPhone, the green **Speaker** button switches friends between the loudspeaker (on) and the earpiece (off); Android picks by itself (loudspeaker, or your headset or Bluetooth when connected).

### 2. First launch: allow access

- **Windows:** only if you host on your own computer, Windows asks whether Ping Floyd may use the network. Click **Allow**, or friends can't connect to you.
- **Mac:** allow **Microphone** and **Local Network** when asked (and **Camera** the first time you turn it on). When you first share your screen, allow **Screen & System Audio Recording** in System Settings and reopen the app.
- **Linux:** on Wayland desktops, screen sharing may open your desktop's own picker first.

## Use it

### Join a room

Open Ping Floyd, type your name, the **room password** and the **room name**, then click **Join**. Everyone who types the same room name and password is in the same room.

- **New room:** the first person to join a new room name sets its password. Pick a name strangers won't guess (like `floyd-garage-7731`), join it first, then send the name and password to your friends.
- Room names use letters, numbers and dashes. Chat history is kept on the room server.
- If the connection drops, the app reconnects by itself, and rejoins voice if you were in it.
- **Profile picture:** tap the circle under your name on the join screen (or your own circle at the bottom of the sidebar) and pick a picture. It's cropped to a square, saved on that device, and everyone in the room sees it in the people list and on your call tile. **Remove** goes back to your initial.
- **Your rooms:** rooms you've joined are listed on the join screen with their password (saved on that device only), so you type a password once and tap the room after that. Your name stays yours to change each time. **×** forgets a room on that device.

### Host on your own computer (no internet server)

For a LAN party, or if the room server is down: one person types a name and a password and clicks **Host a server on this computer**. The sidebar shows **Friends join with** and an address; friends type that address instead of a room name. Over the internet, everyone needs [Tailscale](https://tailscale.com/download) in the same tailnet (the address starts with `100.`). Keep the host's app open: the room closes when the host quits.

### In the room

- **Text:** pick `# general` or `# random` on the left and type at the bottom. Click **GIF** next to the message box to search for a GIF (powered by KLIPY) and tap one to send it; what you searched for shows under it. Pasted image links (any https link ending in .png, .jpg, .gif or .webp, plus Giphy page links) show as the picture; tap one to see it full size. Nothing is uploaded: each person's app loads the picture from the site it's on.
- **Admins (👑):** whoever creates a room is its admin; in a room you host, you are. Type **/** in the message box for the commands, suggested as you type: `/kick`, `/ban` (keeps their internet connection out), `/unban`, `/admin` and `/unadmin`, `/newchannel`, `/deletechannel`, `/password`. Or click someone in **Online** for Kick, Ban and Make admin, and **+** by Text channels for a new channel. Your app remembers you're the admin (per device): make a friend admin too, in case you switch computers. A room made before admins existed has none: the first person to type `/claim` becomes it. A room nobody joins for 90 days is deleted.
- **Files:** click the paperclip next to the message box, or drop a file anywhere on the window, to send a file (up to 1 GB): a demo, stems, a recording. Friends click **Download** and it comes straight from your app, so nothing is stored anywhere; keep Ping Floyd open (and stay in the room) until they have it. A picture also shows in the chat right away as a small preview, for everyone, later too (the newest 20 per channel). During a call, a file slows down as soon as it starts to delay the line, so it doesn't choke the voice (and speeds up while the line is clear).
- **Voice:** click **🔊 Lounge** to join. While you're in, a knock means someone joined and a door shutting means someone left (not while deafened). The call buttons are icons (hover for their names): **Mute** (mic), **Deafen** (headphones: mute and stop hearing others), **Share screen**, **Camera**, **Mixer** (sliders) and **Leave** (red phone). The number next to each person is the estimated one-way delay from them to you.
- **Who's talking, and your own mix:** everyone in the call is a tile (their camera when it's on) with a green ring while they talk: on a phone in the **Voice** tab, on a computer it fills the window while you're in voice: click **# general** for the chat and **Lounge** to get back to the call, like Discord. While someone shares their screen, it fills the call area and everyone else is a row of small tiles under it, like Discord. Tap someone's tile (or their name in the sidebar) to change how loud they are or **Mute for me**. That only changes what *you* hear and is remembered by name. A screen share's sound has its own volume slider and mute, bottom right on the share, apart from that person's voice. **Deafen** still silences everyone.
- **Share screen:** click **Share screen** and pick a whole screen or one app window. Then choose the resolution (720p, 1080p, 1440p or source), frame rate (15, 30 or 60) and **Motion** (games, video) or **Text** (code, documents). Click **Go live**. Anyone can click a shared screen to watch it full screen.
  - **Include computer sound** (on by default) sends what your computer is playing. On Windows, Ping Floyd's own sound (your friends' voices) is left out, so nobody hears themselves. On macOS 14.2+ it's everything, friends included, so turn it off unless you're sharing a game or video. Linux shares video only.
- **Camera:** click **Camera**, pick the camera and quality (480p, 720p or 1080p) under the preview, then **Turn on**. Click **Stop camera** to turn it off. With more than one camera, **Next camera** on your own tile switches without stopping. On a Mac, a nearby iPhone shows up as a camera (Continuity Camera). Your own picture is mirrored for you only; friends see it the right way round. Each camera is sent once per friend in the call, so on a slow upload pick 480p.
- **Zoom / text size:** use the **Zoom** menu next to your name (bottom left), or **Ctrl** `+` / `-` / `0` (**Cmd** on Mac). Your choice is remembered.
- **Stereo / music mode** (in the Mixer): sends stereo at studio quality (510 kbps) with echo cancellation and noise suppression off. Use headphones, or others will hear themselves.

### Mixer: mic, instrument, apps and DAW together

Click **Mixer** in the voice panel. Each strip has a fader and a meter. Click the label at the bottom of a strip to choose its device. **+ Add input** adds another device (for example mic + guitar interface). With one input, the device is sent directly with no added delay.

- **♪ Add app** (Windows 11) mixes one app's sound, such as Apple Music, Chrome or a game, into what friends hear. Nothing extra to install. Pick the app on the strip's label; the app has to be open. Only that app is sent, so friends never hear themselves back. Your mic and instrument are held back by the few milliseconds the app's sound takes to arrive, so if you play along to a song, friends hear you in time with it.
- **Listen** lets you hear that strip yourself, at its fader level. It isn't sent to anyone. Use headphones on a mic, or it will feed back. It runs through your computer's audio, so it's about 20–50 ms late: fine for checking your sound, too late to play along to. For playing, use your audio interface's direct monitoring.
- **Solo** lets you hear only the soloed strips, at full level even if muted or faded down, so you can check an input before bringing it up. Friends keep hearing the normal mix.
- **Mute** stops friends hearing that strip.
- **Send your DAW mix:** set your DAW's output to the virtual cable (VB-Cable or BlackHole), add that cable as a mixer input, and turn on **Stereo**.
- **Record friends in your DAW:** choose the virtual cable under **Play friends through** at the bottom of the mixer, and record that cable in your DAW.

### Guitar: the TONE3000 plug-in and effects (Windows and Mac)

**Add guitar** in the mixer runs your guitar through the free TONE3000 amp plug-in and any effects you add before or after it. You hear yourself a few milliseconds late on your interface's outputs, and friends hear the same sound. Setup on a Mac:

1. Install the TONE3000 plug-in (free): https://www.tone3000.com/plugin/download (the Mac `.pkg`). Optional free effects (VST3): [ChowDSP BYOD](https://github.com/Chowdhury-DSP/BYOD/releases) (pedals) and [Dragonfly Reverb](https://github.com/michaelwillis/dragonfly-reverb/releases).
2. Install Ping Floyd from the `.dmg` as above (the first launch needs *Open Anyway* or `xattr -cr`), and allow **Microphone**: the guitar engine opens your interface with it.
3. Plug in your interface (most need no driver on a Mac, a Quad Cortex included) and set it to **48 kHz** in *Audio MIDI Setup*.
4. In voice, open **Mixer** and click **Add guitar**. Pick your interface on the strip's label and your input channels, then **Open TONE3000** to pick your tone. Add effects with **+** before or after the amp, and turn on **Listen**. Use headphones on the interface.

On Windows it's the same: your interface's ASIO driver is best. A device without one (a laptop, USB or headset mic) works too, through Windows audio: exclusive mode when it can (other apps can't use the device meanwhile), else shared mode (a little more delay).

## Troubleshooting

- **"Could not reach the room server":** check your internet connection. Office, school and some VPN networks may block it.
- **"Could not reach <address>"** (hosting on your own computer): check that the host's app is open, both of you are connected in Tailscale, and the address is right. A host on Windows must have clicked **Allow** on the firewall prompt. If they didn't, open *Windows Security → Firewall & network protection → Allow an app through firewall* and tick Ping Floyd.
- **Voice doesn't connect, chat works:** Ping Floyd rebuilds a stuck connection automatically after 10 seconds. If it never connects, both of your networks block direct connections (some mobile hotspots, offices and providers do). The room server can relay calls through Cloudflare TURN once its owner turns that on (see `server/wrangler.toml`). When hosting on your own computer, check that everyone is in the same tailnet.
- **High delay (hosting with Tailscale):** run `tailscale ping <friend's 100.x IP>`. `via <ip>` means a direct connection (good). `via DERP` means Tailscale is relaying your traffic, which adds delay. Forwarding UDP port 41641 on one router usually fixes that.
- **Friends hear an echo of themselves:** someone isn't wearing headphones in Stereo mode, or a Mac user is sharing with **Include computer sound** on.
- **"Too many wrong passwords":** after 5 wrong tries, the room ignores that computer for a minute. Check the password and wait.
- **"♪ Add app" says the app isn't open:** start the app first, then pick it again on the strip's label.
- **No screens listed when sharing (Mac):** allow Screen Recording for Ping Floyd in *System Settings → Privacy & Security*, then reopen the app.

## Can we jam (play guitar together)?

Ping Floyd's voice is built for talking: about 30 ms of its own delay plus half your ping. Playing in time together needs roughly **under 25 ms one way in total**. For that, run a dedicated tool alongside Ping Floyd: **SonoBus** (free, peer to peer, Mac/Windows/Linux, works over Tailscale), JackTrip or Jamulus. You'll also need to live within a few hundred km of each other, use wired ethernet, and use an audio interface at a 64–128 sample buffer.

## Developing

You need [Node.js](https://nodejs.org) 22 or newer and git.

```sh
npm install
npm start        # run the app (start it twice to test both sides on one machine)
npm test         # host relay + SDP tests
npm run e2e      # two muted copies make a full call: chat, zoom, mixer, voice, stereo, screen share, camera
npm run e2e:web  # the web app in two headless Chrome tabs at phone size (needs Chrome and server/ npm install)
npm run dist     # installers for this system into dist/
```

The room server is in `server/` (a Cloudflare Worker with one Durable Object per room, speaking the same messages as `host.js`). `cd server && npm install`, then `npm test` (runs it locally), `npx wrangler deploy` (to ping.shittydev.com, needs `wrangler login` on the owner's Cloudflare account). Turn on TURN with `npx wrangler secret put TURN_KEY_ID` and `TURN_KEY_API_TOKEN` (a key from *Realtime → TURN Server*). The server's address is `SERVER` in `renderer/app.js`. Typing a full `ws://` address in the Room box connects there directly, for testing.

- `npm run dist` builds the installers for the system you run it on. macOS can also build the Windows and Linux ones.
- **Releasing:** `main` only takes pull requests. On a branch, run `npm version patch --no-git-tag-version` (or `minor`, `major`), commit `package.json` and `package-lock.json`, open a pull request and merge it. GitHub Actions (`.github/workflows/release.yml`) sees a version on `main` with no `v<version>` tag yet, builds the Windows, Mac and Linux installers, and publishes them as a release with that tag. Pushing a `v*` tag yourself also works. Other pushes to `main` don't build. *Actions → Release → Run workflow* with **none** only builds them; with patch/minor/major it would commit the new version to `main` itself, which the branch rules block, so it stops with an error (unless GitHub Actions is added as a bypass actor in *Settings → Rules*). Apps already installed pick up the release by themselves: the room server's `/update/<file>` redirects to that file of the latest release. The release also deploys the room server and the web app (`server/`, with `renderer/` as its static files) to Cloudflare, using the `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID` repo secrets. To try the web app locally: `cd server && npx wrangler dev`, then open http://localhost:8787.
- To test the Linux build in Docker and call it from this machine: run `scripts/linux-docker/start.sh` and then `node scripts/linux-docker/call.js` (needs Docker; on Windows run the `.sh` from Git Bash or WSL).
- On macOS, when running from a terminal, the *terminal app* needs Microphone, Screen Recording and System Audio Recording permissions.
- Context for continuing with Claude Code, on any machine, is in `.claude/CLAUDE.md` and `.claude/notes/history.md`.

## Limits

- **Group size:** everyone sends their own copy of their audio and video to each other person, so upload use grows with each viewer. Fine for 2–4 people.
- **Rooms need the room server** at ping.shittydev.com (Cloudflare's free plan). If it's down, host on your own computer.
- **Not code-signed:** installers show security warnings until they are signed.

## License

MIT (see `LICENSE`); the pf-host audio engine in `native-monitor/` is AGPL-3.0.
