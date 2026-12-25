/**
 * What a refused trash says, and when it offers Full Disk Access as the next step.
 *
 * The offer is the delicate part: too eager and Cmdr blames a permission for every
 * failure until people stop reading it; too shy and the one user who needed the hint
 * gets "try again" under a folded disclosure, which is the report that started this.
 */
import { describe, it, expect, beforeEach, afterEach, vi, onTestFinished } from 'vitest'
import { withPlatform } from '#lib/platform/test-platform.js'
import { withCapabilities } from '#lib/platform/test-platform.js'
import { _setLocaleForTests } from '#lib/intl/locale.js'
import type { TrashRefusalKind } from '#lib/ipc/bindings.js'

// `vi.hoisted`, because the mock factories below are hoisted above this file's imports
// and run while another module is still loading: a plain `const` is still in its TDZ then.
const { fdaIsMissing } = vi.hoisted(() => ({
  fdaIsMissing: vi.fn<() => boolean>(() => false),
}))

vi.hoisted(() => vi.stubGlobal('__CMDR_CAPABILITIES__', { fullDiskAccess: true }))
vi.mock('#lib/onboarding/fda-status.svelte.js', () => ({
  fdaIsMissing: () => fdaIsMissing(),
}))
// The commands whose every key the user removed; the rest keep their real live keys.
const unbound = vi.hoisted(() => new Set<string>())
vi.mock(import('#lib/shortcuts/shortcuts-store.js'), async (importOriginal) => {
  const actual = await importOriginal()
  return { ...actual, getLiveShortcuts: (id: string) => (unbound.has(id) ? [] : actual.getLiveShortcuts(id)) }
})

import { composeTrashRefusedToast } from './transfer-complete-toast'
import { getUserFriendlyMessage, offersRetry } from './transfer-error-messages'
import { mayBeAPermissionGrantAway } from './trash-refused-messages'

const ALL_REASONS: TrashRefusalKind[] = [
  'notPermitted',
  'locked',
  'folderNotWritable',
  'ownedByAnotherUser',
  'trashNotWritable',
  'inUse',
  'noTrashForVolume',
  'pastBinLimit',
  'binRefused',
  'nameNotRecyclable',
  'cloudDriveRefused',
  'finderNotAllowed',
  'other',
]

function refused(reason: TrashRefusalKind, itemCount = 7, onlineOnly = false) {
  return getUserFriendlyMessage({ type: 'trash_refused', itemCount, reason, message: 'os words', onlineOnly }, 'trash')
}

