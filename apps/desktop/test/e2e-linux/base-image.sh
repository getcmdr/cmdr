#!/usr/bin/env bash
# The E2E base image's name, and whether a registry holds it.
#
#   base-image.sh tag                 prints cmdr-e2e-base:<sha256[0..12] of Dockerfile.base>
#   base-image.sh lookup <registry>   prints `present`, `missing`, or `unclear` for that tag in,
#                                     say, ghcr.io/getcmdr, and why on stderr
#
# `e2e-linux.sh` tags, pulls, and builds the image by this name, and `ci.yml`'s `changes` job looks
# it up. One script, so the job that skips the build and the script that pulls can't disagree on
# the tag. The lookup asks as anyone may (the package is public), so it needs neither Docker nor a
# token, and works the same in a fork's run. Only a plain "yes" is `present`: a timeout, a refusal,
# or a private package is `unclear`, which callers treat as missing.
set -euo pipefail

DOCKERFILE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/docker/Dockerfile.base"

image_tag() {
    local hash
    if command -v sha256sum > /dev/null 2>&1; then
        hash=$(sha256sum < "$DOCKERFILE")
    else
        hash=$(shasum -a 256 < "$DOCKERFILE")
    fi
    echo "cmdr-e2e-base:${hash:0:12}"
}

lookup() {
    local image registry host repo url token status
    image=$(image_tag)
    # Registry paths must be lowercase, and a GitHub owner name may not be.
    registry=$(tr '[:upper:]' '[:lower:]' <<< "$1")
    host="${registry%%/*}"
    repo="${registry#*/}/${image%%:*}"
    url="https://$host/v2/$repo/manifests/${image##*:}"
    # A public package still wants a token, which the registry hands to anyone.
    if ! token=$(curl -fsS --max-time 10 "https://$host/token?scope=repository:$repo:pull" | jq -er .token); then
        echo "$host gave no token to read $repo" >&2
        echo unclear
        return
    fi
    if ! status=$(curl -sS --max-time 10 -o /dev/null -w '%{http_code}' -H "Authorization: Bearer $token" \
        -H 'Accept: application/vnd.oci.image.index.v1+json' \
        -H 'Accept: application/vnd.oci.image.manifest.v1+json' \
        -H 'Accept: application/vnd.docker.distribution.manifest.list.v2+json' \
        -H 'Accept: application/vnd.docker.distribution.manifest.v2+json' "$url"); then
        echo "$url didn't answer" >&2
        echo unclear
        return
    fi
    echo "$url answered $status" >&2
    case "$status" in
        200) echo present ;;
        404) echo missing ;;
        *) echo unclear ;;
    esac
}

case "${1:-}" in
    tag) image_tag ;;
    lookup) lookup "${2:?lookup needs a registry, like ghcr.io/getcmdr}" ;;
    *)
        echo "Usage: base-image.sh tag | lookup <registry>" >&2
        exit 2
        ;;
esac
