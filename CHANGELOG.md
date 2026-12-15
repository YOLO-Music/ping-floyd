# Changelog

What changed in each release, in plain words. The release workflow posts a version's section as its GitHub release
notes. Each pull request adds its notes as a file in `changes/`; a release gathers them (and anything under
**Unreleased**) into the new version's section here.

## 0.3.0 (2026-12-15)

### New
- Optional sign-in with a username and password, so your settings follow you between computers. Guests work as before.
- You get a recovery code when you sign up. Keep it: it lets you set a new password if you forget yours.
- Your saved room passwords and admin keys are encrypted, so only your own computers can read them.
- Audio quality: Max (the default), High or Data saver. Set it on the mixer's To call strip or in User settings. With Max, your voice goes out at the same top quality as your music.
- If friends are losing parts of your audio, a hint suggests High or Data saver.
- Adding a DAW strip checks that your DAW's sound is coming in: press play and it says when it hears it.
- Steps for your DAW: the app finds the DAW you have open and shows where to pick its output.
- An interface's Loopback input is picked as the DAW source for you, so no virtual cable is needed.
- Sign in with Discord: one click, no new password to remember. You can also link Discord to an account you already have.
- Already use Ping Floyd as a guest? A small card after you join says sign-in is here; Not now hides it for good.
- Signing in keeps your rooms, room passwords and admin keys, and signing out never takes away an admin key your account doesn't have.
- Every mixer strip has a Trim to turn a quiet or loud input up or down. Its meter turns amber when the input runs hot.
- A strip warns you when your interface is clipping, so you know to turn its gain knob down.
- Auto level (on by default for talking) can be turned off for each mic.
- Every jam song has its own chat: press Chat in the song to talk about it.
- Markers on a song's ruler: double-click the strip under the bar numbers (or press M) to add one, drag it, name it, and click it to jump there.
- Share a spot of a song in chat: the link opens the song at that bar for everyone.
- Jam room: + Track can make an instrument track (Keys, Bass, Pad or Drums). Drop or import a MIDI file to bring in its parts, and drag a MIDI region out as a .mid.
- Jam room: instrument tracks play. When you change one, your desktop app turns its MIDI into audio a moment later ("Bouncing…" on the track) and everyone hears it, the web app too. A region's menu has Bounce now.
- Songs have notes for lyrics, chords and structure (in the gear menu).
- Duplicate song makes a copy, so you can try an idea without wrecking the original.
- An armed track shows a little input meter, so you can see your mic or guitar is coming in before a take.
- Export can raise the song to just under the loudest it can go (normalize).
- Every jam song has its own voice channel: open the song and press Join jam voice to talk and play with whoever is working on it.
- In a jam voice, Play starts the song for everyone, friends who join later hear it from where it is, and your takes are heard live.
- A new message sound, "Uh-oh", and you can pick the classic one or your own sound file in Settings › Notifications.
- Click a friend's tile or their name in the voice list to turn their voice and their instrument up or down, just for you. Each has its own mute and a live level.
- The mixer has a My ears side: every friend in your call with their Voice and Instrument faders, your Output, Instr. off and Deafen.
- Notification settings like Discord: turn pop-ups, the badge, taskbar flashing and each sound on or off, set a room's default, and mute a room or channel for a while.
- A song's chat now notifies for every message unless you change it: User settings > Notifications > Song chats (or the bell in the song's chat).
- Low latency strips have built-in effects: Reverb, Delay, EQ and Compressor, at the top of the + list. No plug-ins to install.
- Click an effect's name to set it with sliders; your settings are saved with the strip.
- Scenes: save your whole mixer (every input, its settings and effects) under a name and load it back in one click, from the Scenes button on the mixer.
- Strip presets: save one input's settings and effects, then load them onto any other input from its settings.
- Signed in, your scenes and presets follow you to your other computers; plug-in settings stay on the computer that saved them.
- Protect (on the To call strip, on by default) turns loud peaks down before friends hear them, so a loud guitar or a shout doesn't distort. It adds no delay.
- Put the mixer's strips in any order: drag one by its grip (or press the arrow keys on it). Nothing you or friends hear changes.
- Put a jam song's tracks in any order: drag a track by its grip, or use its Move up / Move down. Everyone sees the new order.
- A Song strip in the mixer holds the backing track and the open jam song. They play for you even with every Hear off.
- Plays for: Just me, Into the call or Everyone. It starts on Just me, so a private song never goes out by itself.
- A pan dial on every mixer strip: put your guitar a little left and your voice in the middle, for friends and in your own ears.
- Vocal: sing into a mic on another input device (Other input) while a Low latency interface carries your instrument. Your voice goes to friends as voice, so Instr. off never mutes your singing.
- Jam takes record that mic together with the interface's inputs.

