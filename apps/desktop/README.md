# Ping Floyd Next

The Rust rewrite of the Ping Floyd desktop app, still in testing. It installs **beside** today's Ping Floyd, under its own name ("Ping Floyd Next"), and never touches it: both can run at once.

## Install

One line in a terminal. It downloads the newest Next release from [our GitHub Releases](https://github.com/YOLO-Music/ping-floyd/releases) and installs it with no security warning, because a file a terminal downloads isn't marked as "from the internet".

**Mac** (Terminal):

```sh
curl -fsSL https://raw.githubusercontent.com/YOLO-Music/ping-floyd/rewrite/apps/desktop/packaging/install.sh | bash
```

**Windows** (PowerShell):

```powershell
irm https://raw.githubusercontent.com/YOLO-Music/ping-floyd/rewrite/apps/desktop/packaging/install.ps1 | iex
```

**What it checks.** Both scripts download only from this repo's releases (tags `next-v…`), check the download's SHA-256 against the release's `SHA256SUMS-osx.txt` / `SHA256SUMS-win.txt`, and stop with a plain message, leaving nothing installed, if it doesn't match. The checksum catches a broken or swapped download, not a bad release. On the Mac the script also checks the app is signed with Ping Floyd's own certificate ("Ping Floyd Signing", the same one today's app uses) before it copies it to `/Applications` (or `~/Applications` if you can't write there). On Windows it runs the installer silently for your user only (into `%LocalAppData%\PingFloydNext`). Neither needs `sudo` or administrator rights. Read them first if you like: [install.sh](packaging/install.sh), [install.ps1](packaging/install.ps1).

Updates then install themselves inside the app, without a warning.

<details>
<summary>Without a terminal</summary>

Get the files from the newest `next-v…` release under [Releases](https://github.com/YOLO-Music/ping-floyd/releases) (*Assets*). The app isn't signed by Apple or Microsoft, so the first start warns once:

- **Windows:** run `PingFloydNext-win-Setup.exe`. SmartScreen says "Windows protected your PC": click **More info → Run anyway**.
- **Mac:** open the `.dmg` and drag **Ping Floyd Next** to **Applications**. Open it; macOS says "Apple could not verify…": click **Done**, then go to **System Settings → Privacy & Security** and click **Open Anyway** next to Ping Floyd Next.

</details>

**Smart App Control** (Windows 11) blocks every app that isn't signed by a known publisher, however it was downloaded, so the one-line install doesn't get past it either. Check *Windows Security → App & browser control → Smart App Control*.

## Troubleshooting

- **Windows: "Windows protected your PC" with no *Run anyway* button:** click **More info** first: the button only shows after it. Still none? *Smart App Control* or a work/school policy blocks every unsigned app (above).
- **Mac: "Ping Floyd Next is damaged and can't be opened" or no *Open Anyway* button:** run `xattr -cr "/Applications/Ping Floyd Next.app"` in Terminal, then open it again.
- **The warning came back:** that version came through your browser. Use the one-line install instead, or do the steps under *Without a terminal* once more.
- **"Ping Floyd Next was not installed: …":** the message says what failed. A checksum or signature mismatch means the download wasn't the release we built: try again later, and tell us if it repeats.
