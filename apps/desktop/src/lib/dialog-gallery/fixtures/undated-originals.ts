/**
 * Fixtures for `undated-originals` (`#lib/file-operations/UndatedOriginalsDialog.svelte`): what a
 * finished move asks about the originals a device without dates kept.
 */

import type { UndatedOriginalsQuestion } from '#lib/file-operations/undated-originals.svelte.js'

export interface UndatedOriginalsFixture {
  question: UndatedOriginalsQuestion
}

function fixture(count: number, severalFolders = false): UndatedOriginalsFixture {
  return { question: { operationId: 'gallery-op', count, folderName: 'DCIM', severalFolders } }
}

export const undatedOriginalsFixtures: Record<string, UndatedOriginalsFixture> = {
  one: fixture(1),
  many: fixture(1_234),
  'several-folders': fixture(12, true),
}
