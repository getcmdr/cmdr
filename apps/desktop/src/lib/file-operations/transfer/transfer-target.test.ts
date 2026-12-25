/** The Copy/Move target the dialog resolves before preflight, on Windows paths (#1118). */
import { describe, it, expect, beforeEach, onTestFinished } from 'vitest'
import type { VolumeInfo } from '#lib/file-explorer/types.js'
import { withPlatform } from '#lib/platform/test-platform.js'
import { resolveTransferFolder, resolveTransferTarget, spaceFolderOf } from './transfer-target'

const volumes: VolumeInfo[] = [
  { id: 'root', name: 'Local Disk (C:)', path: 'C:/', category: 'main_volume', isEjectable: false },
  { id: 'local-d', name: 'Backup (D:)', path: 'D:/', category: 'attached_volume', isEjectable: true },
  { id: 'mtp-1:65537', name: 'Phone', path: 'mtp://phone/65537', category: 'mobile_device', isEjectable: true },
]

function target(enteredPath: string, selectedVolumeId = 'root') {
  return resolveTransferTarget({
    enteredPath,
    sourceFolderPath: 'C:/Users/test_user_1',
    sourcePath: 'C:/Users/test_user_1/notes.txt',
    sourceVolumeId: 'root',
    selectedVolumeId,
    volumes,
    homePath: 'C:/Users/test_user_1',
  })
}

describe('a Windows destination', () => {
  beforeEach(() => {
    onTestFinished(withPlatform('windows'))
  })

  it('lands a typed drive path on its own drive, never under the source folder', () => {
    expect(target('D:\\backup\\notes.txt')).toEqual({
      parent: 'D:/backup',
      name: 'notes.txt',
      volumeId: 'local-d',
      path: '/backup',
      fullPath: 'D:/backup/notes.txt',
    })
  })

  it('reads a drive path the same with either separator', () => {
    expect(target('C:/Users/test_user_1/Documents/notes.txt')?.fullPath).toBe(
      'C:/Users/test_user_1/Documents/notes.txt',
    )
    expect(target('c:\\Users\\test_user_1\\Documents\\notes.txt')?.fullPath).toBe(
      'C:/Users/test_user_1/Documents/notes.txt',
    )
  })

  it('takes a drive path while a phone is the picked volume', () => {
    expect(target('D:\\notes.txt', 'mtp-1:65537')).toMatchObject({ volumeId: 'local-d', fullPath: 'D:/notes.txt' })
  })

  it('takes a drive path for an item copied off a phone', () => {
    const fromPhone = resolveTransferTarget({
      enteredPath: 'D:\\photos\\IMG_1.JPG',
      sourceFolderPath: 'mtp://phone/65537/DCIM',
      sourcePath: 'mtp://phone/65537/DCIM/IMG_1.JPG',
      sourceVolumeId: 'mtp-1:65537',
      selectedVolumeId: 'mtp-1:65537',
      volumes,
      homePath: 'C:/Users/test_user_1',
    })
    expect(fromPhone).toMatchObject({ volumeId: 'local-d', path: '/photos', fullPath: 'D:/photos/IMG_1.JPG' })
  })

  // #1842: `spaced ` is another file than `spaced`, so the untouched box must never land one as the other.
  it('keeps the space or period an item’s own name ends in, and drops a stray one', () => {
    const landsAs = (own: string, enteredPath: string) =>
      resolveTransferTarget({
        enteredPath,
        sourceFolderPath: 'C:/x',
        sourcePath: `C:/x/${own}`,
        sourceVolumeId: 'root',
        selectedVolumeId: 'local-d',
        volumes,
        homePath: 'C:/Users/test_user_1',
      })?.fullPath
    expect(landsAs('spaced ', 'D:/dst/spaced ')).toBe('D:/dst/spaced ')
    expect(landsAs('spaced ', 'D:\\dst\\spaced ')).toBe('D:/dst/spaced ')
    expect(landsAs('spaced ', 'D:/dst/')).toBe('D:/dst/spaced ')
    expect(landsAs('notes.', 'D:/dst/notes.')).toBe('D:/dst/notes.')
    expect(landsAs('spaced ', 'D:/dst/other ')).toBe('D:/dst/other')
    expect(landsAs('spaced', 'D:/dst/spaced ')).toBe('D:/dst/spaced')
  })

  it('resolves a relative path from the source folder', () => {
    expect(target('..\\notes copy.txt')).toMatchObject({ volumeId: 'root', fullPath: 'C:/Users/notes copy.txt' })
  })

  it('puts the item into a folder the path ends in a separator at', () => {
    expect(target('D:\\backup\\')).toMatchObject({ name: 'notes.txt', fullPath: 'D:/backup/notes.txt' })
  })

  // A POSIX path is the picked drive's own, as `wire_path::anchored` reads it. Collapsed
  // to `/`, a copy typed into `\Users\x\` landed in `C:\`.
  it.each(['/Users/x/', '\\Users\\x\\'])('reads %s as a folder on the picked drive, never its root', (typed) => {
    expect(target(typed)).toMatchObject({ volumeId: 'root', path: '/Users/x', fullPath: 'C:/Users/x/notes.txt' })
  })
})

