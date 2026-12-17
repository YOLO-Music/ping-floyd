// Which saved rooms are kept live (pure: the tests check it).
export const LIVE_MAX = 9; // besides the one on screen

/** Which rooms should be live: every saved one but `here`, in order, never one that refused, at most LIVE_MAX. */
export const wanted = (saved, here, refusing) => (here ? saved.filter((a) => a !== here && !refusing.has(a)).slice(0, LIVE_MAX) : []);

