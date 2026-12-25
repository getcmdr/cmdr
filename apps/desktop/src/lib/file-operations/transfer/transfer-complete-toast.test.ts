import { describe, it, expect, beforeAll, afterAll, onTestFinished } from 'vitest'
import { withPlatform } from '#lib/platform/test-platform.js'
import {
  composeDurabilityUnconfirmedToast,
  composeTransferCompleteToast,
  composeTrashRefusedToast,
  planCompletionToasts,
} from './transfer-complete-toast'
import { _setLocaleForTests } from '#lib/intl/locale.js'
import type { AskedAboutArchive, LostMetadata, SkipReasonCount } from '#lib/ipc/bindings.js'

// The composer resolves its wording through `t()` (catalog + ICU), which reads
// the active locale. Pin en-US so these golden assertions are the parity net:
// the ICU-rendered output must equal the historic English copy byte-for-byte.
beforeAll(() => {
  _setLocaleForTests('en-US')
})
afterAll(() => {
  _setLocaleForTests(null)
})

describe('composeTransferCompleteToast', () => {
  it('says a synchronize synchronized, and never that it moved files or that a skipped one was there already', () => {
    const run = { operationType: 'sync' as const, filesProcessed: 4 }
    expect(composeTransferCompleteToast({ ...run, filesSkipped: 0 })).toBe('Synchronized 4 files')
    expect(composeTransferCompleteToast({ ...run, filesSkipped: 1 })).toBe('Synchronized 3 files, 1 skipped')
    expect(composeTransferCompleteToast({ ...run, filesSkipped: 4 })).toBe('Nothing synchronized, 4 skipped')
  })

  describe('a synchronize run that kept something under a new name (#2350)', () => {
    const run = {
      operationType: 'sync' as const,
      filesProcessed: 5,
      filesSkipped: 0,
      keptAside: [{ path: '/nas/photos', keptAt: '/nas/photos (recovered)', reason: 'leftOfReplaced' as const }],
    }
    const LINE = '/nas/photos is replaced. What stayed of the old one is now at /nas/photos (recovered).'

    it('says where it is on a line of its own', () => {
      expect(composeTransferCompleteToast(run)).toBe(`Synchronized 5 files\n${LINE}`)
    })

    it('speaks even where a plain success wouldn’t, since nothing else on screen says it', () => {
      const plan = planCompletionToasts(run, { keptOpen: true, doneToasts: false })
      expect(plan.message).toContain(LINE)
      expect(plan.level).toBe('info')
    })

    it('speaks beside the warning about an item out of reach, which doesn’t say it', () => {
      const unreached = { itemCount: 1, named: [{ name: 'café.txt', folderName: 'photos' }] }
      const outOfReach = { unreached, namesTaken: null, foldersKept: 0, skippedFiles: 1 }
      const plan = planCompletionToasts(
        { ...run, filesProcessed: 1, filesSkipped: 1, outOfReach },
        { keptOpen: false, doneToasts: true },
      )
      expect(plan.message).toContain(LINE)
      expect(plan.outOfReach).not.toBeNull()
    })
  })

  describe('why a synchronize run skipped things (#2289)', () => {
    const run = { operationType: 'sync' as const, filesProcessed: 5 }

    it('gives each reason a counted line under the total', () => {
      const skipReasons: SkipReasonCount[] = [
        { reason: 'nameRefused', count: 1 },
        { reason: 'targetChanged', count: 1 },
      ]
      expect(composeTransferCompleteToast({ ...run, filesSkipped: 2, skipReasons })).toBe(
        [
          'Synchronized 3 files, 2 skipped',
          '1 item changed since the review.',
          'Skipped 1 item because of a name the destination can’t store.',
        ].join('\n'),
      )
    })

    it('counts a change on either side as one reason, since the person hears the same thing', () => {
      const skipReasons: SkipReasonCount[] = [
        { reason: 'drift', count: 1 },
        { reason: 'targetChanged', count: 2 },
      ]
      expect(composeTransferCompleteToast({ ...run, filesSkipped: 3, skipReasons })).toBe(
        'Synchronized 2 files, 3 skipped\n3 items changed since the review.',
      )
    })

    it('stays a short list with every reason at once', () => {
      const skipReasons: SkipReasonCount[] = [
        { reason: 'noContent', count: 2 },
        { reason: 'linkNotHeld', count: 5 },
        { reason: 'brokenLink', count: 3 },
        { reason: 'dirNotEmpty', count: 1 },
        { reason: 'targetChanged', count: 1_200 },
        { reason: 'nameRefused', count: 2 },
        { reason: 'drift', count: 34 },
        { reason: 'unverifiablePrecondition', count: 2 },
      ]
      const toast = composeTransferCompleteToast({ ...run, filesProcessed: 1_252, filesSkipped: 1_249, skipReasons })
      expect(toast.split('\n')).toEqual([
        'Synchronized 3 files, 1,249 skipped',
        '1,234 items changed since the review.',
        'Cmdr couldn’t check 2 items.',
        '1 folder still holds items.',
        'Skipped 2 items because of names the destination can’t store.',
        'Skipped 3 items because of broken symbolic links.',
        'Skipped 5 items because the destination can’t hold links.',
        'Skipped 2 items because of symbolic links or special files with no contents to copy.',
      ])
    })
  })

  it('says a zip edit is done, and never that it moved files', () => {
    expect(composeTransferCompleteToast({ operationType: 'archive_edit', filesProcessed: 4, filesSkipped: 0 })).toBe(
      'Done',
    )
  })

  // #1843: a FAT or exFAT drive.
  it('says how many links a drive that can’t hold them did without', () => {
    const copied = (count: number) =>
      composeTransferCompleteToast({
        operationType: 'copy',
        filesProcessed: 4 + count,
        filesSkipped: count,
        fileCount: 0,
        folderCount: 1,
        topLevelSkipped: { files: 0, folders: 0 },
        skipReasons: [{ reason: 'linkNotHeld', count }],
      })
    expect(copied(1)).toBe('Copied 1 folder.\nSkipped 1 item because the destination can’t hold links.')
    expect(copied(3)).toBe('Copied 1 folder.\nSkipped 3 items because the destination can’t hold links.')
  })

  it('says a link that goes in circles was left out, never that it was already at the target (#2339)', () => {
    const skipReasons = (count: number): SkipReasonCount[] => [{ reason: 'linkLoop', count }]
    const input = { filesProcessed: 3, filesSkipped: 1, fileCount: 0, folderCount: 1, skipReasons: skipReasons(1) }
    expect(composeTransferCompleteToast({ operationType: 'move', ...input })).toBe(
      'Moved 1 folder.\nSkipped 1 link that leads back to a folder it’s in.',
    )
    const two = { ...input, filesSkipped: 2, skipReasons: skipReasons(2) }
    expect(composeTransferCompleteToast({ operationType: 'copy', ...two }).split('\n')[1]).toBe(
      'Skipped 2 links that lead back to folders they’re in.',
    )
  })

  it('says only once that Locked items stayed, and still counts a clash beside them (#2339)', () => {
    const input = { filesProcessed: 5, filesSkipped: 3, fileCount: 1, folderCount: 1 }
    const locked = {
      operationType: 'move' as const,
      ...input,
      lockedKept: { skipped: 1, systemLocked: 0 },
      skipReasons: [{ reason: 'locked', count: 3 }] satisfies SkipReasonCount[],
    }
    const said = composeTransferCompleteToast(locked)
    expect(said).toBe('Moved 1 file and 1 folder. 1 locked item stayed where it was.')
    expect(composeTransferCompleteToast({ ...locked, filesProcessed: 6, filesSkipped: 4 })).toContain(
      'skipped 1 file (already at the target)',
    )
  })

  it('says an item stayed because another picked one stands where it would land (#2454)', () => {
    const skipReasons = (count: number): SkipReasonCount[] => [{ reason: 'alsoPicked', count }]
    const input = { filesProcessed: 3, filesSkipped: 1, fileCount: 1, folderCount: 1, skipReasons: skipReasons(1) }
    const said = composeTransferCompleteToast({ operationType: 'copy', ...input })
    expect(said.split('\n')[1]).toBe('Skipped 1 item because it would have replaced another item you picked.')
    expect(said).not.toContain('already')
    const two = { ...input, filesSkipped: 2, skipReasons: skipReasons(2) }
    expect(composeTransferCompleteToast({ operationType: 'move', ...two }).split('\n')[1]).toBe(
      'Skipped 2 items because they would have replaced other items you picked.',
    )
  })

  it('says a link to what it would have replaced stayed, never that it was already at the target (#2436)', () => {
    const skipReasons = (count: number): SkipReasonCount[] => [{ reason: 'linkToDestination', count }]
    const input = { filesProcessed: 3, filesSkipped: 1, fileCount: 0, folderCount: 1, skipReasons: skipReasons(1) }
    const said = composeTransferCompleteToast({ operationType: 'move', ...input })
    expect(said.split('\n')[1]).toBe('Skipped 1 item because of a symbolic link to what it would have replaced.')
    expect(said).not.toContain('already')
    const two = { ...input, filesSkipped: 2, skipReasons: skipReasons(2) }
    expect(composeTransferCompleteToast({ operationType: 'copy', ...two }).split('\n')[1]).toBe(
      'Skipped 2 items because of symbolic links to what they would have replaced.',
    )
  })

  describe('broken links on their way to a place that can’t hold links (#2287)', () => {
    const links = (count: number): SkipReasonCount[] => [{ reason: 'brokenLink', count }]
    const ONE_LINK = 'Skipped 1 item because of a broken symbolic link.'
    const TWO_LINKS = 'Skipped 2 items because of broken symbolic links.'

    it('says a picked link was left out, never that it was already at the target', () => {
      const picked = { filesProcessed: 3, filesSkipped: 1, fileCount: 3, folderCount: 0, skipReasons: links(1) }
      const topLevelSkipped = { files: 1, folders: 0 }
      expect(composeTransferCompleteToast({ operationType: 'copy', ...picked, topLevelSkipped })).toBe(
        `Copied 2 files.\n${ONE_LINK}`,
      )
      expect(composeTransferCompleteToast({ operationType: 'move', ...picked, topLevelSkipped })).toBe(
        `Moved 2 files.\n${ONE_LINK}`,
      )
    })

    it('counts a folder that arrived around a link inside it, and the file beside it', () => {
      expect(
        composeTransferCompleteToast({
          operationType: 'copy',
          filesProcessed: 6,
          filesSkipped: 2,
          fileCount: 1,
          folderCount: 1,
          topLevelSkipped: { files: 0, folders: 0 },
          skipReasons: links(2),
        }),
      ).toBe(`Copied 1 file and 1 folder.\n${TWO_LINKS}`)
    })

    it('keeps the files that were already there apart from the links', () => {
      const mixed = { operationType: 'copy' as const, filesProcessed: 6, filesSkipped: 3, skipReasons: links(1) }
      expect(
        composeTransferCompleteToast({
          ...mixed,
          fileCount: 6,
          folderCount: 0,
          topLevelSkipped: { files: 3, folders: 0 },
        }),
      ).toBe(`Copied 3 files, skipped 2 files (already at the target).\n${ONE_LINK}`)
      expect(composeTransferCompleteToast(mixed)).toBe(
        `Copy complete: copied 3, skipped 2. All 5 of your selected files are now at the target.\n${ONE_LINK}`,
      )
    })

    it('says nothing was copied when a link was all there was', () => {
      const alone = { filesProcessed: 1, filesSkipped: 1, skipReasons: links(1) }
      expect(
        composeTransferCompleteToast({
          operationType: 'copy',
          ...alone,
          fileCount: 1,
          folderCount: 0,
          topLevelSkipped: { files: 1, folders: 0 },
        }),
      ).toBe(`Nothing copied\n${ONE_LINK}`)
      expect(composeTransferCompleteToast({ operationType: 'move', ...alone })).toBe(`Nothing moved\n${ONE_LINK}`)
    })

    it('speaks even when the person turned off toasts for clean completions, but not over a dialog that says it', () => {
      const input = { operationType: 'copy' as const, filesProcessed: 3, filesSkipped: 1, skipReasons: links(1) }
      expect(planCompletionToasts(input, { keptOpen: false, doneToasts: false }).message).toContain(ONE_LINK)
      expect(planCompletionToasts(input, { keptOpen: true, doneToasts: true }).message).toBeNull()
    })
  })

  describe('copy with selection split (fileCount / folderCount available)', () => {
    it('files only, all copied', () => {
      expect(
        composeTransferCompleteToast({
          operationType: 'copy',
          filesProcessed: 2,
          filesSkipped: 0,
          fileCount: 2,
          folderCount: 0,
        }),
      ).toBe('Copied 2 files.')
    })

    it('reads as an ordinary copy when the item was duplicated in place', () => {
      // Copying an item into the folder it already lives in duplicates it under
      // a free ` (N)` name. That never enters the skip or conflict counters
      // (pinned backend-side in `self_collision_tests.rs`), so the toast is the
      // plain one. Without this, a future counter change could quietly turn a
      // duplicate into "Copied 0 files."
      expect(
        composeTransferCompleteToast({
          operationType: 'copy',
          filesProcessed: 1,
          filesSkipped: 0,
          fileCount: 1,
          folderCount: 0,
        }),
      ).toBe('Copied 1 file.')
      expect(
        composeTransferCompleteToast({
          operationType: 'copy',
          filesProcessed: 12,
          filesSkipped: 0,
          fileCount: 12,
          folderCount: 0,
        }),
      ).toBe('Copied 12 files.')
    })

    it('single file, all copied', () => {
      expect(
        composeTransferCompleteToast({
          operationType: 'copy',
          filesProcessed: 1,
          filesSkipped: 0,
          fileCount: 1,
          folderCount: 0,
        }),
      ).toBe('Copied 1 file.')
    })

    it('folders only, all copied', () => {
      expect(
        composeTransferCompleteToast({
          operationType: 'copy',
          filesProcessed: 10,
          filesSkipped: 0,
          fileCount: 0,
          folderCount: 3,
        }),
      ).toBe('Copied 3 folders.')
    })

    it('single folder, all copied', () => {
      expect(
        composeTransferCompleteToast({
          operationType: 'copy',
          filesProcessed: 4,
          filesSkipped: 0,
          fileCount: 0,
          folderCount: 1,
        }),
      ).toBe('Copied 1 folder.')
    })

    it('mixed files and folders, all copied', () => {
      expect(
        composeTransferCompleteToast({
          operationType: 'copy',
          filesProcessed: 7,
          filesSkipped: 0,
          fileCount: 2,
          folderCount: 1,
        }),
      ).toBe('Copied 2 files and 1 folder.')
    })

    it('the canonical "1 file and 3 folders" example', () => {
      expect(
        composeTransferCompleteToast({
          operationType: 'copy',
          filesProcessed: 99,
          filesSkipped: 0,
          fileCount: 1,
          folderCount: 3,
        }),
      ).toBe('Copied 1 file and 3 folders.')
    })

    it('omits the zero file part', () => {
      // Never "0 files and 3 folders".
      expect(
        composeTransferCompleteToast({
          operationType: 'copy',
          filesProcessed: 5,
          filesSkipped: 0,
          fileCount: 0,
          folderCount: 3,
        }),
      ).toBe('Copied 3 folders.')
    })
  })

  describe('move with selection split', () => {
    it('the canonical "Moved 1 file and 3 folders" example', () => {
      expect(
        composeTransferCompleteToast({
          operationType: 'move',
          filesProcessed: 50,
          filesSkipped: 0,
          fileCount: 1,
          folderCount: 3,
        }),
      ).toBe('Moved 1 file and 3 folders.')
    })

    it('mixed files and folders, all moved', () => {
      expect(
        composeTransferCompleteToast({
          operationType: 'move',
          filesProcessed: 9,
          filesSkipped: 0,
          fileCount: 2,
          folderCount: 1,
        }),
      ).toBe('Moved 2 files and 1 folder.')
    })
  })

  describe('selection split with skipped files (skips are file-level; folders always merge)', () => {
    it('mixed: some files skipped, folder merged', () => {
      // Selected 2 files + 1 folder; 1 file skipped. The folder always merges.
      expect(
        composeTransferCompleteToast({
          operationType: 'move',
          filesProcessed: 8,
          filesSkipped: 1,
          fileCount: 2,
          folderCount: 1,
        }),
      ).toBe('Moved 1 file and 1 folder, skipped 1 file (already at the target).')
    })

    it('all selected files skipped, folder still merged', () => {
      // Selected 2 files + 1 folder; both files skipped. The folder merges.
      expect(
        composeTransferCompleteToast({
          operationType: 'move',
          filesProcessed: 6,
          filesSkipped: 2,
          fileCount: 2,
          folderCount: 1,
        }),
      ).toBe('Moved 1 folder, skipped 2 files (already at the target).')
    })

    it('files-only selection, all skipped', () => {
      expect(
        composeTransferCompleteToast({
          operationType: 'copy',
          filesProcessed: 3,
          filesSkipped: 3,
          fileCount: 3,
          folderCount: 0,
        }),
      ).toBe('Copy complete: skipped all 3 files (already at the target), nothing was copied.')
    })

    it('files-only selection, single file skipped', () => {
      expect(
        composeTransferCompleteToast({
          operationType: 'copy',
          filesProcessed: 1,
          filesSkipped: 1,
          fileCount: 1,
          folderCount: 0,
        }),
      ).toBe('Copy complete: file already at the target, not copied.')
    })

    it('mixed copy with a single skipped file uses singular noun', () => {
      expect(
        composeTransferCompleteToast({
          operationType: 'copy',
          filesProcessed: 5,
          filesSkipped: 1,
          fileCount: 2,
          folderCount: 1,
        }),
      ).toBe('Copied 1 file and 1 folder, skipped 1 file (already at the target).')
    })
  })

  // The engine that can tell a top-level skip from a nested one says so, and
  // then each selection count is reduced only by its own kind. Without this the
  // leaf count eats top-level items that actually landed.
  describe('selection split when the engine reports the selection`s own skips', () => {
    it('a nested skip leaves the top-level file it used to eat', () => {
      // Selected `readme.txt` + `only-in-source.txt` + `docs/`. Skip All keeps
      // the clashing readme plus two files inside docs/: 3 leaves skipped, but
      // only ONE of the things the user picked.
      expect(
        composeTransferCompleteToast({
          operationType: 'copy',
          filesProcessed: 5,
          filesSkipped: 3,
          fileCount: 2,
          folderCount: 1,
          topLevelSkipped: { files: 1, folders: 0 },
        }),
      ).toBe('Copied 1 file and 1 folder, skipped 3 files (already at the target).')
    })

    it('a skipped folder is not reported as copied', () => {
      // A folder landing on a same-named file is refused, so nothing arrived.
      expect(
        composeTransferCompleteToast({
          operationType: 'copy',
          filesProcessed: 1,
          filesSkipped: 1,
          fileCount: 0,
          folderCount: 1,
          topLevelSkipped: { files: 0, folders: 1 },
        }),
      ).toBe('Copy complete: file already at the target, not copied.')
    })

    it('a folder whose child was skipped still counts as copied', () => {
      // One refused child doesn't make the folder a skip: it partly arrived.
      expect(
        composeTransferCompleteToast({
          operationType: 'copy',
          filesProcessed: 3,
          filesSkipped: 1,
          fileCount: 0,
          folderCount: 1,
          topLevelSkipped: { files: 0, folders: 0 },
        }),
      ).toBe('Copied 1 folder, skipped 1 file (already at the target).')
    })

    it('reporting no top-level skips keeps every selected item in the phrase', () => {
      // The counterweight to the fallback: an engine that reports `0/0` means
      // "nothing you picked was skipped", and must NOT have `filesSkipped`
      // subtracted from its files the way an engine that stays silent does.
      expect(
        composeTransferCompleteToast({
          operationType: 'move',
          filesProcessed: 8,
          filesSkipped: 2,
          fileCount: 2,
          folderCount: 1,
          topLevelSkipped: { files: 0, folders: 0 },
        }),
      ).toBe('Moved 2 files and 1 folder, skipped 2 files (already at the target).')
    })

    it('every selected item skipped collapses to the flat wording', () => {
      expect(
        composeTransferCompleteToast({
          operationType: 'copy',
          filesProcessed: 4,
          filesSkipped: 4,
          fileCount: 1,
          folderCount: 1,
          topLevelSkipped: { files: 1, folders: 1 },
        }),
      ).toBe('Copy complete: skipped all 4 files (already at the target), nothing was copied.')
    })
  })

  describe('copy fallback (no selection counts — clipboard paste)', () => {
    it('all copied, multi-file', () => {
      expect(composeTransferCompleteToast({ operationType: 'copy', filesProcessed: 5, filesSkipped: 0 })).toBe(
        'Copy complete: copied 5 files.',
      )
    })

    it('all copied, single file', () => {
      expect(composeTransferCompleteToast({ operationType: 'copy', filesProcessed: 1, filesSkipped: 0 })).toBe(
        'Copy complete: copied 1 file.',
      )
    })

    it('all skipped, multi-file', () => {
      expect(composeTransferCompleteToast({ operationType: 'copy', filesProcessed: 5, filesSkipped: 5 })).toBe(
        'Copy complete: skipped all 5 files (already at the target), nothing was copied.',
      )
    })

    it('all skipped, single file', () => {
      expect(composeTransferCompleteToast({ operationType: 'copy', filesProcessed: 1, filesSkipped: 1 })).toBe(
        'Copy complete: file already at the target, not copied.',
      )
    })

    it('mixed: some copied, some skipped', () => {
      expect(composeTransferCompleteToast({ operationType: 'copy', filesProcessed: 5, filesSkipped: 2 })).toBe(
        'Copy complete: copied 3, skipped 2. All 5 of your selected files are now at the target.',
      )
    })
  })

  describe('move fallback (no selection counts — clipboard paste)', () => {
    it('all moved, multi-file', () => {
      expect(composeTransferCompleteToast({ operationType: 'move', filesProcessed: 5, filesSkipped: 0 })).toBe(
        'Move complete: moved 5 files.',
      )
    })

    it('all moved, single file', () => {
      expect(composeTransferCompleteToast({ operationType: 'move', filesProcessed: 1, filesSkipped: 0 })).toBe(
        'Move complete: moved 1 file.',
      )
    })

    it('all skipped, multi-file', () => {
      expect(composeTransferCompleteToast({ operationType: 'move', filesProcessed: 5, filesSkipped: 5 })).toBe(
        'Move complete: skipped all 5 files (already at the target), nothing was moved.',
      )
    })

    it('all skipped, single file', () => {
      expect(composeTransferCompleteToast({ operationType: 'move', filesProcessed: 1, filesSkipped: 1 })).toBe(
        'Move complete: file already at the target, not moved.',
      )
    })

    it('mixed: phrased as "already at target", not "now at target"', () => {
      expect(composeTransferCompleteToast({ operationType: 'move', filesProcessed: 5, filesSkipped: 2 })).toBe(
        'Move complete: moved 3, skipped 2. 2 files were already at the target.',
      )
    })

    it('mixed with single skipped file uses singular "was"', () => {
      expect(composeTransferCompleteToast({ operationType: 'move', filesProcessed: 4, filesSkipped: 1 })).toBe(
        'Move complete: moved 3, skipped 1. 1 file was already at the target.',
      )
    })
  })

  describe('trash and delete (no skip concept, no split)', () => {
    it('trash says items without the counts', () => {
      expect(composeTransferCompleteToast({ operationType: 'trash', filesProcessed: 3, filesSkipped: 0 })).toBe(
        'Moved 3 items to trash',
      )
    })

    it('trash, single file', () => {
      expect(composeTransferCompleteToast({ operationType: 'trash', filesProcessed: 1, filesSkipped: 0 })).toBe(
        'Moved 1 item to trash',
      )
    })

    it('trash ignores selection counts that don’t add up', () => {
      expect(
        composeTransferCompleteToast({
          operationType: 'trash',
          filesProcessed: 3,
          filesSkipped: 0,
          fileCount: 1,
          folderCount: 1,
        }),
      ).toBe('Moved 3 items to trash')
    })

    it('delete uses historic short wording', () => {
      expect(composeTransferCompleteToast({ operationType: 'delete', filesProcessed: 3, filesSkipped: 0 })).toBe(
        'Delete complete: 3 files',
      )
    })

    it('delete, single file', () => {
      expect(composeTransferCompleteToast({ operationType: 'delete', filesProcessed: 1, filesSkipped: 0 })).toBe(
        'Delete complete: 1 file',
      )
    })
  })

  describe('what a move left behind in the source', () => {
    // A cross-filesystem move never copies what turned up in the source after
    // the scan, so it leaves those files alone. The toast has to say so: the
    // move succeeded, and part of what the user was looking at is still there.
    it('names the folder and counts what stayed', () => {
      expect(
        composeTransferCompleteToast({
          operationType: 'move',
          filesProcessed: 4,
          filesSkipped: 0,
          fileCount: 0,
          folderCount: 1,
          appearedDuringMove: {
            itemCount: 2,
            changedCount: 0,
            unprovenCount: 0,
            notHeldCount: 0,
            streamsKeptCount: 0,
            archiveUnconfirmed: false,
            folderName: 'Work',
            folderCount: 1,
          },
        }),
      ).toBe('Moved 1 folder. 2 items appeared in “Work” during the move and stay there.')
    })

    it('reads naturally for a single item', () => {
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
            notHeldCount: 0,
            streamsKeptCount: 0,
            archiveUnconfirmed: false,
            folderName: 'Work',
            folderCount: 1,
          },
        }),
      ).toBe('Moved 1 folder. 1 item appeared in “Work” during the move and stays there.')
    })

    it('names only the first folder when several kept something', () => {
      expect(
        composeTransferCompleteToast({
          operationType: 'move',
          filesProcessed: 9,
          filesSkipped: 0,
          fileCount: 0,
          folderCount: 3,
          appearedDuringMove: {
            itemCount: 5,
            changedCount: 0,
            unprovenCount: 0,
            notHeldCount: 0,
            streamsKeptCount: 0,
            archiveUnconfirmed: false,
            folderName: 'Work',
            folderCount: 2,
          },
        }),
      ).toBe('Moved 3 folders. 5 items appeared in “Work” and other source folders during the move and stay there.')
    })

    it('counts originals that changed after their copy, which stay where they were', () => {
      // Someone saved over a file after Cmdr copied it, so the destination has the
      // old version and the source keeps the new one.
      expect(
        composeTransferCompleteToast({
          operationType: 'move',
          filesProcessed: 4,
          filesSkipped: 0,
          fileCount: 0,
          folderCount: 1,
          appearedDuringMove: {
            itemCount: 0,
            changedCount: 2,
            unprovenCount: 0,
            notHeldCount: 0,
            streamsKeptCount: 0,
            archiveUnconfirmed: false,
            folderName: 'Work',
            folderCount: 1,
          },
        }),
      ).toBe('Moved 1 folder. 2 items changed during the move and stay where they are, in “Work”.')
    })

    it('says both when items appeared and others changed', () => {
      expect(
        composeTransferCompleteToast({
          operationType: 'move',
          filesProcessed: 9,
          filesSkipped: 0,
          fileCount: 0,
          folderCount: 3,
          appearedDuringMove: {
            itemCount: 1,
            changedCount: 1,
            unprovenCount: 0,
            notHeldCount: 0,
            streamsKeptCount: 0,
            archiveUnconfirmed: false,
            folderName: 'Work',
            folderCount: 2,
          },
        }),
      ).toBe(
        'Moved 3 folders. 1 item appeared in “Work” and other source folders during the move and stays there. ' +
          '1 item changed during the move and stays where it is, in “Work” and other source folders.',
      )
    })

    it('says nothing when the move took everything', () => {
      expect(
        composeTransferCompleteToast({
          operationType: 'move',
          filesProcessed: 4,
          filesSkipped: 0,
          fileCount: 0,
          folderCount: 1,
          appearedDuringMove: null,
        }),
      ).toBe('Moved 1 folder.')
    })
  })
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

  // #1841: a FAT or exFAT stick holds a file's own bytes alone.
  it('names other apps’ data a stick couldn’t hold', () => {
    expect(copiedTo([{ class: 'alternateStreams', itemCount: 2 }])).toBe(
      'Copied 214 files. This destination can’t store some details, so they stayed behind: extra data from other apps (alternate data streams).',
    )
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

describe('the note about Locked items a move left where they were', () => {
  const moved = (lockedKept: { skipped: number; systemLocked: number } | null) =>
    composeTransferCompleteToast({
      operationType: 'move',
      filesProcessed: 3,
      filesSkipped: 0,
      fileCount: 3,
      folderCount: 0,
      lockedKept,
    })

  it('says how many Locked items the person chose to leave', () => {
    expect(moved({ skipped: 2, systemLocked: 0 })).toBe('Moved 3 files. 2 locked items stayed where they were.')
    expect(moved({ skipped: 1, systemLocked: 0 })).toBe('Moved 3 files. 1 locked item stayed where it was.')
  })

  it('says how many items macOS keeps locked', () => {
    expect(moved({ skipped: 0, systemLocked: 1 })).toBe(
      'Moved 3 files. 1 item is locked by macOS, so it stayed where it was.',
    )
  })

  it('says both when both stayed', () => {
    expect(moved({ skipped: 2, systemLocked: 3 })).toBe(
      'Moved 3 files. 2 locked items stayed where they were. 3 items are locked by macOS, so they stayed where they were.',
    )
  })

  it('says nothing more when nothing stayed', () => {
    expect(moved(null)).toBe('Moved 3 files.')
  })
})

describe('composeTrashRefusedToast', () => {
  // The sentence is the error dialog's own, so a partial trash and a fully
  // refused one explain themselves identically.
  it('names how many items stayed behind on Windows, naming the Recycle Bin', () => {
    onTestFinished(withPlatform('windows'))
    expect(composeTrashRefusedToast({ itemCount: 1, reason: 'notPermitted' })).toBe(
      'Windows wouldn’t let Cmdr touch 1 item.',
    )
    expect(composeTrashRefusedToast({ itemCount: 3, reason: 'noTrashForVolume' })).toBe(
      'Windows couldn’t find a Recycle Bin for 3 items.',
    )
    expect(composeTrashRefusedToast({ itemCount: 2, reason: 'other' })).toBe(
      'Windows wouldn’t move 2 items to the Recycle Bin.',
    )
  })

  it('names how many items stayed behind on Linux, with Cmdr as the subject', () => {
    onTestFinished(withPlatform('linux'))
    expect(composeTrashRefusedToast({ itemCount: 1, reason: 'notPermitted' })).toBe(
      'Cmdr wasn’t allowed to touch 1 item.',
    )
    expect(composeTrashRefusedToast({ itemCount: 3, reason: 'noTrashForVolume' })).toBe(
      'Cmdr couldn’t find a trash for 3 items.',
    )
    expect(composeTrashRefusedToast({ itemCount: 2, reason: 'other' })).toBe('Cmdr couldn’t move 2 items to the trash.')
  })

  it('names how many items stayed behind, worded by the reason', () => {
    onTestFinished(withPlatform('macos'))
    expect(composeTrashRefusedToast({ itemCount: 1, reason: 'notPermitted' })).toBe(
      'macOS wouldn’t let Cmdr touch 1 item.',
    )
    expect(composeTrashRefusedToast({ itemCount: 3, reason: 'noTrashForVolume' })).toBe(
      'macOS couldn’t find a trash for 3 items.',
    )
    expect(composeTrashRefusedToast({ itemCount: 2, reason: 'other' })).toBe(
      'macOS wouldn’t move 2 items to the trash.',
    )
  })

  it('says nothing when the trash took everything', () => {
    expect(composeTrashRefusedToast(null)).toBeNull()
    expect(composeTrashRefusedToast(undefined)).toBeNull()
    expect(composeTrashRefusedToast({ itemCount: 0, reason: 'other' })).toBeNull()
  })
})

describe('composeDurabilityUnconfirmedToast', () => {
  it('names the drive the copies went to', () => {
    expect(composeDurabilityUnconfirmedToast({ volumeName: 'Backup' })).toBe(
      'Cmdr couldn’t confirm the copies are fully written to Backup. If the drive was unplugged or is failing, check them before you rely on them.',
    )
  })

  it('says “the disk” when the drive’s name isn’t known', () => {
    expect(composeDurabilityUnconfirmedToast({ volumeName: null })).toContain('fully written to the drive.')
  })

  it('says nothing when the flush confirmed everything', () => {
    expect(composeDurabilityUnconfirmedToast(null)).toBeNull()
    expect(composeDurabilityUnconfirmedToast(undefined)).toBeNull()
  })
})

describe('a delete or trash whose items were already gone', () => {
  const allGone = { itemCount: 1, totalCount: 1, name: 'song.m4a' }

  it('says nothing about a finished delete when every item was already gone', () => {
    const plan = planCompletionToasts(
      { operationType: 'delete', filesProcessed: 0, filesSkipped: 0, alreadyGone: allGone },
      { keptOpen: false, doneToasts: true },
    )
    expect(plan.message).toBeNull()
  })

  it('says nothing about a trash when every item was already gone', () => {
    const plan = planCompletionToasts(
      { operationType: 'trash', filesProcessed: 0, filesSkipped: 0, alreadyGone: allGone },
      { keptOpen: false, doneToasts: true },
    )
    expect(plan.message).toBeNull()
  })

  it('still confirms what it deleted when only some items were gone', () => {
    const plan = planCompletionToasts(
      {
        operationType: 'delete',
        filesProcessed: 1,
        filesSkipped: 0,
        alreadyGone: { itemCount: 1, totalCount: 2, name: 'gone.txt' },
      },
      { keptOpen: false, doneToasts: true },
    )
    expect(plan.message).toBe('Delete complete: 1 file')
  })
})

describe('with the done notifications turned off', () => {
  const off = { keptOpen: false, doneToasts: false }

  it('says nothing about a clean copy, move, or delete', () => {
    const copy = planCompletionToasts(
      { operationType: 'copy', filesProcessed: 2, filesSkipped: 0, fileCount: 2, folderCount: 0 },
      off,
    )
    const trash = planCompletionToasts({ operationType: 'trash', filesProcessed: 1, filesSkipped: 0 }, off)
    const del = planCompletionToasts({ operationType: 'delete', filesProcessed: 3, filesSkipped: 0 }, off)
    expect([copy.message, trash.message, del.message]).toEqual([null, null, null])
  })

  it('still speaks when every item was skipped, since nothing happened', () => {
    const plan = planCompletionToasts(
      { operationType: 'copy', filesProcessed: 2, filesSkipped: 2, fileCount: 2, folderCount: 0 },
      off,
    )
    expect(plan.level).toBe('info')
    expect(plan.message).not.toBeNull()
  })

  it('still speaks when the toast carries more than the counts', () => {
    const plan = planCompletionToasts(
      { operationType: 'move', filesProcessed: 1, filesSkipped: 0, lockedKept: { skipped: 1, systemLocked: 0 } },
      off,
    )
    expect(plan.message).not.toBeNull()
  })

  it('still warns about a partial trash and an unconfirmed copy', () => {
    const trash = planCompletionToasts(
      { operationType: 'trash', filesProcessed: 2, filesSkipped: 0, refused: { itemCount: 1, reason: 'other' } },
      off,
    )
    expect(trash.message).not.toBeNull()
    expect(trash.refused).not.toBeNull()
    const copy = planCompletionToasts(
      { operationType: 'copy', filesProcessed: 1, filesSkipped: 0, durabilityUnconfirmed: { volumeName: null } },
      off,
    )
    expect(copy.durability).not.toBeNull()
  })
})

describe('a Change attributes run', () => {
  const skips = {
    notOwner: 2,
    noAccess: 0,
    locked: 0,
    readOnlyVolume: 0,
    link: 0,
    otherDrive: 0,
    unreadable: 0,
    vanished: 0,
    notFullyApplied: 0,
    unavailable: 0,
    other: 0,
  }

  it('says what changed in its own words, never a copy or move verb', () => {
    expect(
      composeTransferCompleteToast({
        operationType: 'attributes',
        filesProcessed: 4,
        filesSkipped: 0,
        fileCount: 2,
        folderCount: 1,
      }),
    ).toBe('Changed the attributes of 4 items.')
  })

  it('adds why some items stayed as they were', () => {
    expect(
      composeTransferCompleteToast({
        operationType: 'attributes',
        filesProcessed: 4,
        filesSkipped: 2,
        attributeSkips: skips,
      }),
    ).toBe('Changed the attributes of 2 items. You don’t own 2 of these, so they stayed as they were.')
  })

  it('speaks about its skips with the done notifications off, and on a done state kept open', () => {
    const input = { operationType: 'attributes' as const, filesProcessed: 4, filesSkipped: 2, attributeSkips: skips }
    expect(planCompletionToasts(input, { keptOpen: false, doneToasts: false }).message).not.toBeNull()
    expect(planCompletionToasts(input, { keptOpen: true, doneToasts: true }).message).toBeNull()
  })
})

describe('a compress that left items out', () => {
  const compressed = (over: Partial<Parameters<typeof planCompletionToasts>[0]>) =>
    planCompletionToasts(
      { operationType: 'compress', filesProcessed: 4, filesSkipped: 0, fileCount: 0, folderCount: 1, ...over },
      { keptOpen: false, doneToasts: true },
    )

  it('says the archive is missing them, names them, and warns', () => {
    const plan = compressed({ filesSkipped: 1, leftOut: { itemCount: 1, names: ['latest'], reason: 'links' } })
    expect(plan.message).toBe(
      'Compressed 1 folder. 1 item isn’t in the archive: latest. Cmdr doesn’t put links into archives.',
    )
    expect(plan.level).toBe('warn')
  })

  it('names the first few and counts the rest', () => {
    const plan = compressed({
      filesSkipped: 1204,
      leftOut: { itemCount: 1204, names: ['a', 'b', 'c'], reason: 'linksAndSpecialFiles' },
    })
    expect(plan.message).toBe(
      'Compressed 1 folder. 1,204 items aren’t in the archive: a, b, c, and 1,201 more. Cmdr doesn’t put links or special files into archives.',
    )
  })

  it('gives no reason when there isn’t one for all of them', () => {
    const plan = compressed({ filesSkipped: 2, leftOut: { itemCount: 2, names: ['a', 'b'], reason: 'other' } })
    expect(plan.message).toBe('Compressed 1 folder. 2 items aren’t in the archive: a and b.')
  })

  it('counts only the picked items that went in', () => {
    const leftOut = { itemCount: 1, names: ['pipe'], reason: 'specialFiles' as const }
    const topLevelSkipped = { files: 1, folders: 0 }
    expect(compressed({ fileCount: 2, folderCount: 0, filesSkipped: 1, topLevelSkipped, leftOut }).message).toBe(
      'Compressed 1 file. 1 item isn’t in the archive: pipe. Cmdr doesn’t put special files into archives.',
    )
    expect(compressed({ fileCount: 1, folderCount: 0, filesSkipped: 1, topLevelSkipped, leftOut }).message).toBe(
      '1 item isn’t in the archive: pipe. Cmdr doesn’t put special files into archives.',
    )
  })

  it('still speaks with the done notifications off, and leaves it to a done state kept open', () => {
    const input = {
      operationType: 'compress' as const,
      filesProcessed: 4,
      filesSkipped: 1,
      leftOut: { itemCount: 1, names: ['latest'], reason: 'links' as const },
    }
    expect(planCompletionToasts(input, { keptOpen: false, doneToasts: false }).message).not.toBeNull()
    expect(planCompletionToasts(input, { keptOpen: true, doneToasts: true }).message).toBeNull()
  })
})

describe('a move to trash', () => {
  const trashed = (filesProcessed: number, fileCount?: number, folderCount?: number) =>
    composeTransferCompleteToast({ operationType: 'trash', filesProcessed, filesSkipped: 0, fileCount, folderCount })

  it('says how many files and folders went', () => {
    expect(trashed(1, 1, 0)).toBe('Moved 1 file to trash')
    expect(trashed(1, 0, 1)).toBe('Moved 1 folder to trash')
    expect(trashed(2, 1, 1)).toBe('Moved 1 file and 1 folder to trash')
  })

  it('says items when it can’t tell which', () => {
    expect(trashed(2)).toBe('Moved 2 items to trash')
    // The OS refused one of the three: a file or the folder.
    expect(trashed(2, 2, 1)).toBe('Moved 2 items to trash')
    // Refused or not, every one was a folder.
    expect(trashed(2, 0, 3)).toBe('Moved 2 folders to trash')
  })
})

describe('a compress that asked about its archive', () => {
  const compressed = (askedAboutArchive: AskedAboutArchive, context = { keptOpen: false, doneToasts: true }) =>
    planCompletionToasts(
      {
        operationType: 'compress',
        filesProcessed: 4,
        filesSkipped: 0,
        fileCount: 0,
        folderCount: 1,
        askedAboutArchive,
      },
      context,
    )

  it('reminds the person that Cmdr can’t open it, calmly, since they said yes to that', () => {
    const plan = compressed({ kind: 'madeAnyway' })
    expect(plan.message).toBe('Compressed 1 folder. Cmdr can’t open this archive, but other apps may.')
    expect(plan.level).toBe('info')
  })

  it('names the zip made in place of a 7z', () => {
    const plan = compressed({ kind: 'madeZip', path: '/Backups/Photos (1).zip' })
    expect(plan.message).toBe('Compressed 1 folder. The archive is a zip: Photos (1).zip.')
  })

  it('still speaks with the done notifications off, and leaves it to a done state kept open', () => {
    expect(compressed({ kind: 'madeAnyway' }, { keptOpen: false, doneToasts: false }).message).not.toBeNull()
    expect(compressed({ kind: 'madeAnyway' }, { keptOpen: true, doneToasts: true }).message).toBeNull()
  })
})
