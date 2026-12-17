# The Next test site: https://next.shittydev.com

A private copy of Ping Floyd Next's web app (apps/web) on its own Worker, `ping-floyd-next` (`server/wrangler.next.toml`).
Its rooms are its own: they never touch ping.shittydev.com's rooms. Sign-in is the real site's: the same accounts, the
same Discord app and keys (they stay on the `ping-floyd` Worker), the same list of who may get in.

## Owner steps

1. **Discord (done 2026-12-17).** In https://discord.com/developers/applications, open the Ping Floyd application, then
   OAuth2 > Redirects. `https://next.shittydev.com/auth/discord` is listed beside the ping.shittydev.com one.

That is all. There are no secrets to set: the test Worker reaches the real Worker's accounts object, which has the keys.

## Who gets in

The real site's private-server list: the `ALLOWED_DISCORD` Actions secret (Discord usernames, which deploy.yml uploads to
the real Worker), plus any names added in the app's Server access. To add someone, add their Discord username to that
secret (GitHub > Settings > Secrets and variables > Actions > ALLOWED_DISCORD), then run Actions > Deploy on main.
With no list on the real site, nobody gets into the test site's rooms (it is always private: `PRIVATE_SERVER`).

## Deploying

Actions > **Next test site** > Run workflow (branch `rewrite`). After that it deploys by itself on each push to
`rewrite` that touches the web app, the crates or the server. It only ever deploys `ping-floyd-next`.

The first run creates the Worker and the `next.shittydev.com` custom domain. If it fails at the domain step, the
`CLOUDFLARE_API_TOKEN` can edit Workers but not the shittydev.com zone. To check it: Cloudflare dashboard > My Profile >
API Tokens, open the token, and look for Zone > Workers Routes: Edit and Zone > DNS: Edit on shittydev.com.

## Costs

Free plan only: SQLite Durable Objects, static files and a custom domain. The test site shares the account's free daily
limits with the real site, so heavy testing could make both refuse requests until the next day; it can't make a bill.

## Signing in

The page's join card leads with Sign in with Discord (#1094: apps/web over pf-wasm's account task). Discord sends the
browser back to `/auth/discord`, then `/?discord=1`, and the tab that started it finishes the sign-in; the session stays in
`localStorage.account`, as on ping.shittydev.com. Each join carries a signed identity for the room's origin. A Discord name
not on the list gets the "not on this server's list" card. Locally: `apps/web/test/phone.mjs` runs both Workers with a fake
Discord (never the real one).