describe('a refused trash', () => {
  beforeEach(() => {
    _setLocaleForTests('en-US')
    withCapabilities('fullDiskAccess')
    fdaIsMissing.mockReturnValue(false)
  })

  afterEach(() => {
    _setLocaleForTests(null)
  })

  it('words every reason distinctly, so the dialog never repeats itself', () => {
    const messages = ALL_REASONS.map((r) => refused(r).message)
    expect(new Set(messages).size).toBe(ALL_REASONS.length)
    const suggestions = ALL_REASONS.map((r) => refused(r).suggestion)
    expect(new Set(suggestions).size).toBe(ALL_REASONS.length)
  })

  // Windows: another app holds the item open, it's past the bin's limit, or the bin is broken.
  // Each has a fix made elsewhere, after which the same request is the way out, like
  // `file_in_use`'s.
  const FIXED_ELSEWHERE: TrashRefusalKind[] = ['inUse', 'pastBinLimit', 'binRefused']

  it('offers Retry only where a fix made elsewhere lets the same trash through', () => {
    const asError = (reason: TrashRefusalKind) =>
      ({ type: 'trash_refused', itemCount: 1, reason, message: 'os words', onlineOnly: false }) as const
    for (const reason of FIXED_ELSEWHERE) {
      expect(offersRetry(asError(reason)), reason).toBe(true)
      expect(refused(reason).suggestion).toContain('try again')
    }
    for (const reason of ALL_REASONS.filter((r) => !FIXED_ELSEWHERE.includes(r))) {
      expect(offersRetry(asError(reason)), reason).toBe(false)
    }
  })

  it('names how many items it could not take', () => {
    expect(refused('notPermitted', 7).message).toContain('7')
  })

  // Retrying a permission refusal produces the identical refusal. The old wording said
  // "Try again. If the problem persists, check the technical details below."
  it('never tells the user to try again, unless a fix made elsewhere lets it through', () => {
    for (const reason of ALL_REASONS.filter((r) => !FIXED_ELSEWHERE.includes(r))) {
      expect(refused(reason).suggestion.toLowerCase()).not.toContain('try again')
    }
  })

  // A refusing trash folder blocks only the trash: a permanent delete never goes
  // near it, so it's the one way through Cmdr still has (cmdr-reports#104).
  it('offers a permanent delete only where the trash, not the item, is what refused', () => {
    expect(refused('noTrashForVolume').suggestion).toContain('Shift+F8')
    expect(refused('trashNotWritable').suggestion).toContain('Shift+F8')
    // The cloud drive keeps what's deleted, so the permanent delete is a safe way through.
    expect(refused('cloudDriveRefused').suggestion).toContain('Shift+F8')
  })

  // #2301: both used to read as "Windows couldn't find a Recycle Bin", with a permanent delete
  // as the way out.
  it('says that an item is too big for the bin, with the limit and a permanent delete as ways through', () => {
    onTestFinished(withPlatform('windows'))
    const { message, suggestion } = refused('pastBinLimit', 1)
    expect(message).toBe('1 item is too big for the Recycle Bin, so it stayed where it was.')
    expect(suggestion).toBe(
      'Raise the limit in the Recycle Bin’s Properties, then try again. Or delete the items permanently with Shift+F8.',
    )
    unbound.add('file.deletePermanently')
    onTestFinished(() => {
      unbound.clear()
    })
    expect(refused('pastBinLimit').suggestion).toContain('Delete permanently command')
  })

  it('never offers a permanent delete for a bin that can be repaired', () => {
    onTestFinished(withPlatform('windows'))
    const { message, suggestion } = refused('binRefused', 2)
    expect(message).toBe('The Recycle Bin on this drive didn’t take 2 items, so Cmdr left them where they were.')
    expect(suggestion).toContain('Empty it in Windows')
    expect(suggestion).not.toMatch(/permanent|F8/i)
  })

  it('says every reason of a mixed batch, each with its own count and advice', () => {
    onTestFinished(withPlatform('windows'))
    const { message, suggestion } = getUserFriendlyMessage(
      {
        type: 'trash_refused',
        itemCount: 4,
        reason: 'inUse',
        byReason: [
          { reason: 'inUse', itemCount: 1 },
          { reason: 'pastBinLimit', itemCount: 3 },
        ],
        message: 'os words',
      },
      'trash',
    )
    expect(message).toBe(
      '3 items are too big for the Recycle Bin, so they stayed where they were. Raise the limit in the Recycle Bin’s Properties, then try again. Or delete the items permanently with Shift+F8. Another app has 1 item open, so it stayed where it was.',
    )
    expect(suggestion).toBe('Close them in that app, then try again.')
    expect(
      composeTrashRefusedToast({
        itemCount: 4,
        reason: 'inUse',
        byReason: [
          { reason: 'inUse', itemCount: 1 },
          { reason: 'pastBinLimit', itemCount: 3 },
        ],
      }),
    ).toBe(
      'Another app has 1 item open, so it stayed where it was. 3 items are too big for the Recycle Bin, so they stayed where they were.',
    )
  })

  // #1842: Windows' Shell reads `notes.` as `notes`, so Cmdr never hands it such a name. Trying
  // again can't help; a rename or a permanent delete does.
  it('says a name the Recycle Bin can’t take is about the name, and offers both ways through', () => {
    onTestFinished(withPlatform('windows'))
    const { message, suggestion } = refused('nameNotRecyclable', 1)
    expect(message).toBe('The Recycle Bin can’t take 1 item because of its name, so it stayed where it was.')
    expect(suggestion).toContain('Rename the items first')
    expect(suggestion).toContain('Shift+F8')
    expect(suggestion).not.toMatch(/try again/i)
  })

  // cmdr-reports#164: OneDrive refuses Cmdr's trash for files Cmdr didn't create. The words
  // name the cloud drive, ❌ never the Trash folder, and ❌ never send the person to Finder:
  // the dialog's own "Ask Finder to delete" button does that for them.
  it('blames the cloud drive, not the trash, and never sends anyone to Finder', () => {
    onTestFinished(withPlatform('macos'))
    const { message, suggestion } = refused('cloudDriveRefused', 1)
    expect(message).toBe('Your cloud drive wouldn’t let Cmdr move 1 item to the trash.')
    expect(suggestion).not.toContain('trash folder')
    expect(suggestion).not.toContain('Finder')
  })

  it('says where to let Cmdr ask Finder again once that was turned off', () => {
    onTestFinished(withPlatform('macos'))
    expect(refused('finderNotAllowed').suggestion).toContain('Privacy & Security > Automation')
  })

  // The usual cause is a Trash still owned by an old account's user (a migration), which
  // nothing in Cmdr can change, so the advice says what fixes it and where that folder is,
  // not only how to get around it (cmdr-reports#121).
  it('says how to repair a trash folder that takes no writes', () => {
    onTestFinished(withPlatform('macos'))
    const { suggestion } = refused('trashNotWritable')
    expect(suggestion).toContain('make your user account the owner of the trash folder again')
    expect(suggestion).toContain('the hidden .Trash folder in your home folder')
    expect(suggestion.indexOf('owner')).toBeLessThan(suggestion.indexOf('⇧F8'))
  })

  it('names the delete-permanently key in the reader’s own spelling', () => {
    onTestFinished(withPlatform('macos'))
    expect(refused('noTrashForVolume').suggestion).toContain('with ⇧F8.')
    expect(refused('trashNotWritable').suggestion).not.toContain('Shift+F8')
  })

  it('names the Delete permanently command once no key runs it', () => {
    unbound.add('file.deletePermanently')
    onTestFinished(() => {
      unbound.clear()
    })
    expect(refused('noTrashForVolume').suggestion).toBe(
      'Some places have no trash of their own, including cloud folders and most network drives. You can still delete the items with the Delete permanently command.',
    )
    expect(refused('trashNotWritable').suggestion).toContain('with the Delete permanently command.')
  })

  // A permanent delete needs the same permission the trash was refused, so offering it
  // there sends the user into a second refusal. Regression anchor: ERR-JQK62.
  it('never offers a permanent delete for a permission refusal', () => {
    for (const reason of [
      'notPermitted',
      'locked',
      'folderNotWritable',
      'ownedByAnotherUser',
      'finderNotAllowed',
    ] as const) {
      expect(refused(reason).suggestion).not.toContain('Shift+F8')
    }
  })

  it('tells the user how to unlock a Locked item', () => {
    expect(refused('locked').suggestion).toContain('Get Info')
  })

  // The reporter of ERR-KKQHK had Full Disk Access and an ordinary file, and Finder
  // trashed it. With nothing more specific to say, pointing at Finder is the next step.
  it('points an unexplained permission refusal at Finder', () => {
    onTestFinished(withPlatform('macos'))
    expect(refused('notPermitted').suggestion).toContain('Finder')
    expect(refused('ownedByAnotherUser').suggestion).toContain('Finder')
  })

  it('points it at File Explorer or an administrator on Windows, and at permissions or sudo on Linux', () => {
    const restore = withPlatform('windows')
    try {
      expect(refused('notPermitted').suggestion).toContain('File Explorer')
      expect(refused('ownedByAnotherUser').suggestion).toContain('An administrator can still move them')
    } finally {
      restore()
    }
    onTestFinished(withPlatform('linux'))
    expect(refused('notPermitted').suggestion).toContain('Check the folder’s permissions')
    expect(refused('ownedByAnotherUser').suggestion).toContain('sudo in a terminal')
    // `locked` and `finderNotAllowed` keep the macOS text: only macOS reads the lock flag or asks Finder.
    for (const reason of ALL_REASONS.filter((r) => r !== 'locked' && r !== 'finderNotAllowed')) {
      expect(refused(reason).suggestion).not.toMatch(/Finder|macOS/)
    }
  })

  describe('the Full Disk Access line', () => {
    it('stays away while the grant is there', () => {
      fdaIsMissing.mockReturnValue(false)
      for (const reason of ALL_REASONS) {
        expect(refused(reason).suggestion).not.toContain('full disk access')
      }
    })

    it('joins a permission-shaped refusal when the grant is missing', () => {
      fdaIsMissing.mockReturnValue(true)
      expect(refused('notPermitted').suggestion).toContain('full disk access')
      expect(refused('noTrashForVolume').suggestion).toContain('full disk access')
    })

    // A refusal Cmdr couldn't classify is not evidence about permissions. Offering the
    // grant there is how the hint becomes noise people learn to skip.
    it('stays away from an unclassified refusal even when the grant is missing', () => {
      fdaIsMissing.mockReturnValue(true)
      expect(refused('other').suggestion).not.toContain('full disk access')
    })

    it('stays away where the OS has no such permission', () => {
      fdaIsMissing.mockReturnValue(true)
      withCapabilities()
      expect(refused('notPermitted').suggestion).not.toContain('full disk access')
    })

    // Walks every variant, so a reason added later can't silently default into the offer.
    it('is decided per reason, with the unclassified one opted out', () => {
      expect(ALL_REASONS.filter(mayBeAPermissionGrantAway)).toEqual(['notPermitted', 'noTrashForVolume'])
    })

    // An evicted cloud file refuses as 513 (`notPermitted`) as readily as 3328, so the
    // reason alone can't tell the two apart. Sending someone to System Settings when
    // their real problem is a file that lives on Dropbox's servers is a wrong answer
    // they would act on. The backend flags the refusal; see `delete/cloud_trash.rs`.
    it('stays away from an online-only refusal, whichever reason the OS gave it', () => {
      fdaIsMissing.mockReturnValue(true)
      expect(refused('notPermitted', 7, true).suggestion).not.toContain('full disk access')
      expect(refused('noTrashForVolume', 7, true).suggestion).not.toContain('full disk access')
    })
  })
})
