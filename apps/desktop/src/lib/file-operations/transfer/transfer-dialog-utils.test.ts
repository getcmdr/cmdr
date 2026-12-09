/**
 * Tests for transfer dialog utility functions
 */
import { resolveTransferFilename, initialEditedPath, editedPathAfterOperationChange } from './transfer-dialog-utils'
import { describe, it, expect, beforeAll, afterAll, beforeEach, onTestFinished } from 'vitest'
import { _setLocaleForTests } from '#lib/intl/locale.js'
import { withPlatform } from '#lib/platform/test-platform.js'
import type { VolumeInfo } from '#lib/file-explorer/types.js'
import {
  addressOfShownPath,
  conflictTitle,
  containingFolder,
  deriveTransferLabel,
  generateTitle,
  getFolderName,
  joinPathLeaf,
  splitPathLeaf,
  shouldShowHardlinkNote,
  shownFolderName,
  toBackendIndices,
  toBackendCursorIndex,
  toVolumeRelativePath,
  volumePickerItems,
} from './transfer-dialog-utils'

// Pin the base locale so `generateTitle`'s catalog-resolved copy is the
// deterministic en parity net.
beforeAll(() => {
  _setLocaleForTests('en-US')
})
afterAll(() => {
  _setLocaleForTests(null)
})

describe('generateTitle', () => {
  describe('copy operation', () => {
    it('returns "Copy" for zero files and folders', () => {
      expect(generateTitle('copy', 0, 0)).toBe('Copy')
    })

    it('returns singular file correctly', () => {
      expect(generateTitle('copy', 1, 0)).toBe('Copy 1 file')
    })

    it('returns plural files correctly', () => {
      expect(generateTitle('copy', 2, 0)).toBe('Copy 2 files')
      expect(generateTitle('copy', 10, 0)).toBe('Copy 10 files')
      expect(generateTitle('copy', 100, 0)).toBe('Copy 100 files')
    })

    it('returns singular folder correctly', () => {
      expect(generateTitle('copy', 0, 1)).toBe('Copy 1 folder')
    })

    it('returns plural folders correctly', () => {
      expect(generateTitle('copy', 0, 2)).toBe('Copy 2 folders')
      expect(generateTitle('copy', 0, 10)).toBe('Copy 10 folders')
    })

    it('combines files and folders with "and"', () => {
      expect(generateTitle('copy', 1, 1)).toBe('Copy 1 file and 1 folder')
      expect(generateTitle('copy', 2, 3)).toBe('Copy 2 files and 3 folders')
      expect(generateTitle('copy', 5, 1)).toBe('Copy 5 files and 1 folder')
      expect(generateTitle('copy', 1, 5)).toBe('Copy 1 file and 5 folders')
    })

    it('handles large numbers', () => {
      expect(generateTitle('copy', 1000, 500)).toBe('Copy 1000 files and 500 folders')
    })
  })

  describe('move operation', () => {
    it('returns "Move" for zero files and folders', () => {
      expect(generateTitle('move', 0, 0)).toBe('Move')
    })

    it('returns singular file correctly', () => {
      expect(generateTitle('move', 1, 0)).toBe('Move 1 file')
    })

    it('returns plural files correctly', () => {
      expect(generateTitle('move', 2, 0)).toBe('Move 2 files')
    })

    it('returns singular folder correctly', () => {
      expect(generateTitle('move', 0, 1)).toBe('Move 1 folder')
    })

    it('combines files and folders with "and"', () => {
      expect(generateTitle('move', 2, 3)).toBe('Move 2 files and 3 folders')
    })
  })
})

describe('getFolderName and shownFolderName', () => {
  // `caf\xe9` from a Linux disk: the 0xE9 byte arrives as the escape U+10FEE9.
  it('keeps the escaped spelling for a prefill and shows U+FFFD in a label', () => {
    expect(getFolderName('/d/caf\u{10FEE9}')).toBe('caf\u{10FEE9}')
    expect(shownFolderName('/d/caf\u{10FEE9}')).toBe('caf\u{FFFD}')
    expect(deriveTransferLabel('/d/caf\u{10FEE9}', '/', 'Root')).toBe('caf\u{FFFD}')
  })
})

