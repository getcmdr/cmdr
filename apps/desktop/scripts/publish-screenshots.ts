#!/usr/bin/env node
/**
 * Copies a system's own translator pictures from this checkout into the machine-wide store
 * (`screenshot-store.ts`), after a green capture. The macOS run publishes as its last step; a
 * containerized one can't see the main clone from inside, so its launcher does it here.
 *
 * Usage: node scripts/publish-screenshots.ts linux
 */

import { join } from 'node:path'
import { SUPPLEMENT_PLATFORMS } from './capture-platforms.ts'
import { SCREENSHOTS_REL_DIR, publishScreenshots, screenshotStoreDir } from './screenshot-store.ts'
import { repoRoots } from './i18n-repo-lib.ts'

const [id] = process.argv.slice(2)
if (!SUPPLEMENT_PLATFORMS.some((platform) => platform.id === id)) {
  throw new Error(`name the system whose pictures to publish: ${SUPPLEMENT_PLATFORMS.map((p) => p.id).join(', ')}`)
}
const published = publishScreenshots(
  join(repoRoots().repoRoot, SCREENSHOTS_REL_DIR, id),
  join(screenshotStoreDir(), id),
)
if (published > 0) console.log(`Copied ${String(published)} ${id} screenshot(s) into the main clone's store.`)
