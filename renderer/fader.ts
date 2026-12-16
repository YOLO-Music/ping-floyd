// The one fader (#772): every volume in the app, and the strip panel's and a clip's level controls, built here and styled
// by fader.css. A volume is in dB on one scale: −∞ (−60) at the bottom, 0 dB at unity, 0.5 dB steps, a double-click back
// to 0 dB, its value said by dbText (the pill and aria-valuetext). Its top is the place's headroom: +6 dB where the sound
// runs through a gain (the mixer, +18 there with a guitar; a jam track), 0 dB where <audio>.volume does (friends, a share,
// the soundboard, the backing track: no boost). Three fixed sizes, never its container's: strip (vertical, with its dB
// scale), row (with its value pill) and compact (the value in its tooltip). Alt/Option-drag moves it at a tenth of the speed.
// A page module like ui.js (app.js's el() from the global scope), and dual-format: test/fader.test.js tests the maths.

const FLOOR = -60; // dB: the bottom, silence
const toDb = (gain: number) => (gain <= 0.001 ? FLOOR : 20 * Math.log10(gain));
const fromDb = (db: number) => (db <= FLOOR ? 0 : 10 ** (db / 20));
const dbText = (db: number) => (db <= FLOOR ? '−∞' : `${db > 0 ? '+' : db < 0 ? '−' : ''}${Math.abs(db).toFixed(1)} dB`);
// a gain (0…) as a volume fader shows it: dB on its 0.5 dB steps, up to max
const gainDb = (gain: number, max = 0) => Math.min(max, Math.max(FLOOR, Math.round(toDb(gain) * 2) / 2));
// Alt-drag: the value px along the fader (up or right is more) from the value at the press, at a tenth of the speed
const fineValue = (start: number, px: number, len: number, min: number, max: number, step: number) => Math.min(max, Math.max(min, Math.round((start + ((px / len) * (max - min)) / 10) / step) * step));
// the dB numbers beside a strip fader (decorative: aria-valuetext is the value), from top down to −∞
const dbScale = (dbs: number[]) =>
  el(
    'div',
    { className: 'fader-scale', ariaHidden: 'true' },
    ...[...new Set(dbs)].map((d) => {
      const s = el('span', { textContent: d <= FLOOR ? '−∞' : `${d > 0 ? '+' : d < 0 ? '−' : ''}${Math.abs(d)}`, className: d ? '' : 'zero' });
      s.dataset.db = d;
      s.style.setProperty('--db', d);
      return s;
    })
  );

// A fader. kind: 'strip', 'row' or 'compact'; label: its aria-label; value, min, max, step; reset: a double-click's value
// (null: none); text(v): its value said; oninput(v) as it moves, onchange(v) once let go. Returns { node, input, pill,
// set }: node goes on the page (a strip's slot with its scale, a row's fader and pill, a compact's fader), pill is a
// strip's dB readout for its caller to place, set(v) shows a value from elsewhere (no events).
function uiFader({
  kind = 'row',
  label,
  value = 0,
  min = FLOOR,
  max = 0,
  step = 0.5,
  reset = 0,
  text = dbText,
  disabled = false,
  oninput = null,
  onchange = null
}: {
  kind?: 'strip' | 'row' | 'compact';
  label: string;
  value?: number;
  min?: number;
  max?: number;
  step?: number;
  reset?: number | null;
  text?: (v: number) => string;
  disabled?: boolean;
  oninput?: ((db: number) => void) | null;
  onchange?: ((db: number) => void) | null;
}) {
  const r = el('input', { type: 'range', className: `ui-fader fader-${kind}`, min, max, step, value, disabled, ariaLabel: label });
  const pill = el('output', { className: kind === 'strip' ? 'db' : 'ui-fader-pill', ariaHidden: 'true' });
  const paint = () => {
    const v = +r.value;
    pill.value = r.ariaValueText = text(v);
    r.title = `${label}: ${text(v)}`; // a compact one's only value
    r.style.setProperty('--fill', `${((v - min) / (max - min)) * 100}%`);
  };
  r.oninput = () => {
    paint();
    oninput?.(+r.value);
  };
  r.onchange = () => onchange?.(+r.value);
  if (reset !== null)
    r.ondblclick = () => {
      if (r.disabled) return;
      r.value = String(reset);
      r.oninput();
      r.onchange();
    };
  r.onpointerdown = (e: PointerEvent) => {
    if (!e.altKey || r.disabled || e.button) return;
    e.preventDefault(); // not the browser's own drag
    r.focus();
    r.setPointerCapture(e.pointerId);
    const box = r.getBoundingClientRect(),
      up = kind === 'strip',
      at = up ? e.clientY : e.clientX,
      from = +r.value;
    r.onpointermove = (m: PointerEvent) => {
      const v = fineValue(from, up ? at - m.clientY : m.clientX - at, up ? box.height : box.width, min, max, step);
      if (v === +r.value) return;
      r.value = String(v);
      r.oninput();
    };
    r.onpointerup = r.onpointercancel = () => {
      r.onpointermove = r.onpointerup = r.onpointercancel = null;
      r.onchange();
    };
  };
  paint();
  let node = r;
  if (kind === 'row') node = el('span', { className: 'fader-box' }, r, pill);
  if (kind === 'strip') {
    node = el('div', { className: 'fader-slot' }, r, dbScale([max, 6, 0, -6, -12, -24, -36, FLOOR].filter((d) => d <= max)));
    node.style.setProperty('--max', max); // the ticks and the numbers (fader.css)
  }
  const set = (v: number) => {
    r.value = String(v);
    paint();
  };
  return { node, input: r, pill, set };
}

export { uiFader, dbScale, dbText, toDb, fromDb, gainDb, fineValue, FLOOR };
