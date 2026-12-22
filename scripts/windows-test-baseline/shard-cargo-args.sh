#!/usr/bin/env bash
# Prints the cargo arguments that build one shard of the Windows CI test run (`windows-lane.yml`'s
# `tests` job, and `ci-upkeep.yml`'s job that warms its cache), one per line. Git Bash, from the repo
# root, after `scripts/check` was built there. `docs/tooling/ci.md` § Windows lane.
#
#   app      the app crate alone
#   crates   every other member
#
# ❗ `crates` edits the app's `Cargo.toml` in the throwaway checkout: it marks the app's library as
# having no tests. Cargo then has nothing of the app to build, yet the app stays selected, so every
# crate resolves the features it has in the whole-workspace lanes (and in the cached build). With
# `--exclude cmdr`, 200 dependencies would build again, with fewer features than anyone ships.
#
# `--tests` leaves the examples out: no test needs one, and clippy compiles them.
set -euo pipefail

shard="${1:-}"
manifest=apps/desktop/src-tauri/Cargo.toml
# Captured first, so a failing check runner stops this script.
printed="$(./scripts/check/check.exe --print-host-cargo-args | tr -d '\r')"
mapfile -t host <<<"$printed"

case "$shard" in
  app)
    # The host lanes' features, on the app alone.
    args=(--package cmdr)
    for i in "${!host[@]}"; do
      if [ "${host[$i]}" = --features ]; then args+=(--features "${host[$((i + 1))]}"); fi
    done
    ;;
  crates)
    args=("${host[@]}")
    if [ -z "${CI:-}" ]; then
      echo "The crates shard edits $manifest, so it only runs in CI." >&2
      exit 1
    fi
    after_name() { grep -A1 '^name = "cmdr_lib"$' "$manifest" | tail -1; }
    if [ "$(after_name)" != "test = false" ]; then sed -i 's/^name = "cmdr_lib"$/&\ntest = false/' "$manifest"; fi
    if [ "$(after_name)" != "test = false" ]; then
      echo "::error::Couldn't mark the app's library as having no tests in $manifest." >&2
      exit 1
    fi
    ;;
  *)
    echo "usage: shard-cargo-args.sh app|crates" >&2
    exit 2
    ;;
esac
printf '%s\n' "${args[@]}" --tests
