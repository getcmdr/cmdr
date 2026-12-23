# E2E Testing Container for Cmdr — the thin, fast-changing layer.
# This container provides a Linux environment for running Tauri E2E tests
# via tauri-playwright (Unix socket bridge to the real Tauri webview).
#
# All slow system setup (apt packages, Node, pnpm, Rust) is baked into the
# base image (`Dockerfile.base`), which `e2e-linux.sh` builds and tags as
# `cmdr-e2e-base:<content-hash>` and passes in via BASE_IMAGE. This file only
# adds the entrypoint, so it rebuilds in ~1 s on every run — entrypoint.sh
# edits propagate automatically, no --build needed.
#
# Two targets: `test` for the suites, and `i18n-shots` for the translator screenshots.

ARG BASE_IMAGE=cmdr-e2e-base:latest
FROM ${BASE_IMAGE} AS test

# Create working directory
WORKDIR /app

# Copy entrypoint script
COPY entrypoint.sh /entrypoint.sh
RUN chmod +x /entrypoint.sh

ENTRYPOINT ["/entrypoint.sh"]
CMD ["pnpm", "test:e2e"]

# The translator capture's layer: what a picture needs and a test doesn't. A target of its own, not
# lines in `Dockerfile.base`, so the test lane keeps its size and its fonts (a new default font would
# move every layout the specs measure). Docker's layer cache makes it free after the first run;
# `e2e-linux.sh --i18n-shots` builds it.
FROM test AS i18n-shots

# - fonts-adwaita-sans: GNOME's interface font, so a text takes the room it takes for a GNOME user.
#   GTK learns of it from the settings file below: no GNOME session runs here to say so.
# - fonts-noto-color-emoji: without it an emoji is an empty box.
# - tesseract-ocr: reads the finished pictures (`scripts/screenshot-ocr.ts`).
RUN apt-get update && apt-get install -y --no-install-recommends \
    fonts-adwaita-sans \
    fonts-noto-color-emoji \
    tesseract-ocr \
    tesseract-ocr-eng \
    && rm -rf /var/lib/apt/lists/*

RUN mkdir -p /etc/gtk-3.0 && printf '[Settings]\ngtk-font-name=Adwaita Sans 11\n' > /etc/gtk-3.0/settings.ini

COPY --chmod=755 launch-alone.sh /launch-alone.sh