/**
 * #1384: a share path stays on its share, end to end. The destination used to be
 * picked among LOCAL-kind rows only, so a share (a mapped drive's row is a network
 * one, and a share nobody mapped has no row at all) fell back to the boot drive, and
 * the off-volume path collapsed to its root: `C:/`.
 */
describe('a Windows destination on a share', () => {
  beforeEach(() => {
    onTestFinished(withPlatform('windows'))
  })

  const shareId = 'smb-testnas-local-445-media'
  const mapped: VolumeInfo = {
    id: shareId,
    name: 'media (\\\\testnas.local) (Z:)',
    path: 'Z:/',
    category: 'network',
    fsType: 'smbfs',
    isEjectable: false,
  }

  function onShare(enteredPath: string, selectedVolumeId: string, list: VolumeInfo[]) {
    return resolveTransferTarget({
      enteredPath,
      sourceFolderPath: 'C:/Users/test_user_1',
      sourcePath: 'C:/Users/test_user_1/notes.txt',
      sourceVolumeId: 'root',
      selectedVolumeId,
      volumes: list,
      homePath: 'C:/Users/test_user_1',
    })
  }

  it('keeps a share nobody mapped (no row) as the volume, its UNC path whole', () => {
    expect(onShare('//testnas.local/media/dst/', shareId, volumes)).toMatchObject({
      volumeId: shareId,
      fullPath: '//testnas.local/media/dst/notes.txt',
    })
  })

  it('lands a mapped drive path on the mapped drive, never on the boot drive', () => {
    expect(onShare('Z:\\dst\\', 'root', [...volumes, mapped])).toMatchObject({
      volumeId: shareId,
      path: '/dst',
      fullPath: 'Z:/dst/notes.txt',
    })
  })

  it('never hangs a path no listed volume holds off the boot drive root', () => {
    const resolved = onShare('F:/x/', 'root', volumes)
    expect(resolved?.fullPath).toBe('F:/x/notes.txt')
    expect(resolved?.path).toBe('F:/x')
  })
})

/**
 * #1391: the backend publishes a row's other spellings (`aliasRoots`), so a typed path below
 * one lands on that row, spelled on its root: a mapped drive's UNC spelling, a second letter,
 * and a share's second macOS mount.
 */