### Better
- Opening a busy channel is faster.
- Your audio now goes out at exactly the quality you picked, the whole call. On a weak upload it may break up instead of getting duller: pick High or Data saver there.
- The mixer reads like a DAW: dB numbers on every fader's scale and a peak number above each meter (click it to reset).
- The mixer uses less CPU on 120 Hz screens (MacBook Pro).
- The mixer uses plainer words: To call (what friends get from you), Hear (what you hear), Output (where you hear friends) and Instrument (instead of Guitar).
- Turning off Hear on your guitar no longer silences the backing track, the jam song or the click.
- One metronome: Click for everyone waits while a song plays for everyone, and in a jam voice it follows the song's tempo.
- Pan is a dial on each jam track, like in a DAW: drag up or down, or double-click to centre.
- Smaller downloads: the installers leave out languages and files the app never uses, and pack the rest tighter.
- Cleaner look: no overlapping buttons in the jam bar, mixer strips that fit at small window sizes, and tidier dialogs.

### Fixed
- Your instrument track no longer sends anything when there is nothing to send, which frees up your upload.
- If another app changes your audio interface's sample rate, or its driver restarts and can't reopen it, Ping Floyd now stops it and tells you, so you can pick it again instead of sending friends broken sound.
- A noise gate threshold you move while the mixer is updating is no longer lost.
- Install free effects no longer hangs when the download stalls.
- A take you armed but never recorded no longer comes back as a recovered take, and a working effect is no longer sometimes left out of the effects list after a scan.
- Hosting on your computer: chat written just as you quit is no longer lost, and friends whose connection dropped leave the room instead of staying listed.
- Reacting to or editing an older message no longer shows it under the wrong name.
- A file dropped on a song no longer lands in a different song if you switch songs while it loads.
- A friend whose download never starts can no longer block others from downloading your files.
- Only a room's admins can make someone an admin.
- A second input (like a vocal mic on another device) no longer slowly slips out of time with your interface over a long session.
- The song's Record button is back in its top bar (the "Just me" picker had stretched over it).
- After recording a take, the song played nothing until the app restarted.
- Recording in a song you hadn't played yet started from the wrong place instead of where you clicked.
- If the song's sound output stops while playing, the song now says so (press Stop, then Play).
- On a Mac, ⌘R no longer reloads the app and drops you from the call, and the menu's own zoom can't fight the app's zoom anymore.
- On a Mac, a hotkey macOS already uses (like ⌘Space for Spotlight or ⌘⇧3 for screenshots) now says so in Keyboard shortcuts instead of silently never working.
- On a Mac, sharing with computer sound says how to allow it when macOS blocks it.
- Shared computer sound (music, a game) no longer goes through the voice filters.
- macOS no longer asks for the microphone again after every update (after one last time).
- On a Mac, clicking the menu bar icon only opens its menu: Ping Floyd's window no longer pops up from the tray at the same time.
- Friends now hear your stereo as stereo. Before, everyone heard it in mono, so music mode, a DAW or a guitar lost its left and right.
- A free-effects download that stops partway no longer leaves a leftover folder next to your plug-ins.
- A recording upload to a room you host that stops at once no longer leaves a stray file on your disk.
- The mixer's own window shows your strips and Add input first.
- Song track names show in full (M, S and R moved beside the volume), and who made a track is a small note after its name instead of a line of its own.

## 0.2.41 (2026-12-14)