describe('getFolderName', () => {
  it('returns "/" for root path', () => {
    expect(getFolderName('/')).toBe('/')
  })

  it('extracts folder name from simple path', () => {
    expect(getFolderName('/Users')).toBe('Users')
    expect(getFolderName('/Users/Documents')).toBe('Documents')
  })

  it('handles paths with trailing slash', () => {
    expect(getFolderName('/Users/')).toBe('Users')
    expect(getFolderName('/Users/Documents/')).toBe('Documents')
  })

  it('handles nested paths', () => {
    expect(getFolderName('/Users/test_user_14/Documents/Projects')).toBe('Projects')
    expect(getFolderName('/Volumes/External/Backup')).toBe('Backup')
  })

  it('handles single component paths', () => {
    expect(getFolderName('/home')).toBe('home')
  })

  it('handles home directory tilde expansion result', () => {
    expect(getFolderName('/Users/test_user_3')).toBe('test_user_3')
  })
})

describe('containingFolder', () => {
  it('names the folder a clashing file sits in, which is what tells two of them apart', () => {
    expect(containingFolder('/Volumes/Backup/2026/set-0417/f001')).toBe('/Volumes/Backup/2026/set-0417')
    expect(containingFolder('/Volumes/Backup/2026/set-0418/f001')).toBe('/Volumes/Backup/2026/set-0418')
  })

  it('answers for a file at the root', () => {
    expect(containingFolder('/f001')).toBe('/')
  })

  it('answers for a virtual volume, where a clash is just as ambiguous', () => {
    expect(containingFolder('mtp://device/DCIM/Camera/IMG_0001.jpg')).toBe('mtp://device/DCIM/Camera')
    expect(containingFolder('adb://R58M12345/sdcard/DCIM/IMG_0001.jpg')).toBe('adb://R58M12345/sdcard/DCIM')
  })

  it('says nothing rather than guessing at a path it cannot take a parent of', () => {
    // Backend paths are absolute or virtual URLs, so these are bugs elsewhere.
    // The dialog shows the name alone instead of an invented folder.
    expect(containingFolder('f001')).toBeNull()
    expect(containingFolder('~/Documents/f001')).toBeNull()
  })
})

describe('deriveTransferLabel', () => {
  it('uses the folder basename for a normal subfolder', () => {
    // A subfolder one level below the volume root: basename is meaningful.
    expect(deriveTransferLabel('/mtp-20-5/65538/photos', '/mtp-20-5/65538', 'Virtual Pixel 9 - SD Card')).toBe('photos')
  })

  it('falls back to the volume display name at an MTP storage root (basename is a storage id)', () => {
    // At the MTP storage root, the basename is the raw storage id "65538"
    // (0x10002). The label must render the volume display name instead.
    expect(deriveTransferLabel('/mtp-20-5/65538', '/mtp-20-5/65538', 'Virtual Pixel 9 - SD Card')).toBe(
      'Virtual Pixel 9 - SD Card',
    )
  })

  it('ignores a trailing slash when matching the volume root', () => {
    expect(deriveTransferLabel('/mtp-20-5/65538/', '/mtp-20-5/65538', 'SD Card')).toBe('SD Card')
  })

  it('falls back to the volume display name for an empty path', () => {
    expect(deriveTransferLabel('', '/mtp-20-5/65538', 'SD Card')).toBe('SD Card')
  })

  it('falls back to the volume display name for a bare "/" path', () => {
    expect(deriveTransferLabel('/', '/', 'Macintosh HD')).toBe('Macintosh HD')
  })

  it('still uses the folder basename for a deep local subfolder', () => {
    expect(deriveTransferLabel('/Users/test/Documents', '/', 'Macintosh HD')).toBe('Documents')
  })

  it('falls back to getFolderName when the volume display name is empty at the root', () => {
    // Defensive: a missing display name shouldn't blank the label.
    expect(deriveTransferLabel('/mtp-20-5/65538', '/mtp-20-5/65538', '')).toBe('65538')
  })
})

