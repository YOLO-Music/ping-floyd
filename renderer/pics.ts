// ---------- images and GIFs in chat: which links show as pictures (chat.js appendMessage draws them) ----------
// Messages stay plain text. An https link to an image shows as the image, loaded by each friend's app straight from
// that site (nothing is stored; the site sees who loads it). What counts as an image link: a GIF service link
// (KLIPY static.klipy.com/ii/…, Giphy media*/i.giphy.com, Tenor media/c.tenor.com, or a giphy.com/gifs/name-ID page,
// which becomes its GIF), a GIF site's clip (Imgur .gifv as its .mp4, a GIF site's mp4/webm, Reddit's preview.redd.it
// ?format=mp4: muted, looped, like a GIF), any https URL whose path ends in .png .jpg .jpeg .gif .webp .avif, or a known
// image host (imageHost). A link it can't show directly is looked up (#709, chat.js askGif) only when gifLookup says so
// (a GIF site, or a .gif .gifv .mp4 .webm path): a shimmer while the room server finds the GIF on its page (Tenor's
// tenor.com/<id>.gif is a page, never an <img>), else it stays a link. Every other link stays a plain link, never
// fetched (a login or reset link would be used up). Not http (the CSP allows https images and media only), not SVG, at
// most 4 per message. Size hints ?ww=&hh= and the search ?gq= (the GIF picker adds them).
const MAX_PICS = 4;
// link previews' sites (chat.js linkPreview): a card, never asked for a GIF
const PREVIEW_HOST = /^((www|m|music)\.)?youtube\.com$|^youtu\.be$|^open\.spotify\.com$|^((www|m)\.)?soundcloud\.com$|^[a-z0-9-]+\.bandcamp\.com$/;
// GIF and clip sites (and their subdomains): the only hosts whose links are looked up for a GIF. One list: the room server
// (shared/rules.ts, worker.ts) refuses any other link the same way
const GIF_SITES = ['tenor.com', 'giphy.com', 'imgur.com', 'i.redd.it', 'preview.redd.it', 'v.redd.it', 'gfycat.com', 'klipy.com', 'redgifs.com', 'media.discordapp.net', 'cdn.discordapp.com'];
const gifSite = (host: string) => GIF_SITES.some((s) => host === s || host.endsWith(`.${s}`));
const gifLookup = (u: URL) => /\.(gifv?|mp4|webm)$/i.test(u.pathname) || gifSite(u.hostname); // u: a URL
const GIF_VIDEO_HOST = /^(i\.imgur\.com|(media\d*|i)\.giphy\.com|media\d*\.tenor\.com|\w+\.gfycat\.com)$/; // GIF services' media hosts: their mp4/webm play as GIFs (Discord's or Reddit's videos stay links)
// { link, src, gif, video, ask, q, host, w, h } or null; src is null while ask (the room server finds it)
function imageOf(link: string) {
  let u: URL;
  try {
    u = new URL(link);
  } catch {
    return null;
  }
  if (u.protocol !== 'https:' || u.username || u.password) return null;
  const host = u.hostname,
    path = u.pathname;
  let src: string | null = null,
    gif = false,
    video = false,
    ask = false;
  const giphy = /^(www\.)?giphy\.com$/.test(host) && path.match(/^\/(?:gifs|stickers)\/(?:[\w-]*-)?([a-zA-Z0-9]{8,})\/?$/)?.[1];
  if (host === 'static.klipy.com' && path.startsWith('/ii/')) {
    src = u.href;
    gif = true;
  } else if (giphy) {
    src = `https://media.giphy.com/media/${giphy}/giphy.gif`;
    gif = true;
  } else if (host === 'i.imgur.com' && /^\/\w+\.gifv$/.test(path)) {
    src = `https://i.imgur.com${path.slice(0, -5)}.mp4`; // a .gifv is a page; its .mp4 is the clip
    gif = video = true;
  } else if ((GIF_VIDEO_HOST.test(host) && /\.(mp4|webm)$/i.test(path)) || (host === 'preview.redd.it' && u.searchParams.get('format') === 'mp4')) {
    src = u.href;
    gif = video = true;
  } else if (!/^(www\.)?tenor\.com$/.test(host) && (/\.(png|jpe?g|gif|webp|avif)$/i.test(path) || imageHost(u))) {
    src = u.href;
    gif = /\.gif$/i.test(path) || /(^|\.)(giphy|tenor)\.com$/.test(host);
  } else if (link.length <= 500 && !PREVIEW_HOST.test(host) && gifLookup(u)) {
    ask = gif = true; // a shimmer until it's found
  } else return null;
  const size = (k: string) => {
    const n = Number(u.searchParams.get(k));
    return n > 0 && n < 5000 ? n : 0;
  };
  const q = gif ? (u.searchParams.get('gq') ?? '').trim().slice(0, 100) : '';
  return { link, src, gif, video, ask, q, host: host.replace(/^www\./, ''), w: size('ww'), h: size('hh') };
}
// Image hosts whose links have no file extension: Google image results, Google Photos/Drive, X, Unsplash
function imageHost(u: URL) {
  return (
    (/^encrypted-tbn\d\.gstatic\.com$/.test(u.hostname) && u.pathname === '/images') ||
    /^lh\d\.googleusercontent\.com$/.test(u.hostname) ||
    (u.hostname === 'pbs.twimg.com' && u.pathname.startsWith('/media/')) ||
    (u.hostname === 'images.unsplash.com' && u.pathname.length > 1)
  );
}
function imagesIn(text: string) {
  const links = (text.match(/https:\/\/\S+/g) ?? []).map((l) => l.replace(/[)\]}>.,!?;:'"]+$/, '')); // "(see https://x/a.png)."
  return [...new Set(links)]
    .filter((l) => l.length <= 1000)
    .flatMap((l) => imageOf(l) ?? [])
    .slice(0, MAX_PICS);
}

export { imagesIn, MAX_PICS, PREVIEW_HOST, imageOf, GIF_SITES, gifSite, gifLookup };
