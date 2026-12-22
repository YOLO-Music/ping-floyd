// The space banner's Dismiss, shared by every copy of it (storage can be off: then it lasts until the reload).
import { SvelteSet } from 'svelte/reactivity';

const saved = () => {
  try {
    return Object.keys(localStorage).filter((k) => k.startsWith('space-dismissed:'));
  } catch {
    return [];
  }
};
const set = new SvelteSet(saved());
export const dismissed = {
  has: (key) => set.has(key),
  add(key) {
    set.add(key);
    try {
      localStorage.setItem(key, '1');
    } catch {}
  }
};