describe('a destination below a row alias root', () => {
  const shareId = 'smb-testnas-local-445-media'

  function onList(enteredPath: string, list: VolumeInfo[]) {
    return resolveTransferTarget({
      enteredPath,
      sourceFolderPath: 'C:/Users/test_user_1',
      sourcePath: 'C:/Users/test_user_1/notes.txt',
      sourceVolumeId: 'root',
      selectedVolumeId: 'root',
      volumes: list,
      homePath: 'C:/Users/test_user_1',
    })
  }

  it('lands a mapped share UNC spelling, in any case, and a second letter on the mapped drive', () => {
    onTestFinished(withPlatform('windows'))
    const mapped: VolumeInfo = {
      id: shareId,
      name: 'media (\\\\testnas.local) (Z:)',
      path: 'Z:/',
      category: 'network',
      fsType: 'smbfs',
      isEjectable: false,
      caseSensitive: false,
      aliasRoots: ['//testnas.local/media/', 'Y:/'],
    }
    const list = [...volumes, mapped]
    expect(onList('\\\\testnas.local\\media\\dst\\', list)).toMatchObject({
      volumeId: shareId,
      path: '/dst',
      fullPath: 'Z:/dst/notes.txt',
    })
    expect(onList('\\\\TESTNAS.local\\Media\\dst\\', list)).toMatchObject({
      volumeId: shareId,
      fullPath: 'Z:/dst/notes.txt',
    })
    expect(onList('Y:\\dst\\', list)).toMatchObject({ volumeId: shareId, fullPath: 'Z:/dst/notes.txt' })
    expect(onList('\\\\testnas.local\\media\\', list)).toMatchObject({
      volumeId: shareId,
      path: '/',
      fullPath: 'Z:/notes.txt',
    })
  })

  it("lands a path below a share's second macOS mount on the share", () => {
    onTestFinished(withPlatform('macos'))
    const list: VolumeInfo[] = [
      { id: 'root', name: 'Macintosh HD', path: '/', category: 'main_volume', isEjectable: false },
      {
        id: 'smb-testshare',
        name: 'testshare on testnas.local',
        path: '/Volumes/testshare',
        category: 'attached_volume',
        fsType: 'smbfs',
        isEjectable: true,
        caseSensitive: false,
        aliasRoots: ['/Volumes/testshare-1'],
      },
    ]
    const resolved = resolveTransferTarget({
      enteredPath: '/Volumes/testshare-1/dst/',
      sourceFolderPath: '/Users/test_user_1',
      sourcePath: '/Users/test_user_1/notes.txt',
      sourceVolumeId: 'root',
      selectedVolumeId: 'root',
      volumes: list,
      homePath: '/Users/test_user_1',
    })
    expect(resolved).toMatchObject({
      volumeId: 'smb-testshare',
      path: '/dst',
      fullPath: '/Volumes/testshare/dst/notes.txt',
    })
  })
})

/**
 * #1118: a volume with no drive letter sits at a folder of another disk, and that DISK's case rule
 * says whether a differently typed spelling still names the folder.
 */
describe('a destination on a volume mounted at a folder', () => {
  const holding = (caseSensitive: boolean, root: string, mount: string): VolumeInfo[] => [
    { id: 'root', name: 'Local Disk', path: root, category: 'main_volume', isEjectable: false, caseSensitive },
    // The stick's own rule folds either way: it's no answer for the folder it's mounted at.
    { id: 'data', name: 'Data', path: mount, category: 'attached_volume', isEjectable: true, caseSensitive: false },
  ]
  const landing = (enteredPath: string, list: VolumeInfo[], home: string) =>
    resolveTransferTarget({
      enteredPath,
      sourceFolderPath: home,
      sourcePath: `${home}/notes.txt`,
      sourceVolumeId: 'root',
      selectedVolumeId: 'root',
      volumes: list,
      homePath: home,
    })

  it('finds the volume in any case, and spells the target on its own root', () => {
    onTestFinished(withPlatform('windows'))
    const list = holding(false, 'C:/', 'C:/Mounts/Data')
    for (const typed of ['C:\\Mounts\\Data\\Dst\\', 'c:\\mounts\\DATA\\Dst\\']) {
      expect(landing(typed, list, 'C:/Users/test_user_1'), typed).toMatchObject({
        volumeId: 'data',
        path: '/Dst',
        fullPath: 'C:/Mounts/Data/Dst/notes.txt',
      })
    }
    expect(landing('c:\\mounts\\database\\', list, 'C:/Users/test_user_1')).toMatchObject({
      volumeId: 'root',
      fullPath: 'C:/mounts/database/notes.txt',
    })
  })

  it('keeps two folders apart where the disk under the mount tells case apart', () => {
    onTestFinished(withPlatform('linux'))
    const list = holding(true, '/', '/media/Data')
    expect(landing('/media/data/dst/', list, '/home/test_user_1')).toMatchObject({
      volumeId: 'root',
      fullPath: '/media/data/dst/notes.txt',
    })
  })
})

