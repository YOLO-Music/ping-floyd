// The settings window's list (today's renderer/settings-nav.ts, with the desktop's names and order,
// apps/desktop/src/settings_nav.rs): User and Room settings in one window, and a search that names the section.
export const GROUPS = [
  { name: 'User settings', items: [['profile', 'Profile'], ['account', 'Account']] },
  { name: 'App settings', items: [['notifications', 'Notifications'], ['sounds', 'Sounds'], ['voice', 'Voice and audio'], ['appearance', 'Appearance'], ['app', 'App']] },
  { name: 'Room settings', admin: true, items: [['room', 'Name and picture'], ['channels', 'Channels'], ['emoji', 'Emoji and stickers'], ['effects', 'Magic words'], ['drive', 'Jam storage'], ['people', 'Admins and bans'], ['access', 'Access'], ['danger', 'Danger zone']] }
];
export const ROOM = new Set(GROUPS[2].items.map(([k]) => k));
export const labelOf = (key) => GROUPS.flatMap((g) => g.items).find(([k]) => k === key)?.[1] ?? '';

// [section, control, other words for it]
const ENTRIES = [
  ['profile', 'Profile picture', 'avatar photo'], ['profile', 'Name', 'rename'], ['profile', 'Status', 'online idle do not disturb invisible custom'],
  ['profile', 'Name colour', 'color'], ['profile', 'Name font', 'serif mono rounded hand narrow'], ['profile', 'About me', 'profile bio'],
  ['account', 'Sign in', 'account sign out discord guest'],
  ['appearance', 'Theme', 'dark light slate midnight aubergine blurple high contrast follow system colour'], ['appearance', 'Accent colour', 'color swatch buttons links focus'],
  ['notifications', 'Notification settings', 'bell mute alerts do not disturb direct messages'],
  ['sounds', 'Sounds', 'message ping join leave knock door mute deafen blips soundboard friends'],
  ['voice', 'Microphone', 'input device audio'], ['voice', 'Speakers', 'output device audio'], ['voice', 'Audio quality', 'bitrate data saver max everything'], ['app', 'Version', "update release what's new licenses"],
  ['room', 'Room name', 'rename display title address'], ['room', 'Room picture', 'icon image logo avatar rail'],
  ['channels', 'Text channels', 'add delete topic'], ['channels', 'Voice channels', 'add delete'], ['channels', 'Babytalk', 'baby talk'],
  ['emoji', 'Add room emoji', 'picture png gif custom name'], ['effects', 'Magic words', 'animation sound word phrase custom built in'],
  ['drive', 'Google Drive', 'link unlink jam audio takes kept files storage account'], ['people', 'Admins', 'make admin remove'], ['people', 'Kick', 'remove someone'], ['people', 'Ban and unban', 'banned address'],
  ['access', 'Room password', 'change remove confirm invite only'], ['access', 'Anyone can join without a password', 'open room public'], ['access', 'People with access', 'revoke grants remove'], ['access', 'Who can invite', 'members admins'],
  ['danger', 'Delete room', 'remove forever'], ['danger', 'Leave room', 'go']
];
/** Each word of `q` in the control, its words or its section's name; Room settings' only for an admin. */
export function search(q, admin) {
  const words = q.toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return [];
  return ENTRIES.filter(([s, control, more]) => (admin || !ROOM.has(s)) && words.every((w) => `${control} ${more} ${labelOf(s)}`.toLowerCase().includes(w))).map(([section, control]) => ({ section, control }));
}
