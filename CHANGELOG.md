# Changelog

What changed in each release, in plain words. The release workflow posts a version's section as its GitHub release
notes. Each pull request adds its notes as a file in `changes/`; a release gathers them (and anything under
**Unreleased**) into the new version's section here.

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