/** #1118: several items name a folder, and it goes through the same grammar as one item's target. */
describe('the folder several items go into', () => {
  const folder = (enteredPath: string, selectedVolumeId = 'root') =>
    resolveTransferFolder({ enteredPath, selectedVolumeId, volumes })

  it('lands a typed Windows folder on its own drive, separators turned', () => {
    onTestFinished(withPlatform('windows'))
    expect(folder('C:\\Users\\x')).toEqual({ volumeId: 'root', path: '/Users/x' })
    expect(folder('d:\\backup\\', 'root')).toEqual({ volumeId: 'local-d', path: '/backup/' })
    expect(folder('D:')).toEqual({ volumeId: 'local-d', path: '/' })
    expect(folder('D:\\x\\link\\..\\y')).toEqual({ volumeId: 'local-d', path: '/x/link/../y' })
    expect(folder('F:\\x')).toEqual({ volumeId: 'root', path: 'F:/x' })
  })

  it('keeps every other text on the picked volume', () => {
    onTestFinished(withPlatform('windows'))
    expect(folder('\\backup\\x', 'local-d')).toEqual({ volumeId: 'local-d', path: '/backup/x' })
    expect(folder('~\\Documents')).toEqual({ volumeId: 'root', path: '~/Documents' })
    expect(folder('/DCIM', 'mtp-1:65537')).toEqual({ volumeId: 'mtp-1:65537', path: '/DCIM' })
    expect(folder('')).toEqual({ volumeId: 'root', path: '' })
  })

  it('leaves a macOS or Linux folder as typed, a backslash in its name included', () => {
    onTestFinished(withPlatform('macos'))
    expect(folder('/tmp/a\\b/')).toEqual({ volumeId: 'root', path: '/tmp/a\\b/' })
    expect(folder('/Volumes/USB/x')).toEqual({ volumeId: 'root', path: '/Volumes/USB/x' })
    expect(folder('C:/x')).toEqual({ volumeId: 'root', path: 'C:/x' })
    expect(folder('//nas/share')).toEqual({ volumeId: 'root', path: '//nas/share' })
  })
})

/** #1392: the figure beside the picker reads the destination folder's disk, not the volume root's. */
describe('the folder the free-space figure reads', () => {
  it('is the destination folder on an OS-path volume, and the root elsewhere', () => {
    onTestFinished(withPlatform('windows'))
    const target = { fullPath: 'C:/x/dmount/a/notes.txt' }
    expect(spaceFolderOf({ volumeRoot: 'C:/', target, targetPath: '/x' })).toBe('C:/x/dmount/a')
    expect(spaceFolderOf({ volumeRoot: 'C:/', target: null, targetPath: '/x/dmount' })).toBe('C:/x/dmount')
    const phone = spaceFolderOf({ volumeRoot: 'mtp://phone/65537', target: null, targetPath: '/DCIM' })
    expect(phone).toBe('mtp://phone/65537')
  })

  it('joins a POSIX root without doubling its slash', () => {
    onTestFinished(withPlatform('macos'))
    const onBoot = spaceFolderOf({ volumeRoot: '/', target: null, targetPath: '/Volumes/testshare-1/x' })
    expect(onBoot).toBe('/Volumes/testshare-1/x')
    expect(spaceFolderOf({ volumeRoot: '/Volumes/USB', target: null, targetPath: '/' })).toBe('/Volumes/USB')
  })
})
