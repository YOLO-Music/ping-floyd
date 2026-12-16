// Pictures in chat: link previews (a card under a YouTube, Spotify, SoundCloud or Bandcamp link), a .gif link's lookup,
// the picture viewer, and the GIF picker. A page module (load-time code uses only earlier files).
import './chat-format.js';
import { $, el, searchBox, send, state } from './app.js';
import { PREVIEW_HOST } from './pics.js';
// a picture in a message (pics.js imageOf; a sent one's src is its data: URL); ask: looked up on the room server (askGif)
type Pic = { link: string; src: string | null; gif: boolean; video?: boolean; ask?: boolean; q?: string; host: string; w: number; h: number };
type Answer = { url?: string; preview?: any; error?: string }; // the room server's {t:'preview'}
type Show = (got: Answer) => void;
// ---------- images and GIFs in chat: which links are pictures (pics.js imagesIn) ----------

// ---------- link previews ----------
// The first YouTube, Spotify, SoundCloud or Bandcamp link in a message gets a card under it, like Discord's embed. The
// room server fetches it (worker.js previewTarget: the exact URL shapes), so friends' addresses never reach those
// sites; the thumbnail loads from the provider's image host like any chat picture. No player or iframe (the CSP and
// the no-navigation rule): the card is a link, so the desktop app opens it in the browser (main.js shell.openExternal).
// Asked once a message scrolls into view, once per link per session.
const PREVIEW_LOOK: Record<string, [string, string]> = { youtube: ['YouTube', '#ff0000'], spotify: ['Spotify', '#1db954'], soundcloud: ['SoundCloud', '#ff5500'], bandcamp: ['Bandcamp', '#1da0c3'] };
// shortcut: an answer lost to a dropped socket leaves its link waiting until a reload; re-ask on welcome if that shows up
const previews = new Map<string, Answer | Show[]>(); // link -> the server's answer, or the cards waiting for it
const previewAsks = new WeakMap<Element, (() => void)[]>(); // a message -> its asks (its card's, its GIF links') once it is in view
const previewSeen = new IntersectionObserver((seen) =>
  seen.forEach(({ isIntersecting, target }) => {
    if (isIntersecting) {
      previewSeen.unobserve(target);
      previewAsks.get(target)?.forEach((ask) => ask());
      previewAsks.delete(target);
    }
  })
);
const hostOf = (link: string) => {
  try {
    return new URL(link).hostname;
  } catch {
    return '';
  }
};
function linkPreview(li: HTMLElement, text: string, grew: () => void) {
  const link = (text.match(/https:\/\/\S+/g) ?? []).map((l) => l.replace(/[)\]}>.,!?;:'"]+$/, '')).find((l) => l.length <= 500 && PREVIEW_HOST.test(hostOf(l)));
  if (!link) return;
  const card = el('a', { className: 'embed', href: link, target: '_blank', rel: 'noopener noreferrer', hidden: true });
  li.append(card);
  const show = (got: Answer) => fillPreview(card, got.preview, grew);
  const got = previews.get(link);
  if (got && !Array.isArray(got)) return show(got);
  askPreview(li, link, show);
}
// show(answer) once target scrolls into view: the session's answer, or the room server's ({error} when it can't be asked)
function askPreview(target: Element, link: string, show: Show) {
  const ask = () => {
    const now = previews.get(link);
    if (Array.isArray(now)) now.push(show);
    else if (now) show(now);
    else if (send({ t: 'preview', url: link })) previews.set(link, [show]);
    else show({ error: 'offline' });
  };
  previewAsks.set(target, [...(previewAsks.get(target) ?? []), ask]); // a message's card and its GIF links
  previewSeen.observe(target);
}
// A link the room server looks at for a GIF (#709, pics.js gifLookup): a shimmer in its place until it answers with the
// GIF or GIF-style clip, put() then; else gone() (desktop/host.ts has no previews: links stay links)
function askGif(li: HTMLElement, fig: HTMLElement, pic: Pic, put: () => void, gone: () => void) {
  pic.ask = true; // asked once: a found GIF that fails to load is a placeholder
  fig.classList.add('loading');
  askPreview(li, pic.link, ({ preview: p }) => {
    fig.classList.remove('loading');
    if (p?.provider !== 'gif' || !/^https:\/\//.test(p.thumb)) return gone();
    Object.assign(pic, { src: p.thumb, video: !!p.video, gif: true, w: p.w > 0 && p.h > 0 ? p.w : 0, h: p.w > 0 && p.h > 0 ? p.h : 0 });
    fig.classList.add('gif');
    put();
  });
}
// app.js: the server's answer, {preview} or {error}: a card stays hidden (a GIF link stays a link). After an error that
// isn't the server's cached no (preview: null), a later drawing of the message asks again (a rate limit passes)
function gotPreview(msg: Answer & { url: string }) {
  const waiting = previews.get(msg.url);
  if (!Array.isArray(waiting)) return;
  if (msg.error && !('preview' in msg)) previews.delete(msg.url);
  else previews.set(msg.url, msg); // a preview, or the server's cached no (asked again only after a reload)
  waiting.forEach((show) => show(msg));
}
function fillPreview(card: HTMLAnchorElement, p: any, grew: () => void) {
  const [site, color] = PREVIEW_LOOK[p?.provider] ?? [];
  if (!site || typeof p.title !== 'string') return;
  card.style.setProperty('--bar', color);
  card.append(el('span', { className: 'embed-site', textContent: site }));
  if (typeof p.author === 'string') card.append(el('span', { className: 'embed-author', textContent: p.author }));
  card.append(el('span', { className: 'embed-title', textContent: p.title }));
  if (typeof p.thumb === 'string' && p.thumb.startsWith('https://')) {
    const img = el('img', { src: p.thumb, alt: '', loading: 'lazy', decoding: 'async', referrerPolicy: 'no-referrer' });
    if (p.w > 0 && p.h > 0) {
      img.width = p.w;
      img.height = p.h;
    } // reserves its space
    img.onload = grew;
    img.onerror = () => img.remove();
    card.append(img);
  }
  card.hidden = false;
  grew();
}

// Tap a picture: fitted to the window, with its link to copy (#535). A click on it toggles fit / actual size (a small one: 200%);
// the wheel, a pinch or + − 0 1 zoom around the pointer (fit to 800%); a drag pans; a right-click opens a linked one in the
// browser. A click beside it, × or Esc closes.
const view = { scale: 1, fit: 1, link: '', pts: new Map<number, PointerEvent>(), down: null as PointerEvent | null, moved: false, pinch: 0, t: 0 };
function viewImage(pic: Pic) {
  $('viewer-img').src = pic.src;
  $('viewer-img').alt = pic.gif ? 'GIF' : 'Image';
  $('viewer-link').textContent = view.link = pic.link;
  $('viewer').showModal();
}
// scale s, the picture's point under (x, y) kept there
function viewZoom(s: number, x = innerWidth / 2, y = innerHeight / 2) {
  const img = $('viewer-img'),
    box = $('viewer'),
    r = img.getBoundingClientRect();
  const fx = r.width ? (x - r.left) / r.width : 0.5,
    fy = r.height ? (y - r.top) / r.height : 0.5;
  view.scale = Math.min(Math.max(8, view.fit), Math.max(view.fit, s));
  img.style.cssText = `width: ${img.naturalWidth * view.scale}px; max-width: none; max-height: none`;
  const n = img.getBoundingClientRect();
  box.scrollLeft += n.left + fx * n.width - x;
  box.scrollTop += n.top + fy * n.height - y;
  box.classList.toggle('zoomed', view.scale > view.fit);
  $('viewer-zoom').textContent = `${Math.round(view.scale * 100)}%`;
  $('viewer-zoom').classList.add('on');
  clearTimeout(view.t);
  view.t = setTimeout(() => $('viewer-zoom').classList.remove('on'), 1000);
}
$('viewer-img').onload = (e: Event) => {
  const img = e.target as HTMLImageElement,
    box = $('viewer');
  view.fit = Math.min(1, (box.clientWidth * 0.94) / img.naturalWidth, (box.clientHeight * 0.86) / img.naturalHeight); // never upscaled
  viewZoom(view.fit);
};
$('viewer').onclick = (e: MouseEvent) => {
  if (view.moved || e.target === $('viewer-link')) return; // the end of a drag or pinch; the link is there to copy
  if (e.target !== $('viewer-img')) return $('viewer').close();
  viewZoom(view.scale > view.fit ? view.fit : view.fit < 1 ? 1 : 2, e.clientX, e.clientY);
};
$('viewer').onwheel = (e: WheelEvent) => {
  e.preventDefault(); // a trackpad pinch is ctrl + wheel in Chromium
  viewZoom(view.scale * Math.exp(-e.deltaY / 400), e.clientX, e.clientY);
};
$('viewer').onkeydown = (e: KeyboardEvent) => {
  if (e.ctrlKey || e.metaKey || e.altKey) return; // Ctrl/⌘ + = - 0 zoom the app (app.js zoomKeys)
  const s = ({ '+': view.scale * 1.25, '=': view.scale * 1.25, '-': view.scale / 1.25, '−': view.scale / 1.25, 0: view.fit, 1: 1 } as Record<string, number>)[e.key];
  if (s === undefined) return;
  e.preventDefault();
  viewZoom(s);
};
// one finger or the mouse pans (the dialog is touch-action: none, so a pinch zooms the picture, not the page); two pinch
$('viewer').onpointerdown = (e: PointerEvent) => {
  const box = $('viewer');
  if (e.button || e.target === $('viewer-link') || e.clientX >= box.clientWidth || e.clientY >= box.clientHeight) return; // not on a scroll bar
  if (!view.pts.size) [view.down, view.moved] = [e, false];
  view.pts.set(e.pointerId, e);
  view.pinch = 0;
};
$('viewer').onpointermove = (e: PointerEvent) => {
  const last = view.pts.get(e.pointerId);
  if (!last) return;
  view.pts.set(e.pointerId, e);
  if (Math.hypot(e.clientX - view.down!.clientX, e.clientY - view.down!.clientY) > 5) view.moved = true;
  if (view.pts.size === 1) {
    $('viewer').scrollLeft -= e.clientX - last.clientX;
    $('viewer').scrollTop -= e.clientY - last.clientY;
    return;
  }
  const [a, b] = view.pts.values(),
    d = Math.hypot(a.clientX - b.clientX, a.clientY - b.clientY);
  if (view.pinch) viewZoom((view.scale * d) / view.pinch, (a.clientX + b.clientX) / 2, (a.clientY + b.clientY) / 2);
  view.pinch = d;
};
// leave: a mouse let go outside the window sends no pointerup
for (const t of ['pointerup', 'pointercancel', 'pointerleave'])
  $('viewer').addEventListener(t, (e: PointerEvent) => {
    view.pts.delete(e.pointerId);
    view.pinch = 0;
  });
$('viewer-img').oncontextmenu = (e: PointerEvent) => {
  // a sent picture (data:) has no web address, and a phone's long press keeps its own menu
  if (e.pointerType === 'touch' || !view.link.startsWith('https://')) return;
  e.preventDefault();
  window.open(view.link, '_blank', 'noopener'); // the desktop app's main.js sends it to the browser (shell.openExternal), never navigates
};
$('viewer').onclose = () => {
  if ($('viewer').open) return; // reopened before this close event (it comes a task later)
  $('viewer-img').removeAttribute('src');
  $('viewer-img').removeAttribute('style');
  view.pts.clear();
};

type GifPage = { results: any[]; next?: string };
const gifCache = new Map<string, GifPage>(); // search + page -> { results, next }, for this session
let gifQuery = '';
// pos: where the next page starts (More GIFs), '' for the first
function searchGifs(q: string, pos = '') {
  gifQuery = q;
  $('gif-error').textContent = '';
  const hit = gifCache.get(`${q}\n${pos}`);
  if (hit) return showGifs(hit, !!pos);
  if (!pos) $('gif-results').replaceChildren(el('p', { className: 'hint', textContent: 'Searching…' }));
  send({ t: 'gifs', q, pos });
}
function gotGifs(msg: any) {
  const page = { results: msg.results, next: msg.next };
  if (msg.results) gifCache.set(`${msg.q}\n${msg.pos ?? ''}`, page);
  if (msg.q !== gifQuery || !$('gif-dialog').open) return;
  if (msg.error) {
    if (msg.pos) $('gif-results').querySelector('.gif-more')?.remove();
    else $('gif-results').replaceChildren(); // keep what's shown
    $('gif-error').textContent = msg.error;
    return;
  }
  showGifs(page, !!msg.pos);
}
function showGifs({ results, next }: GifPage, more: boolean) {
  if (!results.length && !more) return $('gif-results').replaceChildren(el('p', { className: 'hint', textContent: 'No GIFs found.' }));
  $('gif-results').querySelector('.gif-more')?.remove();
  const q = gifQuery; // '' for trending: no caption
  const picks = results.map((r) => {
    const b = el('button', { type: 'button', className: 'gif-pick', title: r.title || 'GIF' });
    b.setAttribute('aria-label', r.title || 'GIF');
    b.append(el('img', { src: r.preview, alt: '', loading: 'lazy', referrerPolicy: 'no-referrer' }));
    b.onclick = () => {
      let link = r.url;
      try {
        const u = new URL(r.url);
        if (r.w && r.h) {
          u.searchParams.set('ww', r.w);
          u.searchParams.set('hh', r.h);
        }
        if (q) u.searchParams.set('gq', q);
        link = u.href;
      } catch {}
      send({ t: 'chat', channel: state.channel, text: link });
      $('gif-dialog').close();
    };
    return b;
  });
  if (more) $('gif-results').append(...picks);
  else {
    $('gif-results').replaceChildren(...picks);
    $('gif-results').scrollTop = 0;
  }
  if (!next) return;
  // a button, not endless scrolling: each page is a KLIPY search, and those are rationed
  const b = el('button', { type: 'button', className: 'secondary gif-more', textContent: 'More GIFs' });
  b.onclick = () => {
    b.disabled = true;
    b.textContent = 'Loading…';
    searchGifs(gifQuery, next);
  };
  $('gif-results').append(b);
}
$('gif-btn').onclick = () => {
  $('gif-search').value = '';
  $('gif-dialog').showModal();
  searchGifs(''); // trending
  if (matchMedia('(pointer: fine)').matches) $('gif-search').focus(); // phones: don't pop the keyboard over the GIFs
};
searchBox(
  $('gif-search'),
  () => {
    const q = $('gif-search').value.trim().toLowerCase();
    searchGifs(q.length >= 2 ? q : '');
  },
  600
);
export type { Pic };
export { askGif, gotGifs, gotPreview, linkPreview, previewSeen, previews, view, viewImage };
