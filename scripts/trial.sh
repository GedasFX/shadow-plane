#!/usr/bin/env bash
# From WSL, try the app for real on Windows, as a test app with an identifier of its own: its data, its
# credential, its TEMP and its made-up library are apart from the installed app's, and so is its build.
#
#   scripts/trial.sh build             the frontend, then the debug test app
#   scripts/trial.sh server            a disposable Zipline on localhost:3211; prints its account
#   scripts/trial.sh start             the test app, WebView2's debugging port on 9333
#   scripts/trial.sh library           after a start: a made-up library, set in the app's database; restarts it
#   scripts/trial.sh stop              the app that `start` started
#   scripts/trial.sh clean             stop, then remove the test app's data and credential, and the server
set -euo pipefail
cd "$(dirname "$0")/.."

container=shadow-plane-trial
server=http://localhost:3211

# What every Windows step shares: the fixed names and paths, and the test app's process if it runs.
preamble='
  $ErrorActionPreference = "Stop"
  $id = "quest.snappi.shadow-plane.trial"
  $root = "$env:LOCALAPPDATA\cargo-target\shadow-plane-trial"
  $exe = "$root\target\debug\shadow-plane.exe"
  $data = "$env:APPDATA\$id"
  $pidFile = "$root\app.pid"

  # The stored id alone could by now be another program, so its path must match too.
  function Trial {
    if (-not (Test-Path $pidFile)) { return }
    $found = Get-Process -Id (Get-Content $pidFile) -ErrorAction SilentlyContinue
    if ($found -and $found.Path -eq $exe) { $found }
  }
'

windows() {
  powershell.exe -NoProfile -Command "$preamble
$1" | tr -d '\r'
}

stop() {
  windows '
    $app = Trial
    if ($app) { $app | Stop-Process; $app.WaitForExit(10000) | Out-Null }
    if (Test-Path $pidFile) { Remove-Item $pidFile }'
}

case "${1:-}" in
  build)
    bun run build >/dev/null
    # No update endpoint: the test app must never download and run the real app's installer.
    windows '
      New-Item -ItemType Directory -Force $root | Out-Null
      $config = @{
        identifier = $id
        bundle = @{ active = $false; createUpdaterArtifacts = $false }
        plugins = @{ updater = @{ endpoints = @() } }
      }
      $config | ConvertTo-Json -Depth 4 | Set-Content -Encoding ascii "$root\tauri.json"
      $env:CARGO_TARGET_DIR = "$root\target"
      Set-Location "'"$(wslpath -w src-tauri)"'"
      & "$env:USERPROFILE\.cargo\bin\cargo.exe" tauri build --debug --no-bundle --config "$root\tauri.json"
      exit $LASTEXITCODE'
    ;;
  server)
    password=$(openssl rand -hex 12)
    # The default file limit refuses anything over 100 MB.
    docker run -d --name "$container" -p 127.0.0.1:3211:3000 -v /zipline/data \
      -e CORE_SECRET="$(openssl rand -hex 32)" -e DATABASE_URL=pglite:///zipline/data/database \
      -e FILES_MAX_FILE_SIZE=5gb ghcr.io/diced/zipline:4.8.5 >/dev/null
    curl -sf --retry 40 --retry-delay 2 --retry-all-errors -o /dev/null "$server/api/setup"
    curl -sf -o /dev/null -X POST "$server/api/setup" -H 'content-type: application/json' \
      -d "{\"username\":\"trial\",\"password\":\"$password\"}"
    echo "$server  user: trial  password: $password"
    ;;
  start)
    windows '
      if (Trial) { Write-Host "The test app is already running"; exit 1 }
      if (-not (Test-Path $exe)) { Write-Host "Build it first"; exit 1 }
      # At start the app empties its folder in TEMP, which must not be the installed app'\''s.
      $env:TEMP = "$root\temp"
      $env:TMP = $env:TEMP
      New-Item -ItemType Directory -Force $env:TEMP | Out-Null
      $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=9333"
      (Start-Process $exe -PassThru).Id | Set-Content $pidFile'
    ;;
  library)
    # The database is written with the app stopped, and the library is scanned at start.
    running=$(windows 'if (Trial) { "yes" }')
    stop
    paths=$(windows '
      $root
      $data')
    root=$(wslpath "$(sed -n 1p <<<"$paths")")
    database="$(wslpath "$(sed -n 2p <<<"$paths")")/shadow-plane.db"
    [ -f "$database" ] || { echo "No database yet: start the test app first" >&2; exit 1; }

    video="$root/library/Make Way/Make Way 2026.12.30 - 20.41.55.DVR.mp4"
    mkdir -p "$(dirname "$video")"
    [ -f "$video" ] || ffmpeg -hide_banner -loglevel error -f lavfi -i testsrc2=size=1280x720:rate=60 \
      -f lavfi -i sine=frequency=440 -t 20 -c:v libx264 -b:v 40M -c:a aac -pix_fmt yuv420p "$video"
    node -e '
      const { DatabaseSync } = require("node:sqlite");
      const db = new DatabaseSync(process.argv[1]);
      db.prepare("INSERT OR REPLACE INTO setting (key, value) VALUES (?, ?)").run("library", process.argv[2]);
    ' "$database" "$(wslpath -w "$root/library")"
    [ -z "$running" ] || exec bash scripts/trial.sh start
    ;;
  stop)
    stop
    ;;
  clean)
    stop
    windows '
      # WebView2 lets go of its files a moment after the app.
      Start-Sleep 2
      $data, "$env:LOCALAPPDATA\$id", "$root\temp", "$root\library", "$root\tauri.json" |
        Where-Object { Test-Path $_ } |
        Remove-Item -Recurse -Force
      cmdkey.exe "/delete:zipline.$id" | Out-Null
      exit 0'
    docker rm -f -v "$container" >/dev/null 2>&1 || true
    ;;
  *)
    echo "usage: scripts/trial.sh build|server|start|library|stop|clean" >&2
    exit 2
    ;;
esac
