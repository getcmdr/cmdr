#!/bin/bash
# Lands this worktree's branch on `main` through CI: push, PR, wait for `CI OK`, fast-forward
# `main`, sync local `main`. Safe to re-run at any stage. Docs: `scripts/land/CLAUDE.md`.
#
# Usage: pnpm land [-no-wait] [-squash [-m MESSAGE]] [-record N]
#        pnpm land rulesets [-apply]
#        pnpm land eta
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${ROOT}/scripts/land"
# Build, then exec the binary, so the land IS this process and a signal to it (pnpm's SIGTERM,
# a kill) reaches it. Under `go run` it was a child the signal missed, which kept polling and
# acting (DETAILS § Decision: one land per branch). The binary lives in this worktree's own git
# dir, so worktrees never build over each other's, and it goes with the worktree. Go's build
# cache keeps a rebuild of unchanged sources quick, and `-trimpath` lets a new worktree share it.
# Building to a temp name and renaming keeps a land that starts during another's build from
# running half a file.
BIN_DIR="$(git -C "${ROOT}" rev-parse --absolute-git-dir)/cmdr-land"
mkdir -p "${BIN_DIR}"
go build -trimpath -o "${BIN_DIR}/cmdr-land.$$" .
mv -f "${BIN_DIR}/cmdr-land.$$" "${BIN_DIR}/cmdr-land"
exec "${BIN_DIR}/cmdr-land" -root "${ROOT}" "$@"
