#!/bin/bash
# Refuses an AppImage that carries a library Cmdr can't hand out. What it looks for and why:
# `scripts/linux-package/main.go`.
#
# Usage: ./scripts/linux-package.sh vet-appimage Cmdr_X.Y.Z_aarch64.AppImage...
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# Built, then run from the caller's directory, so relative paths mean what they say.
BIN="$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/linux-package.XXXXXX")/linux-package"
(cd "${ROOT}/scripts/linux-package" && go build -o "$BIN" .)
exec "$BIN" "$@"
