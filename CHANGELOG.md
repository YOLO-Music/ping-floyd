# Changelog

What changed in each release, in plain words. The release workflow posts a version's section as its GitHub release
notes. Work in progress collects under **Unreleased**; the release PR renames it to the new version.

## Unreleased

### New
- **Opens straight into your last room.** The join screen shows only the first time, or when a room can't be joined
  (wrong password, banned). Add rooms with the **+** on the left rail; leave a room with the new **Leave this room** button (the door icon) next to the
  room's name, and forget one by right-clicking it in the rail (or Shift+F10).
- **Recording in the jam room mutes you in voice** until the take is done, so friends don't hear the take while you
  record. If you unmute yourself during the take, that sticks.

### Better
- **The mixer is much lighter on your computer:** its meters cost about a quarter less CPU (and run at 30 frames a
  second), so the app stays responsive with the mixer open.
- **Guitar audio is cleaner when it's loud:** hot guitar mixes are no longer hard-clipped before the mixer's soft
  limiter, so friends hear a smoother peak instead of distortion.
- **No more slow dropouts:** the guitar and app audio now stay in step with your sound card's clock, which removes a
  small dropout or skip that could happen every few minutes.
- **Mute on a mixer input now only mutes it for friends:** you still see its meter and can hear it with Listen.

### For developers
- `npm run perf` measures startup, memory, CPU and UI-thread time at rest, in a room, in a call and with the mixer open.
