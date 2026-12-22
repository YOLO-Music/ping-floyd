/** `rooms` with this one just joined at `t`: first, 10 kept. `p` is when its password was saved, if before `t`: joining again
    proves nothing about it (the server lets a remembered person in with any), so of two computers' passwords the later `p`
    is kept (pf-core's rooms_union, the desktop's SavedRoom). */
export function joined(rooms, address, password, t) {
  const had = rooms.find((r) => r.address === address);
  const same = had && (!password || password === had.password);
  const room = same ? { address, password: had.password, t, p: had.p ?? had.t ?? 0 } : { address, password, t };
  return [room, ...rooms.filter((r) => r.address !== address)].slice(0, 10);
}