describe('toBackendIndices', () => {
  describe('with hasParent=true (directory has ".." entry at index 0)', () => {
    it('adjusts indices by -1', () => {
      expect(toBackendIndices([1, 2, 3], true)).toEqual([0, 1, 2])
    })

    it('filters out index 0 (the ".." entry)', () => {
      expect(toBackendIndices([0, 1, 2], true)).toEqual([0, 1])
    })

    it('handles the last file correctly (the original bug)', () => {
      expect(toBackendIndices([5], true)).toEqual([4])
    })

    it('handles selecting all files (excluding "..")', () => {
      expect(toBackendIndices([1, 2, 3, 4, 5], true)).toEqual([0, 1, 2, 3, 4])
    })

    it('handles empty selection', () => {
      expect(toBackendIndices([], true)).toEqual([])
    })

    it('handles selection with only ".." entry', () => {
      expect(toBackendIndices([0], true)).toEqual([])
    })
  })

  describe('with hasParent=false (at root, no ".." entry)', () => {
    it('passes through indices unchanged', () => {
      expect(toBackendIndices([0, 1, 2], false)).toEqual([0, 1, 2])
    })

    it('handles the last file correctly', () => {
      expect(toBackendIndices([4], false)).toEqual([4])
    })

    it('handles empty selection', () => {
      expect(toBackendIndices([], false)).toEqual([])
    })
  })
})

describe('toBackendCursorIndex', () => {
  describe('with hasParent=true', () => {
    it('adjusts cursor index by -1', () => {
      expect(toBackendCursorIndex(5, true)).toBe(4)
      expect(toBackendCursorIndex(1, true)).toBe(0)
    })

    it('returns null for cursor on ".." entry (index 0)', () => {
      expect(toBackendCursorIndex(0, true)).toBeNull()
    })

    it('handles the last file correctly (the original bug)', () => {
      expect(toBackendCursorIndex(5, true)).toBe(4)
    })
  })

  describe('with hasParent=false', () => {
    it('passes through cursor index unchanged', () => {
      expect(toBackendCursorIndex(0, false)).toBe(0)
      expect(toBackendCursorIndex(4, false)).toBe(4)
    })
  })

  describe('edge cases', () => {
    it('returns null for negative index', () => {
      expect(toBackendCursorIndex(-1, false)).toBeNull()
      expect(toBackendCursorIndex(-1, true)).toBeNull()
    })
  })
})

describe('toVolumeRelativePath', () => {
  it('returns the full path unchanged for root volume (/)', () => {
    expect(toVolumeRelativePath('/Users/test_user_3/Desktop', '/')).toBe('/Users/test_user_3/Desktop')
  })

  it('returns / for MTP volume root', () => {
    expect(toVolumeRelativePath('mtp://dev/65537', 'mtp://dev/65537')).toBe('/')
  })

  it('strips prefix for MTP subdirectory', () => {
    expect(toVolumeRelativePath('mtp://dev/65537/DCIM', 'mtp://dev/65537')).toBe('/DCIM')
  })

  it('strips prefix for MTP deep path', () => {
    expect(toVolumeRelativePath('mtp://dev/65537/DCIM/Camera', 'mtp://dev/65537')).toBe('/DCIM/Camera')
  })

  it('strips prefix for USB volume subdirectory', () => {
    expect(toVolumeRelativePath('/Volumes/USB/Documents', '/Volumes/USB')).toBe('/Documents')
  })

  it('returns / for USB volume root', () => {
    expect(toVolumeRelativePath('/Volumes/USB', '/Volumes/USB')).toBe('/')
  })

  // A path off the volume has no spelling on it. `/` read as the volume's root, and the
  // whole POSIX path as a folder below it (`anchor_at_root`): either put the copy in the
  // wrong folder, so the box stays empty and refuses to confirm.
  it('gives no place for a POSIX path off the volume, never its root', () => {
    expect(toVolumeRelativePath('/some/path', '/Volumes/USB')).toBe('')
    expect(toVolumeRelativePath('/Volumes/testshare-1/docs', '/Volumes/testshare')).toBe('')
  })

  // #1384: a drive or share path names its own root, so off this volume it stays whole
  // (the backend refuses it as another volume's). Collapsed to `/`, a share folder read
  // as the boot drive's root.
  it('keeps a drive or share path off this volume whole', () => {
    onTestFinished(withPlatform('windows'))
    expect(toVolumeRelativePath('//localhost/C$/Users/test_user_1/dst', 'C:/')).toBe(
      '//localhost/C$/Users/test_user_1/dst',
    )
    expect(toVolumeRelativePath('D:/backup', 'C:/')).toBe('D:/backup')
  })

  it("keeps a POSIX path on a drive as that drive's own", () => {
    onTestFinished(withPlatform('windows'))
    expect(toVolumeRelativePath('/Users/test_user_1', 'C:/')).toBe('/Users/test_user_1')
  })

  // A remote volume's root is `<prefix><server-side root>`, so one rooted at `/`
  // (the default for SFTP, WebDAV, and ADB) spells itself WITH a trailing slash.
  // Slicing that off by raw length ate the separator and handed the dialog
  // `home/test_user_1/…`, which the absolute-path check then rejected: no copy could start.
  it('keeps the leading slash when a remote volume is rooted at / (trailing-slash root)', () => {
    expect(
      toVolumeRelativePath(
        'sftp://test_user_1@testnas.local:22/home/test_user_1/Videos',
        'sftp://test_user_1@testnas.local:22/',
      ),
    ).toBe('/home/test_user_1/Videos')
  })

  it('returns / for the root of a remote volume rooted at /', () => {
    expect(toVolumeRelativePath('sftp://test_user_1@testnas.local:22/', 'sftp://test_user_1@testnas.local:22/')).toBe(
      '/',
    )
  })

  it('strips the prefix for a remote volume rooted at a subfolder', () => {
    expect(
      toVolumeRelativePath(
        'sftp://test_user_1@testnas.local:22/srv/data/photos',
        'sftp://test_user_1@testnas.local:22/srv/data',
      ),
    ).toBe('/photos')
  })

  // Matching is by whole components: a raw string prefix lets a sibling volume
  // borrow this one's root and yields `-1/photos`, which is neither absolute nor
  // on the volume the copy would target.
  it('refuses a sibling whose name merely starts with the volume name', () => {
    expect(toVolumeRelativePath('/Volumes/USB-1/photos', '/Volumes/USB')).toBe('')
  })

  it('refuses a sibling server-side root that merely starts with this one', () => {
    expect(
      toVolumeRelativePath(
        'sftp://test_user_1@testnas.local:22/srv/data-1/photos',
        'sftp://test_user_1@testnas.local:22/srv/data',
      ),
    ).toBe('')
  })

  it('passes through a path the caller already spelled volume-relative', () => {
    expect(toVolumeRelativePath('/DCIM', 'mtp://dev/65537')).toBe('/DCIM')
  })

  it('gives no place for another device URL, neither echoing it nor the device root', () => {
    expect(toVolumeRelativePath('mtp://other/1/DCIM', 'mtp://dev/65537')).toBe('')
  })
})

