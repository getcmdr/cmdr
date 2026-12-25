#!/usr/bin/env bash
# Prints the cargo arguments that build one shard of the Windows CI test run (`windows-lane.yml`'s
# `tests` job, and `ci-upkeep.yml`'s job that warms its cache), one per line. Git Bash, from the repo
# root, after `scripts/check` was built there. `docs/tooling/ci.md` § Windows lane.
#
#   app      the app crate alone
#   crates   every other member
#
# ❗ Both edit the app's `Cargo.toml` in the throwaway checkout, so they only run in CI
# (`scripts/check/leave-out-app-targets.sh`, which the Linux jobs share). Each leaves the app's executable
# out. `crates` leaves the app's library out too. Cargo then has nothing of the app to build, yet the app
# stays selected, so every crate resolves the features it has in the whole-workspace lanes (and in the
# cached build). With `--exclude cmdr`, 200 dependencies would build again, with fewer features than anyone
# ships.
#
# `--tests` leaves the examples out: no test needs one, and clippy compiles them.
set -euo pipefail

shard="${1:-}"
# Captured first, so a failing check runner stops this script.
printed="$(./scripts/check/check.exe --print-host-cargo-args | tr -d '\r')"
mapfile -t host <<<"$printed"

leave_out=./scripts/check/leave-out-app-targets.sh

case "$shard" in
  app)
    "$leave_out" Cmdr
    # The host lanes' features, on the app alone.
    args=(--package cmdr)
    for i in "${!host[@]}"; do
      if [ "${host[$i]}" = --features ]; then args+=(--features "${host[$((i + 1))]}"); fi
    done
    ;;
  crates)
    "$leave_out" Cmdr cmdr_lib
    args=("${host[@]}")
    ;;
  *)
    echo "usage: shard-cargo-args.sh app|crates" >&2
    exit 2
    ;;
esac
printf '%s\n' "${args[@]}" --tests
