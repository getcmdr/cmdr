/**
 * Fixtures for `unopenable-archive` (`#lib/file-operations/UnopenableArchiveDialog.svelte`).
 *
 * A compress's question, before it packs anything, when Cmdr couldn't open its archive afterwards.
 * The limit picks the sentence that says why, and two flags add a line each: a zip would do, and
 * the originals stay though they were to move into the archive.
 */

import type { WriteUnopenableArchiveEvent } from '#lib/tauri-commands/index.js'

export interface UnopenableArchiveFixture {
  event: WriteUnopenableArchiveEvent
}

function fixture(
  archivePath: string,
  limit: WriteUnopenableArchiveEvent['limit'],
  max: number,
  over: Partial<Pick<WriteUnopenableArchiveEvent, 'canMakeZip' | 'originalsStay'>> = {},
): UnopenableArchiveFixture {
  return {
    event: {
      operationId: 'gallery-op',
      operationType: 'compress',
      archivePath,
      limit,
      max,
      canMakeZip: false,
      originalsStay: false,
      ...over,
    },
  }
}

export const unopenableArchiveFixtures: Record<string, UnopenableArchiveFixture | undefined> = {
  items: fixture('/Volumes/Testnas/Backups/projects.zip', 'items', 2_000_000),
  paths: fixture('/Volumes/Testnas/Backups/projects.zip', 'pathBytes', 268_435_456),
  'make-a-zip': fixture('/Users/me/Documents/projects.7z', 'listMemory', 1_073_741_824, { canMakeZip: true }),
  'originals-stay': fixture('/Users/me/Documents/projects.zip', 'items', 2_000_000, { originalsStay: true }),
}
