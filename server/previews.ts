// GIF search (KLIPY) and link previews (oEmbed and og: tags) for server/worker.ts's rooms (#504: worker.ts split by
// job). Both are fetched by the room server only; desktop/host.ts answers that they work there.
import { LIMITS, plain, publicPage, gifLookup, gifSite } from '../shared/rules.ts';

// GIF search (KLIPY, its Tenor-style v2 API). The key is a server secret (KLIPY_API_KEY), so it never ships in the app,
// and only room members can search: it goes over the room's socket. A test key allows ~100 searches an hour in all,
// so results are cached per room and each member gets a few searches a minute (the app also waits for a typing pause).
const KLIPY = 'https://api.klipy.com/v2';
const GIF_LIMIT = 50; // results per search (KLIPY's most); More GIFs asks for the next 50 (pos)
async function searchGifs(env, q, pos, stickers = false) {
  if (!env.KLIPY_API_KEY) return { error: "GIF search isn't set up on this server yet." };
  const url = new URL(`${env.KLIPY_API ?? KLIPY}/${q ? 'search' : 'featured'}`); // KLIPY_API: tests point it at a fake
  for (const [k, v] of Object.entries({
    key: env.KLIPY_API_KEY,
    client_key: 'ping-floyd',
    limit: GIF_LIMIT,
    // stickers (#623) are the same search with searchfilter, answering the transparent formats
    media_filter: stickers ? 'tinywebp_transparent,tinygif_transparent,gif_transparent' : 'tinygif,mediumgif,gif',
    ...(stickers && { searchfilter: 'sticker' }),
    contentfilter: 'medium',
    ...(q && { q }),
    ...(pos && { pos })
  }))
    url.searchParams.set(k, v);
  let res;
  try {
    res = await fetch(url, { signal: AbortSignal.timeout(8000) });
  } catch {
    return { error: 'GIF search is not answering. Try again.' };
  }
  if (res.status === 429) return { error: 'Too many GIF searches for now. Try again in a while.' };
  if (!res.ok) return { error: `GIF search failed (${res.status}).` };
  const body = await res.json().catch(() => ({}));
  const results = [];
  for (const r of Array.isArray(body.results) ? body.results : []) {
    const f = r?.media_formats ?? r?.media ?? {}; // featured stickers answer `media`
    const full = stickers ? (f.tinywebp_transparent ?? f.tinygif_transparent ?? f.gif_transparent) : (f.mediumgif ?? f.gif);
    const small = stickers ? full : (f.tinygif ?? full);
    if (typeof full?.url !== 'string' || typeof small?.url !== 'string') continue; // e.g. an ad
    const [w, h] = Array.isArray(full.dims) ? full.dims.map(Number) : [];
    results.push({ title: String(r.content_description ?? r.title ?? '').slice(0, 100), preview: small.url, url: full.url, w: w > 0 ? w : undefined, h: h > 0 ? h : undefined });
  }
  const next = typeof body.next === 'string' && body.next && body.next !== '0' ? body.next.slice(0, 200) : undefined; // where the next page starts
  return { results, next };
}

