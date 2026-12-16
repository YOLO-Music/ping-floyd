// The in-game overlay's page (#710; desktop/overlay.ts opens it, renderer/overlay-feed.ts feeds it): who's in the call
// with a ring while they talk, and your Mute and Deafen. Live (the hotkey): the buttons take clicks, Escape or Back to
// game gives them back. Names and pictures are friends' input: textContent and data: URLs only (the CSP allows no other).
type Person = { id: number; name: string; pic: string | null; color: string; speaking: boolean; mic: '' | 'muted' | 'deaf' };
type State = { on: boolean; corner?: string; muted?: boolean; deafened?: boolean; people?: Person[]; live?: boolean };
type Row = { li: HTMLLIElement; av: HTMLSpanElement; name: HTMLSpanElement; mic: SVGSVGElement; pic?: string | null };
const api = (window as unknown as { pfOverlay?: { onState: (cb: (s: State) => void) => void; press: (what: 'mute' | 'deafen' | 'done') => void } }).pfOverlay;

const $ = (id: string) => document.getElementById(id)!;
const SVG = 'http://www.w3.org/2000/svg';
function icon(svg: SVGSVGElement, name: string) {
  const use = svg.firstElementChild ?? svg.appendChild(document.createElementNS(SVG, 'use'));
  use.setAttribute('href', `#i-${name}`);
}
const rows = new Map<number, Row>();

function row(p: Person): Row {
  const li = document.createElement('li'),
    av = document.createElement('span'),
    name = document.createElement('span'),
    mic = document.createElementNS(SVG, 'svg');
  li.className = 'ov-person';
  av.className = 'ov-av';
  name.className = 'ov-name';
  mic.setAttribute('class', 'ov-ic ov-mic');
  mic.setAttribute('aria-hidden', 'true');
  li.append(av, name, mic);
  return { li, av, name, mic };
}

function render(s: State) {
  document.body.dataset.corner = s.corner ?? 'top-left';
  document.body.classList.toggle('live', !!s.live);
  const list = s.people ?? [];
  for (const id of rows.keys()) if (!list.some((p) => p.id === id)) rows.delete(id);
  $('ov-people').replaceChildren(
    ...list.map((p) => {
      const r = rows.get(p.id) ?? rows.set(p.id, row(p)).get(p.id)!;
      r.name.textContent = p.name;
      if (r.pic !== p.pic || !r.av.firstChild) {
        r.pic = p.pic;
        r.av.replaceChildren(p.pic?.startsWith('data:image/') ? Object.assign(document.createElement('img'), { src: p.pic, alt: '' }) : ([...p.name.trim()][0] ?? '?').toUpperCase());
      }
      r.av.style.setProperty('--color', p.color);
      r.li.classList.toggle('speaking', p.speaking);
      r.li.setAttribute('aria-label', `${p.name}${p.speaking ? ', talking' : ''}${p.mic === 'deaf' ? ', deafened' : p.mic === 'muted' ? ', muted' : ''}`);
      r.mic.toggleAttribute('hidden', !p.mic);
      if (p.mic) icon(r.mic, p.mic === 'deaf' ? 'headphone-off' : 'mic-off');
      return r.li;
    })
  );
  for (const [id, on, onIcon, offIcon] of [
    ['ov-mute', !!s.muted, 'mic-off', 'mic'],
    ['ov-deafen', !!s.deafened, 'headphone-off', 'headphones']
  ] as const) {
    const b = $(id) as HTMLButtonElement;
    b.setAttribute('aria-pressed', String(on));
    b.disabled = !s.live;
    icon(b.querySelector('svg')!, on ? onIcon : offIcon);
  }
}

api?.onState(render);
$('ov-mute').onclick = () => api?.press('mute');
$('ov-deafen').onclick = () => api?.press('deafen');
$('ov-done').onclick = () => api?.press('done');
document.addEventListener('keydown', (e) => e.key === 'Escape' && api?.press('done'));

export {}; // a module (its names aren't the page's globals)
