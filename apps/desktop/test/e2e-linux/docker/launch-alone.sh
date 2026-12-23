#!/bin/sh
# Launches the app for the translator capture without the container's own bind mounts, which its
# volume list would show as drives: /app, /target, and the three files Docker mounts into /etc.
# The rest of the container keeps them, so the capture script goes on reading /app. Needs a
# privileged container. It execs all the way down: the caller's child IS the app, to signal and reap.
#
# Usage: APP_BINARY=/target/…/Cmdr launch-alone.sh [args]

set -e

if [ "$1" != "--alone" ]; then
    mkdir -p /opt/cmdr
    cp -u "$APP_BINARY" /opt/cmdr/Cmdr
    exec unshare --mount "$0" --alone "$@"
fi

shift
cd /
umount -l /etc/hosts /etc/hostname /etc/resolv.conf /app /target
exec /opt/cmdr/Cmdr "$@"