describe('shouldShowHardlinkNote', () => {
  const base = { operationType: 'copy' as const, scanComplete: true, writeBytes: 7168, dedupBytes: 5120 }

  it('shows for a completed copy scan with a hardlink gap', () => {
    expect(shouldShowHardlinkNote(base)).toBe(true)
  })

  it('hides when write footprint equals source size (no hardlinks)', () => {
    expect(shouldShowHardlinkNote({ ...base, dedupBytes: 7168 })).toBe(false)
  })

  it('hides for move (a same-fs rename writes nothing; cross-fs is unknown here)', () => {
    expect(shouldShowHardlinkNote({ ...base, operationType: 'move' })).toBe(false)
  })

  it('hides until the scan completes', () => {
    expect(shouldShowHardlinkNote({ ...base, scanComplete: false })).toBe(false)
  })

  it('hides when the dedup size is zero (no scan data yet)', () => {
    expect(shouldShowHardlinkNote({ ...base, dedupBytes: 0 })).toBe(false)
  })

  it('hides if dedup somehow exceeds write footprint (defensive)', () => {
    expect(shouldShowHardlinkNote({ ...base, dedupBytes: 9000 })).toBe(false)
  })
})

describe('complete copy targets', () => {
  it.each(['copy', 'move'] as const)('prefills the full path and original filename for %s', (operationType) => {
    expect(
      initialEditedPath(
        operationType,
        '/Volumes/External/docs',
        '/Volumes/External',
        ['/Users/test/notes.txt'],
        '/Users/test',
      ),
    ).toBe('/Volumes/External/docs/notes.txt')
    expect(
      initialEditedPath(operationType, '/DCIM', 'mtp://phone/storage', ['/Users/test/photo.jpg'], '/Users/test'),
    ).toBe('/DCIM/photo.jpg')
  })

  // A destination off its volume prefills an empty box, never the item at the volume's
  // root (`/photo.jpg` on the phone would land there on Enter).
  it('prefills nothing for a destination with no place on its volume', () => {
    const offDevice = 'mtp://other/1/DCIM'
    expect(initialEditedPath('copy', offDevice, 'mtp://phone/storage', ['/Users/test/a.jpg'], '/Users/test')).toBe('')
    expect(initialEditedPath('copy', offDevice, 'mtp://phone/storage', ['/a.jpg', '/b.jpg'], '/')).toBe('')
  })

  it.each([
    [' résumé copy.txt ', '/Users/test', 'résumé copy.txt'],
    ['/tmp/copy.txt', '/tmp', 'copy.txt'],
    ['folder/copy.txt', '/Users/test/folder', 'copy.txt'],
    ['../copy.txt', '/Users', 'copy.txt'],
    ['./../../copy.txt', '/', 'copy.txt'],
    ['../../../copy.txt', '/', 'copy.txt'],
    // A `..` after a name is the backend's: across a link the OS lands beside its target.
    ['./folder/../copy.txt', '/Users/test/folder/..', 'copy.txt'],
    ['/x/link/../dst/copy.txt', '/x/link/../dst', 'copy.txt'],
    ['../link/../copy.txt', '/Users/link/..', 'copy.txt'],
    ['~/copy.txt', '/Users/home', 'copy.txt'],
    ['/copy.txt', '/', 'copy.txt'],
  ])('resolves %s to its exact parent and filename', (entered, parent, name) => {
    expect(resolveTransferFilename(entered, '/Users/test', '/Users/home')).toEqual({ parent, name })
  })

  it.each(['', ' ', '~', '.', '..', 'folder/.', 'folder/..'])('requires a filename in %s', (entered) => {
    expect(resolveTransferFilename(entered, '/Users/test', '', 'notes.txt')).toBeNull()
  })

  it.each([
    ['/tmp/', '/tmp'],
    ['/', '/'],
    ['~/', '/Users/home'],
    ['folder/', '/Users/test/folder'],
    ['../', '/Users'],
  ])('reads the trailing slash in %s as "into this folder", keeping the source name', (entered, parent) => {
    expect(resolveTransferFilename(entered, '/Users/test', '/Users/home', 'notes.txt')).toEqual({
      parent,
      name: 'notes.txt',
    })
  })

  it('still requires a filename after a trailing slash when no source name is known', () => {
    expect(resolveTransferFilename('/tmp/', '/Users/test')).toBeNull()
  })

  /** #1118: a typed Windows path is absolute, and its drive or share root survives the split. */
  describe('on Windows', () => {
    beforeEach(() => {
      onTestFinished(withPlatform('windows'))
    })

    it.each([
      ['C:\\Users\\test_user_1\\copy.txt', 'C:/Users/test_user_1', 'copy.txt'],
      ['C:/Users/test_user_1/copy.txt', 'C:/Users/test_user_1', 'copy.txt'],
      ['c:\\temp\\x.txt', 'C:/temp', 'x.txt'],
      ['D:\\x.txt', 'D:/', 'x.txt'],
      ['\\\\nas\\share\\docs\\x.txt', '//nas/share/docs', 'x.txt'],
      ['folder\\copy.txt', 'C:/Users/test_user_1/folder', 'copy.txt'],
      ['..\\copy.txt', 'C:/Users', 'copy.txt'],
      ['..\\..\\..\\..\\copy.txt', 'C:/', 'copy.txt'],
      ['~\\copy.txt', 'C:/Users/home', 'copy.txt'],
      ['/DCIM/copy.txt', '/DCIM', 'copy.txt'],
    ])('resolves %s to its exact parent and filename', (entered, parent, name) => {
      expect(resolveTransferFilename(entered, 'C:/Users/test_user_1', 'C:/Users/home')).toEqual({ parent, name })
    })

    it.each([
      ['D:\\backup\\', 'D:/backup'],
      ['C:\\', 'C:/'],
      ['folder\\', 'C:/Users/test_user_1/folder'],
    ])('reads the trailing separator in %s as "into this folder"', (entered, parent) => {
      expect(resolveTransferFilename(entered, 'C:/Users/test_user_1', '', 'notes.txt')).toEqual({
        parent,
        name: 'notes.txt',
      })
    })

    it.each(['C:', '\\\\nas', '\\\\nas\\'])('finds no target in %s', (entered) => {
      expect(resolveTransferFilename(entered, 'C:/Users/test_user_1')).toBeNull()
    })
  })
})

