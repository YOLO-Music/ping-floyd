import { notice } from './core.svelte.js';

/** Copies text: the Clipboard API where the page may use it, else a hidden field and `execCommand` (older or non-secure pages). */
export async function copyText(text) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const t = document.createElement('textarea');
    t.value = text;
    t.setAttribute('readonly', '');
    t.style.cssText = 'position:fixed;opacity:0;top:0';
    document.body.append(t);
    t.select();
    try {
      return document.execCommand('copy');
    } catch {
      return false;
    } finally {
      t.remove();
    }
  }
}

/** A voice channel's link (`pf:voice:<name>`, as today's menu copies it): a click on it joins the channel. */
export async function copyLink(channel) {
  const ok = await copyText(`pf:voice:${channel}`);
  notice(ok ? 'Link copied.' : "Couldn't copy the link.", ok);
}
