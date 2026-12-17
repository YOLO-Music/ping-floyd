# Installs Ping Floyd Next on Windows (#964), for your user only, beside today's Ping Floyd, which it never touches:
#   irm https://raw.githubusercontent.com/YOLO-Music/ping-floyd/rewrite/apps/desktop/packaging/install.ps1 | iex
# It downloads the newest next-v* release's Velopack Setup from our GitHub Releases, checks its SHA-256 against the
# release's SHA256SUMS-win.txt and runs it silently. Invoke-WebRequest adds no Mark of the Web, so SmartScreen doesn't
# ask (Smart App Control still blocks unsigned apps). No administrator rights needed. Test hook: PF_NEXT_BASE (a release folder
# URL; skips the GitHub lookup).
# In a script block, and errors are thrown, never `exit`: under iex, exit would close the person's PowerShell window.
& {
  $ErrorActionPreference = 'Stop'
  $ProgressPreference = 'SilentlyContinue' # Windows PowerShell 5.1's progress bar slows downloads many times over
  [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
  $repo = 'YOLO-Music/ping-floyd'
  $setup = 'PingFloydNext-win-Setup.exe'
  $sums = 'SHA256SUMS-win.txt'
  function Fail($why) { throw "Ping Floyd Next was not installed: $why" }

  $base = $env:PF_NEXT_BASE
  $tag = ''
  if (-not $base) {
    # Newest first; drafts are hidden. shortcut: only the 100 newest releases, fine while Next ships often; #888's own feed when not
    try { $releases = Invoke-RestMethod "https://api.github.com/repos/$repo/releases?per_page=100" -UseBasicParsing }
    catch { Fail "couldn't reach GitHub ($($_.Exception.Message)). Check your internet and try again." }
    $tag = $releases | Where-Object { $_.tag_name -match '^next-v[0-9][0-9.]*$' } | Select-Object -First 1 -ExpandProperty tag_name
    if (-not $tag) { Fail "couldn't find a Ping Floyd Next release on GitHub." }
    $base = "https://github.com/$repo/releases/download/$tag"
  }

  $work = Join-Path ([IO.Path]::GetTempPath()) "pf-next-$([guid]::NewGuid())"
  New-Item -ItemType Directory $work | Out-Null
  try {
    Write-Host "Downloading Ping Floyd Next $($tag -replace '^next-v')..."
    foreach ($f in $sums, $setup) {
      try { Invoke-WebRequest "$base/$f" -OutFile "$work\$f" -UseBasicParsing }
      catch { Fail "couldn't download $f from $base ($($_.Exception.Message))." }
    }
    $want = Get-Content "$work\$sums" | ForEach-Object {
      $hash, $file = $_.Trim() -split '\s+', 2
      if ($file -and $file.TrimStart('*') -eq $setup) { $hash.ToLower() }
    } | Select-Object -First 1
    if ($want -notmatch '^[0-9a-f]{64}$') { Fail "the release's $sums has no SHA-256 for $setup." }
    if ((Get-FileHash "$work\$setup" -Algorithm SHA256).Hash.ToLower() -ne $want) {
      Fail "the download doesn't match the release's checksum. It's damaged or was tampered with."
    }

    Write-Host 'Installing...'
    # Velopack's Setup installs per user into %LocalAppData%\PingFloydNext and cleans up after itself if it fails
    # WaitForExit, not -Wait: -Wait would also wait for anything Setup starts, such as the app
    $p = Start-Process "$work\$setup" -ArgumentList '--silent' -PassThru
    $null = $p.Handle # without it, 5.1 can lose the exit code
    $p.WaitForExit()
    if ($p.ExitCode -ne 0) { Fail "the installer stopped with code $($p.ExitCode). Run it again; if it keeps failing, tell us." }
    Write-Host 'Installed Ping Floyd Next. Open it from the Start menu: it updates itself from now on.'
  }
  finally { Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue }
}
