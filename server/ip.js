// Who a password guess comes from, for the lockout: the address, or for IPv6 its /64 network. One home or phone line
// gets a whole /64 (2^64 addresses), so locking out single IPv6 addresses would allow endless guesses.
export function lockoutKey(ip) {
  if (!ip.includes(':')) return ip;
  const [head, tail] = ip.split('::');
  const h = head ? head.split(':') : [], t = tail ? tail.split(':') : [];
  const groups = tail === undefined ? h : [...h, ...Array(Math.max(0, 8 - h.length - t.length)).fill('0'), ...t];
  return `${groups.slice(0, 4).map((g) => (parseInt(g, 16) || 0).toString(16)).join(':')}::/64`;
}
