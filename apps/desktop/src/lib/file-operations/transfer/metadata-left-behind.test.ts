import { describe, it, expect, beforeAll, afterAll, onTestFinished } from 'vitest'
import { withPlatform } from '#lib/platform/test-platform.js'
import { composeTransferCompleteToast } from './transfer-complete-toast'
import { _setLocaleForTests } from '#lib/intl/locale.js'
import type { LostMetadata } from '#lib/ipc/bindings.js'

beforeAll(() => {
  _setLocaleForTests('en-US')
})
afterAll(() => {
  _setLocaleForTests(null)
})

describe('the note about metadata the destination couldn’t keep', () => {
  // The shape: one calm sentence after the outcome, naming the classes in an
  // "and" list after a colon (an "or" inside a negation read stiff in fr, hu,
  // and nl), never the counts.
  const copiedTo = (classes: LostMetadata[] | null) =>
    composeTransferCompleteToast({
      operationType: 'copy',
      filesProcessed: 214,
      filesSkipped: 0,
      fileCount: 214,
      folderCount: 0,
      metadataLeftBehind: classes === null ? null : { classes },
    })

  it('names the one class that stayed behind after the outcome', () => {
    onTestFinished(withPlatform('macos'))
    expect(copiedTo([{ class: 'extendedAttributes', itemCount: 3 }])).toBe(
      'Copied 214 files. This destination can’t store some details, so they stayed behind: Finder tags.',
    )
  })

  it('names extended attributes in each OS’s words', () => {
    // What a Windows copy loses under this name came from a Mac, so it's the Mac's word there too.
    const expected = { macos: 'Finder tags', windows: 'Finder tags', linux: 'Extended attributes' } as const
    for (const platform of ['macos', 'windows', 'linux'] as const) {
      const restore = withPlatform(platform)
      try {
        expect(copiedTo([{ class: 'extendedAttributes', itemCount: 3 }]), platform).toBe(
          `Copied 214 files. This destination can’t store some details, so they stayed behind: ${expected[platform]}.`,
        )
      } finally {
        restore()
      }
    }
  })

  it('lists several classes the way the UI language says "and"', () => {
    onTestFinished(withPlatform('macos'))
    expect(
      copiedTo([
        { class: 'creationDates', itemCount: 214 },
        { class: 'extendedAttributes', itemCount: 3 },
      ]),
    ).toBe(
      'Copied 214 files. This destination can’t store some details, so they stayed behind: creation dates and Finder tags.',
    )
  })

  it('says after a move that the moved items lost them, since no original is left to look at', () => {
    onTestFinished(withPlatform('macos'))
    const movedTo = (classes: LostMetadata[]) =>
      composeTransferCompleteToast({
        operationType: 'move',
        filesProcessed: 214,
        filesSkipped: 0,
        fileCount: 214,
        folderCount: 0,
        metadataLeftBehind: { classes },
      })
    expect(movedTo([{ class: 'extendedAttributes', itemCount: 3 }])).toBe(
      'Moved 214 files. This destination can’t store some details, so the moved items no longer have them: Finder tags.',
    )
    expect(
      movedTo([
        { class: 'creationDates', itemCount: 214 },
        { class: 'extendedAttributes', itemCount: 3 },
      ]),
    ).toBe(
      'Moved 214 files. This destination can’t store some details, so the moved items no longer have them: creation dates and Finder tags.',
    )
  })

  it('says nothing more when nothing stayed behind', () => {
    expect(copiedTo(null)).toBe('Copied 214 files.')
  })

  // #1841 and #2321: a FAT stick has no place for it, and Cmdr sends it to no server, though many could
  // store it. So it's never the destination that "can't".
  it('says that other apps’ data wasn’t copied, in a sentence of its own', () => {
    onTestFinished(withPlatform('macos'))
    expect(copiedTo([{ class: 'alternateStreams', itemCount: 2 }])).toBe(
      'Copied 214 files. Extra data from other apps (alternate data streams) wasn’t copied.',
    )
    expect(
      copiedTo([
        { class: 'extendedAttributes', itemCount: 1 },
        { class: 'alternateStreams', itemCount: 2 },
      ]),
    ).toBe(
      'Copied 214 files. This destination can’t store some details, so they stayed behind: Finder tags. Extra data from other apps (alternate data streams) wasn’t copied.',
    )
  })

  it('says after a move that the moved items lack other apps’ data', () => {
    const lost: LostMetadata[] = [{ class: 'alternateStreams', itemCount: 2 }]
    const moved = { filesProcessed: 2, filesSkipped: 0, fileCount: 2, folderCount: 0 }
    expect(
      composeTransferCompleteToast({ operationType: 'move', ...moved, metadataLeftBehind: { classes: lost } }),
    ).toBe(
      'Moved 2 files. Extra data from other apps (alternate data streams) wasn’t copied, so the moved items no longer have it.',
    )
  })

  it('gives it a line of its own after a synchronize, whose outcome ends without a period', () => {
    const toast = composeTransferCompleteToast({
      operationType: 'sync',
      filesProcessed: 3,
      filesSkipped: 0,
      metadataLeftBehind: { classes: [{ class: 'alternateStreams', itemCount: 2 }] },
    })
    const [outcome, ...lines] = toast.split('\n')
    expect(outcome).not.toContain('alternate data streams')
    expect(lines).toEqual(['Extra data from other apps (alternate data streams) wasn’t copied.'])
  })

  it('follows what a move left in the source', () => {
    expect(
      composeTransferCompleteToast({
        operationType: 'move',
        filesProcessed: 4,
        filesSkipped: 0,
        fileCount: 0,
        folderCount: 1,
        appearedDuringMove: {
          itemCount: 1,
          changedCount: 0,
          unprovenCount: 0,
          undatedCount: 0,
          notHeldCount: 0,
          streamsKeptCount: 0,
          archiveUnconfirmed: false,
          folderName: 'Work',
          folderCount: 1,
        },
        metadataLeftBehind: { classes: [{ class: 'folderDates', itemCount: 1 }] },
      }),
    ).toBe(
      'Moved 1 folder. 1 item appeared in “Work” during the move and stays there. This destination can’t store some details, so the moved items no longer have them: folder dates.',
    )
  })
})
