// The app link the Discord sign-in page opens (server/accounts.ts discordDonePage): pingfloyd://discord?proof=NNNNNN and
// nothing else (any other host, path, query or extra part is refused). Returns the 6 digits, or null. The URL comes from
// any app or page on the machine: untrusted. The proof alone is useless: only the app holding the flow id can finish it.
const SCHEME = 'pingfloyd';
const proofOf = (url) => (typeof url === 'string' && url.length <= 40 ? (/^pingfloyd:\/\/discord\/?\?proof=(\d{6})$/.exec(url)?.[1] ?? null) : null);
module.exports = { SCHEME, proofOf };
