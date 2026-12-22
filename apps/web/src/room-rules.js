/** `rooms` with this one just joined at `t`: first. How many are kept is pf-core's (roomsKept). `p` is when its password was
    saved, if before `t`: joining again proves nothing about it (the server lets a remembered person in with any), so of two
    computers' passwords the later `p` is kept (pf-core's rooms_union, the desktop's SavedRoom). */
export function joined(rooms, address, password, t) {
  const had = rooms.find((r) => r.address === address);
  const same = had && (!password || password === had.password);
  const room = same ? { address, password: had.password, t, p: had.p ?? had.t ?? 0 } : { address, password, t };
  return [room, ...rooms.filter((r) => r.address !== address)];
}

/** The forgotten rooms ([{ address, t }], newest first) with this one, for the account's other devices (localStorage.roomsGone;
    pf-core's union caps it): without it a room missing here counts as cut by today's app, and comes back. */
export const forgotten = (gone, address, t) => [{ address, t }, ...gone.filter((g) => g?.address !== address)];