describe('operation changes preserve the destination folder', () => {
  const base = { sourcePaths: ['/src/notes.txt'], sourceFolderPath: '/src', volumePath: '/Volumes/External' }
  it('preserves the chosen name when switching from Move to Copy', () => {
    expect(
      editedPathAfterOperationChange({
        ...base,
        operationType: 'move',
        nextOperationType: 'copy',
        editedPath: '/Volumes/External/docs/chosen.txt',
      }),
    ).toBe('/Volumes/External/docs/chosen.txt')
  })
  it('preserves the chosen name when switching from Copy to Move', () => {
    expect(
      editedPathAfterOperationChange({
        ...base,
        operationType: 'copy',
        nextOperationType: 'move',
        editedPath: '/Volumes/External/docs/new.txt',
        targetParent: '/Volumes/External/docs',
      }),
    ).toBe('/Volumes/External/docs/new.txt')
  })
  it('replaces the archive filename when switching from compress to copy', () => {
    expect(
      editedPathAfterOperationChange({
        ...base,
        operationType: 'compress',
        nextOperationType: 'copy',
        editedPath: '/docs/archive.zip',
      }),
    ).toBe('/Volumes/External/docs/notes.txt')
  })
})

it('suggests the archive name in the chosen format when switching to Compress', () => {
  const args = {
    operationType: 'copy' as const,
    nextOperationType: 'compress' as const,
    editedPath: '/docs',
    targetParent: '/docs',
    volumePath: '/',
    sourcePaths: ['/src/photos'],
    sourceFolderPath: '/src',
  }
  expect(editedPathAfterOperationChange(args)).toBe('/docs/photos.zip')
  expect(editedPathAfterOperationChange({ ...args, compressFormat: '7z' })).toBe('/docs/photos.7z')
})

