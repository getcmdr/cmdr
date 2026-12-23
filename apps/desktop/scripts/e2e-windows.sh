#!/usr/bin/env bash
# The Windows E2E smoke (task 54 of docs/specs/windows-port-plan.md): builds the E2E app, opens it
# on a fresh fixture tree, runs `test/e2e-playwright/smoke.spec.ts` against it, and checks that the
# app's last test (Quit from the menu bar) left it exited with code 0.
#
# Runs on Windows in Git Bash (the `e2e-windows-lane.yml` lane, or a desktop session on a real
# Windows machine). The suite reaches the app over loopback TCP there, since Windows has no Unix
# socket: the app reads `CMDR_PLAYWRIGHT_PORT` (`src-tauri/src/tauri_builder.rs`) and the specs
# the same variable (`test/e2e-playwright/fixtures.ts`).
#
# Usage, from apps/desktop:
#   ./scripts/e2e-windows.sh               build, then test
#   ./scripts/e2e-windows.sh --build-only
#   ./scripts/e2e-windows.sh --test-only   against the binary a build left
#
# Writes the app's output and its data dir to $CMDR_E2E_WINDOWS_OUT (default: the temp dir),
# which the lane uploads.

set -euo pipefail

cd "$(dirname "$0")/.."

TRIPLE=x86_64-pc-windows-msvc
# A lighter `e2e` (root `Cargo.toml`): the smoke wants a release-shaped app, never a fast one.
PROFILE=e2e-light
BINARY="../../target/$TRIPLE/$PROFILE/Cmdr.exe"
mode=all
case "${1:-}" in
  --build-only) mode="build" ;;
  --test-only) mode="test" ;;
  "") ;;
  *)
    echo "Unknown argument: $1 (want --build-only, --test-only, or nothing)" >&2
    exit 2
    ;;
esac

# Compiles everything below the app crate, so the CPU isn't idle while vite builds the frontend, which
# only the app crate embeds. Cargo has no way to say "all but this one" and keep this one's features, so
# this asks for the app itself with a `TAURI_CONFIG` its build script refuses, and `--keep-going` builds
# the rest. The failure is the plan: the app can't compile against a half-written frontend. The features
# are the ones the Tauri CLI passes, `custom-protocol` being its mark of a production build; should they
# ever differ, the real build below compiles these crates again, slower and still right.
build_below_the_app() {
  (cd src-tauri && TAURI_CONFIG='not JSON, on purpose' cargo build --keep-going --bins --target "$TRIPLE" \
    --profile "$PROFILE" --features playwright-e2e,tauri/custom-protocol) >"$1" 2>&1 || true
}

if [ "$mode" != test ]; then
  # CMDR_E2E_BUILD=1 bakes in what the E2E build carries (the dialog gallery); `playwright-e2e`
  # brings the plugin and its permissions. No `virtual-mtp`: the smoke opens no device.
  echo "Building the E2E app for $TRIPLE..."
  export CMDR_E2E_BUILD=1
  below_log="$(mktemp)"
  build_below_the_app "$below_log" &
  # What `beforeBuildCommand` runs (`tauri.conf.json`), which the build below then skips.
  go run scripts/download-llama-server.go
  pnpm build
  echo "The frontend is built; waiting for the crates below the app..."
  wait $!
  echo "Built $(grep -c 'Compiling' "$below_log" || true) crates below the app."
  pnpm tauri build --ci --no-bundle --target "$TRIPLE" --config '{"build":{"beforeBuildCommand":""}}' \
    -- --profile "$PROFILE" --features playwright-e2e
fi
[ "$mode" = build ] && exit 0

if [ ! -f "$BINARY" ]; then
  echo "No app binary at $BINARY; build it first (drop --test-only)." >&2
  exit 1
fi

# A free loopback port from the OS, for the MCP server and the Playwright plugin each.
free_port() {
  node -e "const s=require('net').createServer();s.listen(0,'127.0.0.1',()=>{console.log(s.address().port);s.close()})"
}

OUT="${CMDR_E2E_WINDOWS_OUT:-$(node -e "console.log(require('fs').realpathSync.native(require('os').tmpdir()))")/cmdr-e2e-windows-$$}"
mkdir -p "$OUT"
# One spelling for every path the app and the specs share: `C:/…`, never `C:\…` (Git Bash's cygpath).
if command -v cygpath >/dev/null; then OUT="$(cygpath -m "$OUT")"; fi
APP_LOG="$OUT/app.log"

