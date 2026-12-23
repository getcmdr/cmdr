# shellcheck shell=bash
# The translator screenshots of the Linux app: `scripts/i18n-capture.ts`, the Mac capture's own
# orchestrator, in a container on the binary `e2e-linux.sh` built. Sourced by `e2e-linux.sh`, never
# run on its own; it expects the caller's BASE_IMAGE, DOCKER_DIR, REPO_ROOT, the volume names,
# DOCKER_TAURI_BINARY, and log_info. No fixture stacks: no surface dials a server.
#
# The container IS the clean machine, so each flag keeps something of the host, or of chance, out of
# the pictures:
#   --hostname            no machine name
#   --tmpfs /sys/bus      no USB device of the host: only the virtual phone the app registers itself
#   --privileged          lets docker/launch-alone.sh hide the container's bind mounts from the app
#   TZ, XDG_CURRENT_DESKTOP, GDK_SCALE   the clock's zone, GNOME's words and menus, a 2x display
#   CMDR_E2E_STEADY_FIXTURES   the same file tree, paths and dates included, on every run

photograph_for_translators() {
    local SHOTS_IMAGE_NAME="cmdr-e2e-i18n-shots"
    docker build -t "$SHOTS_IMAGE_NAME" --target i18n-shots --build-arg BASE_IMAGE="$BASE_IMAGE" \
        -f "$DOCKER_DIR/Dockerfile" "$DOCKER_DIR"
    log_info "Photographing the app for translators..."
    docker run --rm \
        --hostname cmdr \
        --privileged \
        --tmpfs /sys/bus \
        -v "$REPO_ROOT:/app" \
        -v "$TARGET_VOLUME:/target" \
        -v "$ROOT_NODE_MODULES_VOLUME:/app/node_modules" \
        -v "$DESKTOP_NODE_MODULES_VOLUME:/app/apps/desktop/node_modules" \
        -v "$DESKTOP_SVELTEKIT_VOLUME:/app/apps/desktop/.svelte-kit" \
        -w /app/apps/desktop \
        -e APP_BINARY="$DOCKER_TAURI_BINARY" \
        -e TAURI_BINARY=/launch-alone.sh \
        -e TZ=UTC \
        -e XDG_CURRENT_DESKTOP=GNOME \
        -e GDK_SCALE=2 \
        -e XVFB_SCREEN=3840x2160x24 \
        -e CMDR_E2E_STEADY_FIXTURES=1 \
        "$SHOTS_IMAGE_NAME" \
        bash -c '
            # The container writes as root; hand the results to whoever owns the checkout.
            trap "chown -R $(stat -c %u:%g /app/package.json) src/lib/intl/messages/screenshots" EXIT
            mkdir -p /sys/bus/usb/devices
            node scripts/i18n-capture.ts
        '
}