it('keeps the complete phone target when switching Copy to Move', () => {
  expect(
    editedPathAfterOperationChange({
      operationType: 'copy',
      nextOperationType: 'move',
      editedPath: '/DCIM/backup.jpg',
      targetParent: '/DCIM',
      volumePath: '/mtp-20-5/65538',
      sourcePaths: ['/mtp-20-5/65538/DCIM/original.jpg'],
      sourceFolderPath: '/mtp-20-5/65538/DCIM',
    }),
  ).toBe('/DCIM/backup.jpg')
})
describe('rename mode: the path box holds folder + new name', () => {
  it('joins the new name onto the folder', () => {
    expect(joinPathLeaf('/bucket/photos', 'pictures')).toBe('/bucket/photos/pictures')
  })

  it('joins onto the volume root without doubling the slash', () => {
    expect(joinPathLeaf('/', 'pictures')).toBe('/pictures')
  })

  it('ignores a trailing slash on the folder', () => {
    expect(joinPathLeaf('/bucket/', 'pictures')).toBe('/bucket/pictures')
  })

  it('splits the edited path back into folder and new name', () => {
    expect(splitPathLeaf('/bucket/photos/pictures')).toEqual({ folder: '/bucket/photos', leaf: 'pictures' })
  })

  it('splits a name at the volume root into the root and the name', () => {
    expect(splitPathLeaf('/pictures')).toEqual({ folder: '/', leaf: 'pictures' })
  })

  it('reads a trailing slash as an empty name, so a deleted name is refused rather than shifted up a level', () => {
    expect(splitPathLeaf('/bucket/pictures/')).toEqual({ folder: '/bucket/pictures', leaf: '' })
  })

  it('round-trips what the dialog prefilled', () => {
    expect(splitPathLeaf(joinPathLeaf('/a/b', 'c d.txt'))).toEqual({ folder: '/a/b', leaf: 'c d.txt' })
  })

  it('hands back an empty name for a bare root, so validation can say so', () => {
    expect(splitPathLeaf('/')).toEqual({ folder: '/', leaf: '' })
  })
})

describe('conflictTitle', () => {
  it('heads a clash as a name that exists, and a refused name as what was refused', () => {
    expect(conflictTitle({ refusedName: null })).toBe('File already exists')
    expect(conflictTitle({})).toBe('File already exists')
    expect(conflictTitle({ refusedName: 'tooLong' })).toBe('Name too long for the destination')
    expect(conflictTitle({ refusedName: 'notAllowed' })).toBe('Name not allowed at the destination')
  })
})

