#!/usr/bin/env bash
# Checks an edit that touches only docs, in seconds: formatting, then every check such an edit can
# break. It needs no `node_modules`, so it works in a light worktree (`new-worktree.sh --light`).
#
# Usage: ./scripts/check-docs.sh          format the changed docs, then check
#        ./scripts/check-docs.sh --ci     change nothing, fail on unformatted docs
#
# CI runs this same script in the light lane's place when a PR is docs-only (`ci.yml`'s `docs-checks`
# step, on a checkout that holds little more than the docs). Which files count as docs is `ci.yml`'s
# `beyond-docs` filter, and `ci-coverage` rule 10 fails when a check that reads one of them is
# missing here. Anything beyond docs: `pnpm check --fast`. `docs/tooling/ci.md` § The docs-only fast path.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

DOCS_CHECKS=docs-reachable,docs-dead-links,docs-section-refs,docs-table-hygiene,docs-link-text,claude-md-details-sibling,claude-md-length,copy-language-count

ci=no
case "${1:-}" in
  --ci) ci=yes ;;
  '') ;;
  *) sed -n '2,/^set -euo/{/^set -euo/d;s/^# \{0,1\}//;p;}' "$0" >&2; exit 2 ;;
esac

# CI's prebuilt check runner and oxfmt (`.github/actions/docs-check-tools`); empty off CI.
tools="${CMDR_DOCS_TOOLS:-}"

# oxfmt from the first of: CI's tools, this worktree, the main clone. A copy of another version than
# the lockfile's would format differently, so it doesn't count.
find_oxfmt() {
  local want main dir
  want=$(sed -n 's/^  oxfmt@\([0-9][0-9.]*\).*/\1/p' pnpm-lock.yaml | head -n 1)
  main=$(cd "$(git rev-parse --git-common-dir)/.." && pwd)
  for dir in ${tools:+"$tools/node_modules/oxfmt"} "$ROOT/node_modules/oxfmt" "$main/node_modules/oxfmt"; do
    if [ -f "$dir/bin/oxfmt" ] && grep -q "\"version\": \"$want\"" "$dir/package.json"; then
      printf '%s\n' "$dir/bin/oxfmt"
      return
    fi
  done
  echo "check-docs: no oxfmt $want here or in the main clone; run \`pnpm install\`, then try again" >&2
  return 1
}

format_docs() {
  local oxfmt
  oxfmt=$(find_oxfmt) || return 1
  if [ "$ci" = yes ]; then
    node "$oxfmt" --check . || {
      echo "Unformatted docs: run ./scripts/check-docs.sh and commit what it changes."
      return 1
    }
    return
  fi
  # What this branch and the working tree change, new files included.
  local base files=()
  base=$(git merge-base origin/main HEAD 2>/dev/null) || base=HEAD
  while IFS= read -r -d '' f; do
    [ -f "$f" ] && files+=("$f")
  done < <(git diff -z --name-only "$base" -- '*.md'; git ls-files -z --others --exclude-standard -- '*.md')
  [ ${#files[@]} -eq 0 ] || node "$oxfmt" "${files[@]}"
}

run_checks() {
  if [ -n "$tools" ]; then
    "$tools/check" --ci --check "$DOCS_CHECKS"
  elif [ "$ci" = yes ]; then
    ./scripts/check.sh --ci --check "$DOCS_CHECKS"
  else
    ./scripts/check.sh --exact --check "$DOCS_CHECKS"
  fi
}

# Formatting first, since it may rewrite what the checks read; in CI it can't, so they overlap.
status=0
if [ "$ci" = yes ]; then
  format_docs &
  run_checks || status=1
  wait $! || status=1
else
  format_docs || status=1
  run_checks || status=1
fi
exit $status
