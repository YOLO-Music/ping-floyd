// The in-game overlay (#710, desktop): its setting in User settings > Voice and audio, and its feed: who's in our voice
// channel, who's talking and your Mute and Deafen, sent to main (desktop/overlay.ts) for the overlay's own window
// (overlay.html). voice.ts calls feedOverlay on each render and speaking flip; only a change is sent. Per device, never
// synced (localStorage.overlay `on`, overlayCorner).
import { $, desktop, state } from './app.js';
import { colorOf } from './people.js';
import { uiRow, uiSegments, uiToggle } from './ui.js';

type Person = { id: number; name: string; muted?: boolean; deafened?: boolean };
const CORNERS: [string, string][] = [
  ['top-left', 'Top left'],
  ['top-right', 'Top right'],
  ['bottom-left', 'Bottom left'],
  ['bottom-right', 'Bottom right']
];
const overlayOn = () => desktop && localStorage.overlay === 'on';
let people: Person[] = [];
let sent = '';

// list: renderVoice's people in our channel (none: the last list, for a speaking flip or a setting)
function feedOverlay(list: Person[] = people) {
  people = list;
  const me = { muted: state.muted || state.deafened, deafened: state.deafened };
  const s =
    overlayOn() && state.inVoice
      ? {
          on: true,
          corner: localStorage.overlayCorner ?? 'top-left',
          ...me,
          people: list.map((m) => {
            const mic = m.id === state.me ? me : m;
            return { id: m.id, name: m.name, pic: state.pics.get(m.id) ?? null, color: colorOf(m.name), speaking: state.speaking.has(m.id), mic: mic.deafened ? 'deaf' : mic.muted ? 'muted' : '' };
          })
        }
      : { on: false };
  const j = JSON.stringify(s);
  if (j === sent) return;
  sent = j;
  window.pingFloyd?.overlay?.(s);
}

if (desktop) {
  const on = uiToggle({
    checked: overlayOn(),
    onchange: () => {
      if (on.checked) localStorage.overlay = 'on';
      else delete localStorage.overlay;
      feedOverlay();
    }
  });
  const corner = uiSegments(
    {
      ariaLabel: 'Overlay corner',
      onchange: () => {
        localStorage.overlayCorner = corner.value;
        feedOverlay();
      }
    },
    CORNERS,
    localStorage.overlayCorner ?? 'top-left'
  );
  $('us-overlay').append(
    uiRow(
      'In-game overlay',
      "Who's talking, on top of your game while you're in voice",
      on,
      'Works over windowed and borderless games, not exclusive full screen. Press the Overlay controls hotkey (Keyboard shortcuts; Ctrl/⌘ + Shift + O at first) to click Mute or Deafen on it, then press it again or click your game.'
    ),
    uiRow('Overlay corner', '', corner)
  );
}

export { feedOverlay, overlayOn };
