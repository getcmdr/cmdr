#!/bin/bash
# Builds the browser demo's engines (`crates/cmdr-demo`) into a `.wasm` plus its
# ES-module JS glue, by default into `crates/cmdr-demo/pkg/` (gitignored). What it does,
# step by step: `scripts/build-demo-wasm/main.go`. The crate and its JS API:
# `crates/cmdr-demo/DETAILS.md`.
#
# Usage: ./scripts/build-demo-wasm.sh [-out DIR] [-smoke]
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${ROOT}/scripts/build-demo-wasm"
exec go run . -root "${ROOT}" "$@"
