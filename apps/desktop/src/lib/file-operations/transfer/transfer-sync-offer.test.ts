/** When the copy dialog offers Synchronize folders, and on which two folders. */

import { describe, expect, it } from 'vitest'
import type { VolumeInfo } from '#lib/file-explorer/types.js'
import { syncOfferFor, type SyncOfferFacts } from './transfer-sync-offer'

const volumes = [
  { id: 'root', name: 'Disk', path: '/', category: 'main_volume', isEjectable: false },
  { id: 'web', name: 'Server', path: 'sftp://web', category: 'network', fsType: 'sftp', isEjectable: false },
  { id: 'ext', name: 'Stick', path: '/Volumes/Stick', category: 'attached_volume', isEjectable: true },
  {
    id: 'ro',
    name: 'Installer',
    path: '/Volumes/Installer',
    category: 'attached_volume',
    isEjectable: true,
    mountIsReadOnly: true,
  },
] as VolumeInfo[]

/** `dist/` picked whole (`index.html` and `assets/`), going into the server's `www`. */
const wholeFolder: SyncOfferFacts = {
  mode: 'copy',
  mergeFolderCount: 1,
  isWholeFolder: true,
  sourcePaths: ['/work/dist/index.html', '/work/dist/assets'],
  sourceFolderPath: '/work/dist',
  sourceVolumeId: 'root',
  target: { volumeId: 'web', path: '/www' },
  volumes,
  homePath: '/home/test_user_1',
  includeHidden: false,
}

/** `assets/` picked alone, going into `www`. */
const oneFolder: SyncOfferFacts = {
  ...wholeFolder,
  isWholeFolder: false,
  sourcePaths: ['/work/dist/assets'],
  target: { volumeId: 'web', path: 'sftp://web/www/assets' },
}

describe('syncOfferFor', () => {
  it('offers the two folders when the whole folder is picked, spelled out past the last sync’s options', () => {
    expect(syncOfferFor(wholeFolder)).toEqual({
      left: { volumeId: 'root', path: '/work/dist' },
      right: { volumeId: 'web', path: 'sftp://web/www' },
      mode: 'mirrorRight',
      options: { subfolders: true, includeHidden: false, filter: { include: [], exclude: [] } },
      proposal: null,
      initiator: 'user',
      guard: false,
    })
  })

  it('takes hidden files along when the panes show them', () => {
    expect(syncOfferFor({ ...wholeFolder, includeHidden: true })?.options?.includeHidden).toBe(true)
  })

  it('offers the one picked folder and the one it merges into, whatever that one is called', () => {
    expect(syncOfferFor(oneFolder)).toMatchObject({
      left: { volumeId: 'root', path: '/work/dist/assets' },
      right: { volumeId: 'web', path: 'sftp://web/www/assets' },
    })
    const renamed = { ...oneFolder, target: { volumeId: 'web', path: 'sftp://web/www/static' } }
    expect(syncOfferFor(renamed)?.right.path).toBe('sftp://web/www/static')
  })

  it('compares only the picked folder when it is also all its folder holds', () => {
    // Mirroring the parents would delete everything else beside it on the server.
    expect(syncOfferFor({ ...oneFolder, isWholeFolder: true })?.left.path).toBe('/work/dist/assets')
  })

  it('reads a home folder typed as ~', () => {
    const offer = syncOfferFor({ ...wholeFolder, target: { volumeId: 'root', path: '~/www' } })
    expect(offer?.right).toEqual({ volumeId: 'root', path: '/home/test_user_1/www' })
  })

  it.each<[string, Partial<SyncOfferFacts>]>([
    ['nothing merges', { mergeFolderCount: 0 }],
    ['only some of the folder is picked', { isWholeFolder: false }],
    ['the dialog moves', { mode: 'move' }],
    ['the dialog compresses', { mode: 'compress' }],
    ['the dialog extracts', { mode: 'extract' }],
    ['there is no target', { target: null }],
    ['the target is inside a zip', { target: { volumeId: 'root', path: '/work/site.zip/www' } }],
    ['the target’s disk is read-only', { target: { volumeId: 'ro', path: '/www' } }],
    ['the target holds the source', { target: { volumeId: 'root', path: '/work' } }],
    ['the source holds the target', { target: { volumeId: 'root', path: '/Work/Dist/old' } }],
    [
      'they overlap across two disks of this machine',
      { sourceFolderPath: '/Volumes/Stick/dist', target: { volumeId: 'ext', path: '/dist/old' } },
    ],
  ])('offers nothing when %s', (_why, facts) => {
    expect(syncOfferFor({ ...wholeFolder, ...facts })).toBeNull()
  })
})