- New: right-click in a text box gives Cut, Copy, Paste and Select all, and fixes for a misspelled word (or Add to dictionary).

### New
- **Server updates no longer drop calls:** when the room server restarts or your connection blips, the app reconnects in place ("Reconnecting…") and your call, mixer and open windows keep going. Everyone needs this version for it to work fully.
- **Track locks in the jam room:** several people can record at once now, each on their own tracks. Only the tracks being recorded are locked, not the whole song.
- **Pick what each track records:** a track's R menu lets you choose which of your inputs records onto it ("Record Input 2 here"), so two inputs can record onto the tracks you want in one take.
- **Record from any input:** inputs that aren't Low latency can record in the jam room too, with a warning that their timing is looser.

### Better
- **A cleaner mixer:** each input's settings (noise suppression, gate, buffer, how late you hear yourself) open from small slots on its own strip, like Logic's channel strip. The faders grow with the window, and the mixer window can be resized.
- **A new call layout on computers:** the call buttons sit in a dock under the video tiles, like Discord. In chat view, Mute and Deafen sit next to your name.
- **User settings** (the gear by your name) gathers your profile, notifications, keybinds, audio and zoom in one place.
- **Profile cards:** tapping a friend opens a card with their picture, about me, volume and Message.
- **Dialogs look and work alike everywhere,** each with an × in the corner.
- **The join screen** lists your rooms with their icons; your picture sits beside your name.
- **Chat:** files show as cards with a Download button, a picture that can't load shows a placeholder, and on phones a long press opens a message's tools.
- **The jam room's controls fit on one row,** like Logic, and the song fills its window at any size.
- **Icons instead of emoji** across the sidebar and call controls, and slim scrollbars (the Mac's own on a Mac).

### Fixed
- Closing the mixer's window and quickly opening it again could leave it closed.
- With a long channel list or a high zoom, your own row (Mute, Deafen, settings) could slide off the bottom of the window; the lists scroll now.
- The red dot on the jam room's Record button sits in the middle again.

## 0.2.40 (2026-12-14)

### New
- **Close goes to the tray**, like Discord: the X keeps Ping Floyd running (calls too) with an icon in the tray (the menu bar on a Mac) to open it, mute, deafen or quit. You can make X quit instead from the tray menu. If an update is waiting and you are not in voice, X installs it.
- **Opens straight into your last room.** The join screen shows only the first time, or when a room can't be joined
  (wrong password, banned). Add rooms with the **+** on the left rail; leave a room with the new **Leave this room** button (the door icon) next to the
  room's name, and forget one by right-clicking it in the rail (or Shift+F10).
- **The mixer opens in its own window** on desktop: drag it anywhere, even to another screen. It remembers where you left it, and it opens from the footer even when you're not in voice.
- **Add input asks what it's for:** Voice, Instrument (Low latency), Vocal, or **DAW / Music**. DAW finds a virtual cable (VB-Cable, Voicemeeter, BlackHole, Loopback) and sets everything up, with a short guide if you don't have one yet.
- **Notifications like Discord:** an unread badge on the taskbar or Dock and the tray icon, a flash when someone mentions you, a soft message sound, per-channel bells (All, Mentions only, Nothing), **Do Not Disturb**, and **Start with the computer** (in the tray menu).
- **Keyboard shortcuts:** Ctrl/⌘ + K jumps to any channel, DM, voice channel, song or room; Alt + ↑/↓ moves between channels; Ctrl/⌘ + / lists them all. Optional **global Mute and Deafen hotkeys** (off until you pick keys), **push-to-talk** while the app is focused, and a **MIDI pedal** for Mute, push-to-talk, and the jam room's Play and Record.
- **Riffs in chat:** record up to 60 seconds of what friends hear (your whole mix) and post it to a channel. Riffs and shared audio files play right in the chat with a waveform.
- **Playing together:** a **click for everyone** in your voice channel, in time on every computer (it never goes into the call), and **Play for everyone** starts a jam song on everyone's app at the same moment.
- **Clip that:** turn on the clip buffer in a call and it keeps the last few minutes (everyone sees a "clip buffer on" badge while it's on). Press **Clip that** to save the moment as a jam song with a track per person, or as a riff.

#### The jam room
- **A new look**, like a small DAW: a control bar with an LCD, a ruler with a yellow cycle brace, track colors, regions with waveforms, zoom (Ctrl/⌘ + wheel or pinch) and selection.
- **Editing:** trim a region's edges, fade in and out, set its gain, split at the playhead (S), join parts, and undo/redo everything (Ctrl/⌘ + Z).
- **Takes like Logic:** recording a loop keeps every pass in a **take folder**; swipe across a take to comp the best parts together, or pick a whole take. Recording over a take adds the new passes to its folder.
- **Punch in and out:** set a punch range and Record plays a bar first, records exactly that range, and stops by itself.
- **Record any input:** any mic, DAW cable or app strip can record now, not only Low latency strips. A take of several inputs lands on a track each, all in time.
- **Export:** the song or the cycle range as WAV 24, WAV 16, MP3 320 or MP3 192, as one mix or a stem per track.
- **Drag and drop:** drop audio files onto a track (or below the tracks for a new one), and drag a region out to your desktop or your DAW.
- **The song can pop out** into its own window, like the mixer.
- **Recording mutes you in voice** until the take is done, so friends don't hear the take while you record. If you unmute yourself during the take, that sticks.

### Better
- **Guitars on their own track:** friends' guitars (and the backing track or jam song) now arrive separately from their voice, so you can set a **guitar volume** per friend or **Mute friends' guitars** and still hear them talk.
- **Changing the mixer is quicker:** adding or removing an input opens only that input; the others keep running without a gap for friends.
- **A new mixer look:** flat cards, slim meters, modern faders and lamps; the jam room's buttons match it.
- **A fresher chat:** a cleaner message box, date and "New" lines, a jump-to-latest button and smoother motion.
- **Guitar and app sound no longer stutter when the app is busy:** they now go straight to the audio engine instead of waiting on the screen, so a slow moment in the app can't cause dropouts for friends.
- **The mixer is much lighter on your computer:** in a call with the mixer open the app now uses less than half the CPU it did (13.6% of one core, was 31.6%), and its meters run at 30 frames a second.
- **Guitar audio is cleaner when it's loud:** hot guitar mixes are no longer hard-clipped before the mixer's soft
  limiter, so friends hear a smoother peak instead of distortion.
- **No more slow dropouts:** the guitar and app audio now stay in step with your sound card's clock, which removes a
  small dropout or skip that could happen every few minutes.
- **Mute on a mixer input now only mutes it for friends:** you still see its meter and can hear it with Listen.
- **The backing track and jam song have their own Send**, so you can keep them private while your guitar goes to the call (or the other way round).
- **Takes are safer:** a quick run of takes waits for the room's upload limit instead of failing, and a take file Windows briefly holds is retried instead of lost.

- **Your half-typed message survives a reload** (and an update of the web app), and a "Slow down" keeps your text in the box.
- **Switching or leaving a room while recording asks first,** and warns about an unsent riff or clip.
- **Takes of a deleted song** are no longer stuck: save them to a file or discard them.
- **A plug-in that crashes the guitar engine** is taken out after it does it twice in a row, instead of the engine restarting until it gives up; if the engine can't start at all (antivirus), the app says so.

### Fixed
- A room whose only admin stepped down could end up with an admin nobody holds; claiming it works again.
- A downloaded file always keeps the name shown in chat, and a file dropped while a dialog is open is no longer posted.
- Busy rooms with lots of pictures keep them all when you join; very large rooms still join.
- Hosted rooms (Host a room) save chat without stalling call audio, and limit floods like the online rooms do.
- The web app can no longer be shown inside another site.

### For developers
- `npm run perf` measures startup, memory, CPU and UI-thread time at rest, in a room, in a call and with the mixer open.
- CI runs on every pull request; the renderer is split into feature scripts (the mixer and the guitar engine UI now have their own files), and main.js into native-host.js and jam-files.js; audio worklets get the build stamp on the web; test copies host on loopback only (no firewall prompts).