/** #1384: the picker names the volume the copy goes to, even one it can't offer. */
describe('volumePickerItems', () => {
  const c: VolumeInfo = {
    id: 'root',
    name: 'Local Disk (C:)',
    path: 'C:/',
    category: 'main_volume',
    isEjectable: false,
  }
  const z: VolumeInfo = { id: 'smb-z', name: 'media (Z:)', path: 'Z:/', category: 'network', isEjectable: false }

  it('lists the pickable volumes alone when the target is one of them', () => {
    expect(volumePickerItems([c], [c, z], { volumeId: 'root', path: 'C:/x' })).toEqual([
      { value: 'root', label: 'Local Disk (C:)' },
    ])
  })

  it('adds a share row the picker leaves out when the copy goes there', () => {
    expect(volumePickerItems([c], [c, z], { volumeId: 'smb-z', path: 'Z:/x' })).toContainEqual({
      value: 'smb-z',
      label: 'media (Z:)',
    })
  })

  it('names a share nobody mapped by its root', () => {
    onTestFinished(withPlatform('windows'))
    const items = volumePickerItems([c], [c], { volumeId: 'smb-localhost', path: '//localhost/C$/Users/x/a.txt' })
    expect(items).toContainEqual({ value: 'smb-localhost', label: '//localhost/C$' })
  })

  it('adds nothing it has no name for', () => {
    expect(volumePickerItems([c], [c], { volumeId: 'gone', path: '/x' })).toHaveLength(1)
  })
})

describe('addressOfShownPath', () => {
  // `caf\xe9.txt` on a Linux disk: the byte 0xE9 as its byte escape, U+10FEE9.
  const escapedLeaf = 'caf\u{10FEE9}.txt'
  const shownLeaf = 'caf\uFFFD.txt'
  const escapedFolder = 'd\u{10FEE9}r'
  const shownFolder = 'd\uFFFDr'

  it('is the identity when no reference holds an escape, byte for byte', () => {
    const references = ['/Users/test_user_1/dest/report.pdf', '/Users/test_user_1/src/report.pdf']
    for (const typed of [
      '/Users/test_user_1/dest/report.pdf',
      '/Users/test_user_1/dest/renamed.pdf',
      '/elsewhere/report.pdf',
      'relative/report.pdf',
      '../up/report.pdf',
      '~/report.pdf',
      '/Users/test_user_1/dest/',
      'C:\\Users\\x',
      'sftp://test_user_1@testnas.local:22/home/report.pdf',
      '/with/caf\uFFFD.txt',
      '',
    ]) {
      expect(addressOfShownPath(typed, references)).toBe(typed)
    }
  })

  it('sends the exact prefill for an untouched box holding escapes', () => {
    const address = `/dest/${escapedFolder}/${escapedLeaf}`
    expect(addressOfShownPath(`/dest/${shownFolder}/${shownLeaf}`, [address])).toBe(address)
  })

  it('keeps the folder address when only the leaf is edited', () => {
    const address = `/dest/${escapedFolder}/${escapedLeaf}`
    expect(addressOfShownPath(`/dest/${shownFolder}/new.txt`, [address])).toBe(`/dest/${escapedFolder}/new.txt`)
  })

  it("keeps the file's own escaped name when the folder is retargeted", () => {
    const address = `/dest/${escapedLeaf}`
    const source = `/src/${escapedLeaf}`
    expect(addressOfShownPath(`/other/${shownLeaf}`, [address, source])).toBe(`/other/${escapedLeaf}`)
  })

  it('lands an edited component as typed, U+FFFD included, and stops the walk there', () => {
    const address = `/dest/${escapedFolder}/${escapedLeaf}`
    // The second name is edited; the third shows as the prefill's second, but the walk stopped.
    const typed = `/dest/x${shownFolder}/${shownFolder}/a.txt`
    expect(addressOfShownPath(typed, [address])).toBe(typed)
  })

  it("maps a compress suggestion's leaf back through the box's own address", () => {
    const address = `/dest/${escapedLeaf}.zip`
    expect(addressOfShownPath(`/other/${shownLeaf}.zip`, [address, `/src/${escapedLeaf}`])).toBe(
      `/other/${escapedLeaf}.zip`,
    )
  })
})