# The same app-side switches the Linux and macOS harnesses set; keep them in step
# (`scripts/e2e-linux.sh`, `scripts/check/checks/e2e-playwright-app.go`).
export CMDR_E2E_MODE=1
export CMDR_E2E_ASK_CMDR_FAKE=1
export CMDR_E2E_ABOUT_VERDICT_PACE=0,held
export CMDR_E2E_WALK_THROTTLE_MS=100
export CMDR_MCP_ENABLED=true
CMDR_MCP_PORT="$(free_port)"
CMDR_PLAYWRIGHT_PORT="$(free_port)"
export CMDR_MCP_PORT CMDR_PLAYWRIGHT_PORT
export CMDR_DATA_DIR="$OUT/data"
mkdir -p "$CMDR_DATA_DIR"
# The smoke opens no MTP device, so the run makes no virtual device tree.
export CMDR_E2E_SKIP_MTP_FIXTURES=1
export CMDR_E2E_SHARD_KIND=smoke

# The UI language, before the app reads its settings: a runner with another locale would
# rewrite every asserted string otherwise.
pnpm exec tsx -e "import { pinUiLanguage } from './test/e2e-shared/pin-locale.js'; pinUiLanguage(process.env.CMDR_DATA_DIR)"

CMDR_E2E_START_PATH="$(pnpm exec tsx -e "import { createFixtures } from './test/e2e-shared/fixtures.js'; console.log(createFixtures())" | tail -1)"
export CMDR_E2E_START_PATH
echo "Fixtures at $CMDR_E2E_START_PATH, data at $CMDR_DATA_DIR, plugin on 127.0.0.1:$CMDR_PLAYWRIGHT_PORT, MCP on $CMDR_MCP_PORT"

echo "Starting the app..."
"$BINARY" >"$APP_LOG" 2>&1 &
APP_PID=$!
cleanup() {
  if kill -0 "$APP_PID" 2>/dev/null; then kill "$APP_PID" 2>/dev/null || true; fi
}
trap cleanup EXIT

# Probe the plugin's port until it accepts (a cold WebView2 start takes a few seconds), or the
# app exits first, or 60 s pass.
deadline=$((SECONDS + 60))
until (exec 3<>"/dev/tcp/127.0.0.1/$CMDR_PLAYWRIGHT_PORT") 2>/dev/null; do
  if ! kill -0 "$APP_PID" 2>/dev/null; then
    echo "::error::The app exited before its Playwright port opened. Its output:" >&2
    cat "$APP_LOG" >&2
    exit 1
  fi
  if [ "$SECONDS" -ge "$deadline" ]; then
    echo "::error::The app's Playwright port didn't open within 60 s. Its output:" >&2
    cat "$APP_LOG" >&2
    exit 1
  fi
  sleep 0.2
done
echo "The app is up (pid $APP_PID)."

set +e
pnpm exec playwright test --config test/e2e-playwright/playwright.config.ts --project=tauri
playwright_status=$?
set -e

# The last test picked Quit, so the app should be gone or going. A clean quit exits 0; a crash on
# the way out, or an app that ignored the pick, is the smoke's red too.
quit_status=0
deadline=$((SECONDS + 30))
while kill -0 "$APP_PID" 2>/dev/null && [ "$SECONDS" -lt "$deadline" ]; do sleep 0.2; done
if kill -0 "$APP_PID" 2>/dev/null; then
  echo "::error::The app was still running 30 s after the smoke's Quit."
  quit_status=1
else
  set +e
  wait "$APP_PID"
  exit_code=$?
  set -e
  if [ "$exit_code" -ne 0 ]; then
    echo "::error::The app exited with code $exit_code after Quit, not 0."
    quit_status=1
  else
    echo "The app quit cleanly (exit code 0)."
  fi
fi

# How deep the flows took the main thread's stack, out of Windows' 1 MB. Half is the most this
# release-shaped build may use: a person's machine adds what the smoke doesn't reach (shell
# extensions, input methods), and overflowing it ends the app. No line at all is red too, or the
# guard could go quiet unnoticed.
# The app writes them at debug (`src-tauri/src/ipc_dispatch.rs`), so only its log file has them: the
# terminal stays at info whatever `RUST_LOG` asks of one module.
STACK_LIMIT_KB=512
stack_status=0
stack_peaks="$(grep -oE 'main_stack_peak_kb=[0-9]+ of [0-9]+, seen after [A-Za-z0-9_:|-]+' "$CMDR_DATA_DIR/logs/cmdr.log" || true)"
stack_peak="$(tail -1 <<<"$stack_peaks" | sed -E 's/^main_stack_peak_kb=([0-9]+).*/\1/')"
echo "The main thread's stack, each time it went deeper:"
echo "$stack_peaks"
if [ -z "$stack_peak" ]; then
  echo "::error::The app logged no main-thread stack depth (ipc_dispatch.rs)."
  stack_status=1
elif [ "$stack_peak" -gt "$STACK_LIMIT_KB" ]; then
  echo "::error::The main thread's stack went $stack_peak KB deep, past $STACK_LIMIT_KB KB (docs/tooling/ci.md § Windows E2E smoke)."
  stack_status=1
fi

if [ "$playwright_status" -ne 0 ] || [ "$quit_status" -ne 0 ] || [ "$stack_status" -ne 0 ]; then
  echo "The app's output (also in $APP_LOG):"
  cat "$APP_LOG"
  exit 1
fi
