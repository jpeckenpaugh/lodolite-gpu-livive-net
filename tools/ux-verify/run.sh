#!/bin/sh
# Run the local panel UX/behaviour verification harness.
#
#   sh tools/ux-verify/run.sh
#
# Starts a local HTTP server for the committed panel and a headless Chrome,
# drives the page over the DevTools Protocol, and exits nonzero if any check
# fails. Screenshots and results.json go to OUT (a temp directory by default).
#
# This is a local tool, not a CI gate. See tools/ux-verify/README.md.
#
# Environment overrides:
#   ROOT    repo root (default: two levels above this script)
#   PORT    local HTTP port (default: an ephemeral free port)
#   CHROME  browser binary (default: common macOS/Linux Chrome/Chromium paths)
#   OUT     screenshot/results directory (default: a temp directory)
#   PROFILE Chrome user-data directory (default: a temp directory, removed)

set -eu

fail() { printf 'ux-verify: %s\n' "$*" >&2; exit 1; }

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
ROOT="${ROOT:-$(CDPATH= cd -- "$SCRIPT_DIR/../.." && pwd)}"
DRIVER="$SCRIPT_DIR/drive.mjs"

[ -f "$ROOT/index.html" ] || fail "no panel at $ROOT (set ROOT=/path/to/repo)"
[ -f "$ROOT/web/manifest.json" ] || fail "missing $ROOT/web/manifest.json (set ROOT=/path/to/repo)"
[ -f "$ROOT/web/lodolite_gpu_web.wasm" ] || fail "missing committed wasm in $ROOT/web"
[ -f "$DRIVER" ] || fail "missing $DRIVER"

command -v python3 >/dev/null 2>&1 || fail "python3 is required (local HTTP server)"
command -v node >/dev/null 2>&1 || fail "node 22+ is required (built-in WebSocket)"
node -e 'if (typeof WebSocket !== "function") process.exit(1)' \
  || fail "node 22+ with built-in WebSocket is required"
command -v curl >/dev/null 2>&1 || fail "curl is required for readiness checks"

# Resolve Chrome: explicit CHROME wins, then the documented macOS bundles,
# then common Linux names on PATH.
if [ -z "${CHROME:-}" ]; then
  for candidate in \
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" \
    "/Applications/Chromium.app/Contents/MacOS/Chromium"; do
    if [ -x "$candidate" ]; then CHROME="$candidate"; break; fi
  done
fi
if [ -z "${CHROME:-}" ]; then
  for candidate in google-chrome google-chrome-stable chromium chromium-browser; do
    if command -v "$candidate" >/dev/null 2>&1; then
      CHROME=$(command -v "$candidate")
      break
    fi
  done
fi
[ -n "${CHROME:-}" ] && [ -x "$CHROME" ] \
  || fail "Chrome/Chromium not found (set CHROME=/path/to/browser)"

# Pick a free ephemeral port unless the caller supplied one. A tiny bind/close
# race is acceptable here: if the port is taken by the time the server starts,
# the readiness check below fails loudly instead of silently testing another
# page.
if [ -z "${PORT:-}" ]; then
  PORT=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1]); s.close()') \
    || fail "could not allocate a free port (set PORT=...)"
fi
case "$PORT" in
  *[!0-9]*|'') fail "PORT must be a number, got '$PORT'" ;;
esac

OUT="${OUT:-$(mktemp -d "${TMPDIR:-/tmp}/lodolite-ux-verify-shots.XXXXXX")}"
PROFILE="${PROFILE:-$(mktemp -d "${TMPDIR:-/tmp}/lodolite-ux-verify-profile.XXXXXX")}"
RUNTIME=$(mktemp -d "${TMPDIR:-/tmp}/lodolite-ux-verify-run.XXXXXX") || exit 1
mkdir -p "$OUT" "$PROFILE"
BASE="http://127.0.0.1:$PORT"

SERVER_PID=""
CHROME_PID=""
cleanup() {
  if [ -n "$CHROME_PID" ]; then
    kill "$CHROME_PID" 2>/dev/null || true
    wait "$CHROME_PID" 2>/dev/null || true
  fi
  if [ -n "$SERVER_PID" ]; then
    kill "$SERVER_PID" 2>/dev/null || true
    wait "$SERVER_PID" 2>/dev/null || true
  fi
  rm -rf "$RUNTIME" "$PROFILE"
}
trap cleanup EXIT INT TERM HUP

printf 'ux-verify: root=%s\n' "$ROOT"
printf 'ux-verify: serving %s on %s\n' "$ROOT" "$BASE"
( cd "$ROOT" && exec python3 -m http.server "$PORT" --bind 127.0.0.1 ) \
  >"$RUNTIME/http.log" 2>&1 &
SERVER_PID=$!

ready=0
i=0
while [ "$i" -lt 100 ]; do
  if curl -fsS -o /dev/null "$BASE/" 2>/dev/null; then ready=1; break; fi
  i=$((i + 1))
  sleep 0.1
done
[ "$ready" = "1" ] || fail "local server did not answer on $BASE (see $RUNTIME/http.log)"

printf 'ux-verify: launching headless Chrome\n'
"$CHROME" --headless=new --disable-gpu --no-sandbox --hide-scrollbars \
  --no-first-run --no-default-browser-check --remote-debugging-port=0 \
  --user-data-dir="$PROFILE" about:blank >"$RUNTIME/chrome.log" 2>&1 &
CHROME_PID=$!

cdp_ready=0
i=0
while [ "$i" -lt 150 ]; do
  if [ -s "$PROFILE/DevToolsActivePort" ]; then cdp_ready=1; break; fi
  i=$((i + 1))
  sleep 0.1
done
if [ "$cdp_ready" != "1" ]; then
  sed 's/^/ux-verify: chrome: /' "$RUNTIME/chrome.log" >&2 || true
  fail "Chrome DevTools endpoint did not start"
fi
CDP_PORT=$(head -n 1 "$PROFILE/DevToolsActivePort")
[ -n "$CDP_PORT" ] || fail "could not read the Chrome DevTools port"

i=0
api_ready=0
while [ "$i" -lt 100 ]; do
  if curl -fsS -o /dev/null "http://127.0.0.1:$CDP_PORT/json/version" 2>/dev/null; then
    api_ready=1
    break
  fi
  i=$((i + 1))
  sleep 0.1
done
[ "$api_ready" = "1" ] || fail "Chrome DevTools API did not answer on port $CDP_PORT"

printf 'ux-verify: running checks (CDP port %s, output %s)\n' "$CDP_PORT" "$OUT"
status=0
CDP_PORT="$CDP_PORT" BASE="$BASE" OUT="$OUT" node "$DRIVER" || status=$?

printf 'ux-verify: screenshots and results.json in %s\n' "$OUT"
exit "$status"