// Link previews (chat.js linkPreview): a YouTube, Spotify, SoundCloud or Bandcamp link unfurls into a card. The app sends
// {t:'preview', url}; the room fetches the provider's public oEmbed (Bandcamp has none: its page's og: tags), so friends'
// addresses never reach those sites. SSRF: only these URL shapes pass (previewTarget), the URL fetched is built from the
// parsed id (never the link as sent), no redirect is followed, 5 s at most and PREVIEW_BYTES read. Only the title,
// author, provider and an https thumbnail on that provider's image host (with its size) go back.
// A GIF link (chat.js askGif, #709: a GIF site's page like Tenor's, a .gif that didn't load; only gifLookup's: a GIF or
// clip site, or a .gif .gifv .mp4 .webm path, never any other link, which could be a one-time login or reset link) asks
// for its GIF: the link itself when it is an image/gif, else its page's og:/twitter: GIF, or a GIF-style mp4/webm
// (provider 'gif').
// SSRF: publicPage only (https, a public name, no IP address; Cloudflare's fetch can't reach a private network
// anyway), one redirect checked the same way, the same 5 s and PREVIEW_BYTES for both, and only an https image or
// video URL goes back, never a page. Its own ration and cache (kind 'gifpage'), so these never starve the cards.
const PREVIEW_BYTES = 64 * 1024; // an oEmbed answer is ~1 KB; Bandcamp's og: tags are in its page's first 2 KB
const PREVIEW_CACHE_MS = 864e5; // a day
const PREVIEW_PER_MINUTE = 20; // per address (the app asks only for messages scrolled into view)
const GIF_PAGES_ROOM = { ...LIMITS.roomSearch, n: 600 }; // every plain link in view is asked about once: a room's hour of them (each a cheap GET)
const PREVIEW_THUMBS = {
  youtube: /^i\.ytimg\.com$/,
  spotify: /^(i|mosaic)\.scdn\.co$|^image-cdn-(ak|fa)\.spotifycdn\.com$/,
  soundcloud: /^i\d\.sndcdn\.com$/,
  bandcamp: /^f\d\.bcbits\.com$/
};
// shortcut: a page's mp4/webm counts as a GIF when "gif" is in its link or the video's, or either is on a GIF site; a real video there plays muted, looped
const gifVideo = (url) => /gif/i.test(url) || gifSite(new URL(url).hostname);
function previewTarget(link) {
  let u;
  try {
    u = new URL(link);
  } catch {
    return null;
  }
  if (u.protocol !== 'https:' || u.username || u.password || u.port) return null;
  const h = u.hostname,
    p = u.pathname.replace(/(.)\/$/, '$1');
  const oembed = (provider, base, page) => ({ provider, page, fetch: `${base}${encodeURIComponent(page)}` });
  let m;
  if (/^((www|m|music)\.)?youtube\.com$|^youtu\.be$/.test(h)) {
    const id = h === 'youtu.be' ? p.slice(1) : p === '/watch' ? u.searchParams.get('v') : p.match(/^\/(?:shorts|live)\/(.*)$/)?.[1];
    return /^[\w-]{11}$/.test(id ?? '') ? oembed('youtube', 'https://www.youtube.com/oembed?format=json&url=', `https://www.youtube.com/watch?v=${id}`) : null;
  }
  if (h === 'open.spotify.com' && (m = p.match(/^(?:\/intl-[a-z]{2}(?:-[a-z]{2})?)?\/(track|album|playlist|artist|episode|show)\/([A-Za-z0-9]{22})$/i))) {
    return oembed('spotify', 'https://open.spotify.com/oembed?url=', `https://open.spotify.com/${m[1].toLowerCase()}/${m[2]}`);
  }
  if (/^((www|m)\.)?soundcloud\.com$/.test(h) && /^(\/[\w-]{1,100}){1,3}$/.test(p)) {
    return oembed('soundcloud', 'https://soundcloud.com/oembed?format=json&url=', `https://soundcloud.com${p.toLowerCase()}`);
  }
  const band = h.match(/^([a-z0-9-]{1,63})\.bandcamp\.com$/)?.[1],
    item = p.toLowerCase().match(/^\/(album|track)\/([a-z0-9-]{1,200})$/);
  if (band && item) {
    // no oEmbed: the page itself, rebuilt from its parts
    const page = `https://${band}.bandcamp.com/${item[1]}/${item[2]}`;
    return { provider: 'bandcamp', page, fetch: page, html: true };
  }
  return gifLookup(u) && !/(^|\.)(youtube\.com|youtu\.be|spotify\.com|soundcloud\.com|bandcamp\.com)$/.test(h) ? gifTarget(link) : null;
}
// a GIF link (or its redirect): fetched for its GIF (fetchPreview), or null when publicPage refuses it
function gifTarget(link, base?) {
  const page = publicPage(link, base);
  return page && { provider: 'gif', page, fetch: page, html: true, any: true };
}
const ENTITIES = { amp: '&', quot: '"', apos: "'", lt: '<', gt: '>' };
const unescapeHtml = (s) =>
  s.replace(/&(?:#(\d{1,7})|#x([0-9a-f]{1,6})|(amp|quot|apos|lt|gt));/gi, (_, dec, hex, name) =>
    name ? ENTITIES[name.toLowerCase()] : String.fromCodePoint(Math.min(dec ? Number(dec) : parseInt(hex, 16), 0x10ffff))
  );
async function fetchPreview(env, t, signal = AbortSignal.timeout(5000), hops = 0) {
  const none = { preview: null, error: 'No preview for that link.' }; // the provider's answer: cached like a preview (searchOnce)
  const later = { error: 'No preview right now.' }; // a timeout, a 5xx or 429: not cached, so a later ask fetches again
  // PREVIEW_API: tests send every fetch to a fake, as <PREVIEW_API>/<host>/<path>
  const url = env.PREVIEW_API ? t.fetch.replace('https://', `${env.PREVIEW_API}/`) : t.fetch;
  let body = '';
  try {
    const res = await fetch(url, { redirect: 'manual', signal });
    if (t.any && res.status >= 300 && res.status < 400) {
      // one redirect (tenor.com/<id>.gif is one to its page), checked like the link
      res.body?.cancel().catch(() => {});
      const to = res.headers.get('location');
      const next = !hops && to && gifTarget(to, t.fetch);
      return next ? fetchPreview(env, next, signal, 1) : none; // the same 5 s
    }
    if (res.status !== 200 || !res.body) return res.status === 404 || (t.any && res.status < 500 && res.status !== 429) ? none : later;
    const type = res.headers.get('content-type') ?? '';
    if (t.any && !/^text\/html/i.test(type)) {
      res.body.cancel().catch(() => {});
      return /^image\/gif/i.test(type) ? { preview: { provider: 'gif', thumb: t.fetch } } : none; // a .gif that is a GIF; never another file
    }
    const reader = res.body.getReader(),
      dec = new TextDecoder();
    for (let n = 0; ;) {
      // stop at PREVIEW_BYTES: a JSON cut there fails to parse; a page's og: tags are long past
      const { done, value } = await reader.read();
      if (done) break;
      body += dec.decode(value.subarray(0, PREVIEW_BYTES - n), { stream: true });
      if ((n += value.length) >= PREVIEW_BYTES) {
        reader.cancel().catch(() => {});
        break;
      }
    }
  } catch {
    return later;
  }
  let d;
  if (t.html) {
    // <meta property|name="k" content="v">, in either order; bounded, so a crafted page can't make the regexes backtrack for seconds
    const tags = (body.match(/<meta\s[^<>]{0,2000}>/gi) ?? []).map((tag) =>
      Object.fromEntries([...tag.matchAll(/([\w:-]{1,60})\s*=\s*(?:"([^"]*)"|'([^']*)')/g)].map((a) => [a[1].toLowerCase(), a[2] ?? a[3]]))
    );
    const meta = (k) => unescapeHtml(tags.find((a) => (a.property ?? a.name) === k)?.content ?? ''),
      og = (k) => meta(`og:${k}`);
    if (t.any) return gifOf(meta, t.fetch);
    d = { title: og('title'), author_name: og('site_name'), thumbnail_url: og('image'), thumbnail_width: Number(og('image:width')), thumbnail_height: Number(og('image:height')) };
  } else {
    try {
      d = JSON.parse(body);
    } catch {
      return none;
    }
  }
  if (!d || typeof d !== 'object') return none;
  const text = (v, n) =>
    typeof v === 'string'
      ? v
          .replace(/[\u0000-\u001f\u007f-\u009f\u2028\u2029]/g, ' ')
          .trim()
          .slice(0, n)
      : '';
  const title = text(d.title, 200);
  if (!title) return none;
  let thumb;
  try {
    const u = new URL(d.thumbnail_url);
    if (u.protocol === 'https:' && !u.username && !u.password && !u.port && PREVIEW_THUMBS[t.provider].test(u.hostname) && u.href.length <= 500) thumb = u.href;
  } catch {
    /* none */
  }
  const dim = (v) => (thumb && Number.isInteger(v) && v > 0 && v <= 4000 ? v : undefined);
  return { preview: { provider: t.provider, title, author: text(d.author_name, 100) || undefined, thumb, w: dim(d.thumbnail_width), h: dim(d.thumbnail_height) } };
}
// A page's GIF (meta(k): its <meta> k): its image when that's a .gif, else a GIF-style mp4/webm (gifVideo); an https URL
// on a public name (publicPage), with its size. Else no preview (cached).
function gifOf(meta, page) {
  const pick = (keys, file) => keys.map((k) => meta(k) && publicPage(meta(k), page)).find((u) => u && file.test(new URL(u).pathname));
  const dim = (k) => {
    const v = Number(meta(k));
    return Number.isInteger(v) && v > 0 && v <= 4000 ? v : undefined;
  };
  const gif = pick(['og:image', 'og:image:secure_url', 'og:image:url', 'twitter:image', 'twitter:image:src'], /\.gif$/i);
  if (gif) return { preview: { provider: 'gif', thumb: gif, w: dim('og:image:width'), h: dim('og:image:height') } };
  const video = pick(['og:video:secure_url', 'og:video', 'og:video:url', 'twitter:player:stream'], /\.(mp4|webm)$/i);
  if (video && (gifVideo(page) || gifVideo(video))) return { preview: { provider: 'gif', thumb: video, video: true, w: dim('og:video:width'), h: dim('og:video:height') } };
  return { preview: null, error: 'No preview for that link.' };
}

// Soundboard (rules.js): MyInstants searches are cached and rationed like GIFs (MYINSTANTS: tests point it at a fake);
// the room's board is one storage value, written only when someone edits it. Plays are relayed, never stored.

export { searchGifs, previewTarget, fetchPreview, PREVIEW_PER_MINUTE, PREVIEW_CACHE_MS, GIF_PAGES_ROOM };
