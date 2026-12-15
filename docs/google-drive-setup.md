# Google Drive for jam rooms: one-time setup

A room admin can link their own Google Drive, so the room's jam recordings are stored there (15 GB free per Google account)
instead of the room server's small storage. Only the admin signs in to Google. Members never hold a Google token: the room
server starts each upload and streams each download (`server/drive.ts`).

You (the server owner) do this once. No billing account is needed, and Google doesn't need to review the app: the only scope is
`drive.file`, which Google lists as non-sensitive. It lets Ping Floyd see only the files it made, nothing else in an admin's Drive.

## 1. A Google Cloud project
1. Go to https://console.cloud.google.com/ and sign in with the Google account that should own the app (yours).
2. Project picker (top left) → **New project**. Name it `Ping Floyd` → **Create**, then select it.
3. **APIs & Services → Library** → search **Google Drive API** → **Enable**.

## 2. The consent screen (Google Auth Platform)
1. **APIs & Services → OAuth consent screen** (now called **Google Auth Platform**) → **Get started**.
2. **App information:** app name `Ping Floyd`, user support email: yours. **Audience:** **External**. **Contact information:** your email. Agree and **Create**.
3. **Data Access → Add or remove scopes** → tick `.../auth/drive.file` ("See, edit, create and delete only the specific
   Google Drive files you use with this app"). Search for `drive.file` if it isn't on the first page. **Update**, then **Save**.
4. **Audience → Publish app → Confirm.** The publishing status must read **In production**.
   **This matters:** while it says "Testing", Google ends every admin's link after **7 days**, and only listed test users can link.
   With `drive.file` only, publishing needs no verification. Admins may see the app without a logo, which is fine.

## 3. The OAuth client
1. **Clients → Create client**. Application type: **Web application**. Name: `Ping Floyd room server`.
2. **Authorized redirect URIs → Add URI:** `https://ping.shittydev.com/oauth/google` (exactly that: https, no trailing slash).
   No JavaScript origins are needed.
3. **Create.** Google then shows the **Client ID** and **Client secret**. Copy both now: newer consoles show the secret only once
   (if you lose it, add a new secret to the same client).

## 4. The Worker secrets
From the repo, in `server/` (wrangler asks you to paste each value; nothing goes into a file or the repo):
```sh
cd server
npx wrangler secret put GOOGLE_CLIENT_ID       # the Client ID (ends in .apps.googleusercontent.com)
npx wrangler secret put GOOGLE_CLIENT_SECRET   # the Client secret
node -e "console.log(require('crypto').randomBytes(32).toString('base64'))"   # prints a random key for the next line
npx wrangler secret put DRIVE_KEY              # paste that random key
```
Or set them in the Cloudflare dashboard: Workers & Pages → ping-floyd → Settings → Variables and Secrets (type **Secret**).
Secrets survive deploys. Never commit them, and never put them in the app.

`DRIVE_KEY` encrypts each room's Google refresh token in the room's storage. You don't need a backup: if it is lost or
changed, every linked room shows "Google Drive was unlinked" and its admin links again (the files stay in their Drive).

## 5. Check it
Once the jam app's **Link Google Drive** button ships: in a room you are admin of, click it. Your browser opens Google's
consent screen. Leave the Drive box ticked, and the page then says "Google Drive (…) is linked to the room …". Everyone in
the room sees a notice. A folder `Ping Floyd: <room>` appears in that Drive.

## Good to know
- **Unlink** (room admin) stops the room using the Drive. Files stay in the Drive. Linking the same account again uses the same folder.
- An admin who wants to remove Ping Floyd's access completely does so at https://myaccount.google.com/connections. That also
  unlinks every room they linked, and Google may then hide the old files from the app even after a relink. Members' cached
  copies still play.
- Google also ends a link after 6 months unused, and keeps at most 100 links per Google account (the oldest goes silently).
  The room then says "Google Drive was unlinked … must link it again".
- Local testing with `wrangler dev`: add `http://localhost:8787/oauth/google` as a second redirect URI and run
  `npx wrangler dev --var DRIVE_REDIRECT:http://localhost:8787/oauth/google` with the three values in `server/.dev.vars`
  (`KEY=value` lines; git-ignored, never commit it).
- Server tests never talk to Google: they point `GOOGLE_API` and `GOOGLE_TOKEN` at a fake (`server/drive.test.js`).
