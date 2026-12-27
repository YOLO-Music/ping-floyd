# The Next test site: https://next.shittydev.com

A private copy of Ping Floyd Next's web app (apps/web) on its own Worker, `ping-floyd-next` (`server/wrangler.next.toml`).
Its rooms and accounts are its own: nothing there touches ping.shittydev.com, so new parts of the account server can be
tried there without a live deploy. An account on one site is not an account on the other. Sign-in is Discord, through a
second Discord application of its own.

## Owner steps (once, before the first deploy)

1. **Discord.** In https://discord.com/developers/applications, make a **new** application for the test site. Under
   OAuth2 > Redirects add `https://next.shittydev.com/auth/discord`. Copy its Client ID and make its Client Secret.
   Don't use the live Ping Floyd application: resetting its secret would break sign-in on the live site.
2. **Secrets.** In the repo, paste each value when asked:

   ```
   gh secret set NEXT_DISCORD_CLIENT_ID
   gh secret set NEXT_DISCORD_CLIENT_SECRET
   ```

The deploy also needs `ALLOWED_DISCORD`, which the repo already has. With any of the three empty it fails before
deploying and says which.

## Who gets in

The Discord usernames in the `ALLOWED_DISCORD` Actions secret (the same list deploy.yml uploads to the real Worker), plus
any names added in the test site's own Server access (names added on the real site don't carry over). To add someone, add
their Discord username to that secret (GitHub > Settings > Secrets and variables > Actions > ALLOWED_DISCORD), then run
Actions > Next test site (and Actions > Deploy for the real site). With no list, nobody gets in (it is always private:
`PRIVATE_SERVER`).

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
not on the list gets the "not on this server's list" card. Locally: `apps/web/test/phone.mjs` runs this Worker with a fake
Discord (never the real one). A session from when the test site used the real site's accounts gets "Signed out. Sign in
again."; what the browser had saved stays.
