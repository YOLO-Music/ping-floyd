// Signed identities (#541, the network design on #494): the Accounts object signs { sub: the account id, aud: a room's
// origin, exp, kid, ok: true when the account may use a private server (accounts.ts allowedName) } with its Ed25519 key, so a room (or later a host) learns who someone is without their session token,
// and a token given to one origin is no use at another. Plain WebCrypto: the room server and Node (tests, hosts) alike.
// The token: base64url(JSON payload) + '.' + base64url(signature over that first part).
const enc = new TextEncoder();
const b64u = (bytes: Uint8Array) =>
  btoa(String.fromCharCode(...bytes))
    .replace(/\+/g, '-')
    .replace(/\//g, '_')
    .replace(/=+$/, '');
const unb64u = (s: string) => Uint8Array.from(atob(s.replace(/-/g, '+').replace(/_/g, '/')), (c) => c.charCodeAt(0));
const ED = { name: 'Ed25519' };
export const IDENTITY_MS = 3600000; // an hour: signing out stops new ones, and old ones end within it

// a room's origin as a token's aud: ws: or wss: only, parsed (so one value however the address is typed), else null
export function audOf(url) {
  try {
    const u = new URL(String(url));
    return u.protocol === 'ws:' || u.protocol === 'wss:' ? u.origin : null;
  } catch {
    return null;
  }
}

// A new key pair: { kid, key: the public key (raw, base64url), priv: the private key (JWK) }
export async function newIdentityKey() {
  const p = (await crypto.subtle.generateKey(ED, true, ['sign', 'verify'])) as CryptoKeyPair;
  return {
    kid: b64u(crypto.getRandomValues(new Uint8Array(6))),
    key: b64u(new Uint8Array((await crypto.subtle.exportKey('raw', p.publicKey)) as ArrayBuffer)),
    priv: await crypto.subtle.exportKey('jwk', p.privateKey)
  };
}

export async function signIdentity(k, sub: string, aud: string, now = Date.now(), ok = false) {
  const body = b64u(enc.encode(JSON.stringify({ sub, aud, exp: now + IDENTITY_MS, kid: k.kid, ...(ok && { ok: true }) })));
  const priv = await crypto.subtle.importKey('jwk', k.priv, ED, false, ['sign']);
  return `${body}.${b64u(new Uint8Array(await crypto.subtle.sign(ED, priv, enc.encode(body))))}`;
}

// { sub: the account id, ok } a token proves to this aud with this public key ({ kid, key }), or null: malformed, another
// key, another aud, expired, or a changed byte
export async function identityOf(token, aud: string, k, now = Date.now()): Promise<{ sub: string; ok: boolean } | null> {
  if (typeof token !== 'string' || token.length > 1000 || !k) return null;
  const [body, sig, more] = token.split('.');
  if (!body || !sig || more !== undefined) return null;
  try {
    const p = JSON.parse(new TextDecoder().decode(unb64u(body)));
    if (p.kid !== k.kid || p.aud !== aud || !(p.exp > now) || typeof p.sub !== 'string' || !/^[\w-]{1,64}$/.test(p.sub)) return null;
    const pub = await crypto.subtle.importKey('raw', unb64u(k.key), ED, false, ['verify']);
    return (await crypto.subtle.verify(ED, pub, unb64u(sig), enc.encode(body))) ? { sub: p.sub, ok: p.ok === true } : null;
  } catch {
    return null;
  }
}
