/**
 * Every typed refusal a mutation can ship has words, in every locale that ships.
 *
 * The switch statements are exhaustive at the type level, so what these tests
 * catch is the other half: a variant whose catalog key was never added (which
 * renders the key itself, or an empty string) and a message that breaks the
 * error-copy writing rules. Both fail silently at runtime.
 */
import { describe, it, expect, beforeAll, afterAll } from 'vitest'
import type { MutationError, VolumeError } from '#lib/ipc/bindings.js'
import { _setLocaleForTests } from '#lib/intl/locale.js'
import { renderMutationError, renderVolumeError, technicalDetail } from './mutation-error-messages'
import { asMutationError, throwMutationError } from './mutation-error'

beforeAll(() => {
  _setLocaleForTests('en-US')
})
afterAll(() => {
  _setLocaleForTests(null)
})

/** One value per `VolumeError` variant. Adding a variant makes this list fail to typecheck. */
const VOLUME_CASES: VolumeError[] = [
  { type: 'notFound', data: '/Volumes/share/holiday.raw' },
  { type: 'permissionDenied', data: { path: '/Volumes/share/private', rawOsError: null } },
  { type: 'alreadyExists', data: '/Volumes/share/notes.txt' },
  { type: 'notSupported' },
  { type: 'deviceDisconnected', data: 'the phone went away' },
  { type: 'notConnected', data: 'adb://R58M/sdcard' },
  { type: 'deviceSessionReset', data: 'PTP DeviceReset' },
  { type: 'writeNotConfirmed', data: 'no answer after the data phase' },
  { type: 'lengthRequired', data: '/Volumes/share/log.txt' },
  { type: 'readOnly', data: 'mounted read-only' },
  { type: 'storageFull', data: { message: 'STATUS_DISK_FULL' } },
  { type: 'connectionTimeout', data: 'no reply in 10s' },
  { type: 'answerCutOff', data: '/a.bin' },
  { type: 'cancelled', data: 'Operation cancelled by user' },
  { type: 'isADirectory', data: '/Volumes/share/album' },
  { type: 'notADirectory', data: '/Volumes/share/album/notes' },
  { type: 'invalidName', data: 'STATUS_OBJECT_NAME_INVALID' },
  { type: 'deletePending', data: '/Volumes/share/doomed.txt' },
  { type: 'fileInUse', data: '/Volumes/share/report.pdf' },
  { type: 'archiveTooLarge', data: 'its paths exceed the 268435456-byte limit' },
  { type: 'diskImage', data: { fault: 'encrypted', message: 'the image is encrypted' } },
  { type: 'diskImage', data: { fault: 'unsupported', message: 'an unknown filesystem' } },
  { type: 'diskImage', data: { fault: 'damaged', message: 'a checksum differs' } },
  { type: 'coldStorage', data: '/photos/2019.tar' },
  { type: 'linkTargetUnreachable', data: '/smb/nas/data/holiday.raw' },
  { type: 'linkNeedsConsent', data: { path: '/smb/nas/data/holiday.raw', server: 'nas', target: 'fs01' } },
  { type: 'sourceChanged', data: '/docs/report.pdf' },
  { type: 'sourceChangedCopyStays', data: { path: '/docs/report.pdf', copy: '/docs/final.pdf' } },
  { type: 'noContent', data: '/backup/Users/me/link' },
  { type: 'holdsUnlistedItems', data: '/photos/exports' },
  { type: 'linkActsOnTarget', data: '/smb/nas/data/report.pdf' },
  { type: 'noOverwriteGuard', data: '/docs/notes.txt' },
  { type: 'ambiguousName', data: '/Volumes/share/café.txt' },
  { type: 'duplicateName', data: '/DCIM/IMG_0001.JPG' },
  { type: 'staleDestinationHandle', data: '/DCIM/Camera' },
  { type: 'signatureInvalid', data: 'the server READ response (message 7) has a signature that doesn’t match' },
  { type: 'encryptionRequired', data: '/Volumes/public' },
  { type: 'ioError', data: { message: 'input/output error', rawOsError: 5 } },
  { type: 'needsPassword', data: { container: 'archive', wrongAttempt: false } },
  { type: 'needsPassword', data: { container: 'archive', wrongAttempt: true } },
  { type: 'needsPassword', data: { container: 'resticRepo', wrongAttempt: false } },
  { type: 'friendlyGit', data: { kind: 'notARepo', path: '/repo', raw: null } },
]

/** One value per `MutationError` variant, in declaration order. */
const MUTATION_CASES: MutationError[] = [
  { type: 'nameEmpty' },
  { type: 'nameNotAllowed', reason: { kind: 'reservedName', name: 'CON' } },
  { type: 'notFound', path: '/Users/me/gone.txt' },
  { type: 'cantRenameVolumeRoot' },
  { type: 'parentNotWritable', path: '/Users/me/locked' },
  { type: 'fileLocked', path: '/Users/me/locked.txt' },
  { type: 'sipProtected', path: '/System/Library' },
  { type: 'volumeGone', volumeId: 'smb-testshare-papers' },
  { type: 'archiveNotEditable' },
  { type: 'archiveReadOnly' },
  { type: 'renameOutOfArchive' },
  { type: 'renameAcrossArchives' },
  { type: 'archiveEditNotReady' },
  { type: 'alreadyExists', name: 'notes.txt' },
  { type: 'replacesAnotherItem', name: 'notes.txt' },
  { type: 'sharesItsName', name: 'caf\u00e9.txt' },
  { type: 'nameOutOfReach', name: 'caf\u00e9.txt' },
  { type: 'trashNotSupported' },
  { type: 'trashRefused', reason: 'notPermitted', detail: 'NSFileWriteNoPermissionError' },
  { type: 'volume', error: { type: 'notFound', data: '/Volumes/share/holiday.raw' } },
  { type: 'timedOut' },
  { type: 'unexpected', detail: 'the rename task didn’t finish: panicked' },
]

/** The writing rules for error copy (`docs/guides/error-handling.md`). */
function assertErrorCopyRules(message: string, label: string): void {
  expect(message, `${label} must have words`).not.toBe('')
  expect(message, `${label} must resolve, not echo its key`).not.toMatch(/^errors\./)
  expect(message.toLowerCase(), `${label} must not say "error"`).not.toMatch(/\berror\b/)
  expect(message.toLowerCase(), `${label} must not say "failed"`).not.toMatch(/\bfailed\b/)
  for (const trivializer of ['just ', 'simply', 'simple ', 'easy ']) {
    expect(message.toLowerCase(), `${label} must not trivialize with "${trivializer.trim()}"`).not.toContain(
      trivializer,
    )
  }
  expect(message, `${label} must not leave a placeholder unfilled`).not.toMatch(/\{[a-zA-Z]+\}/)
}

describe('renderVolumeError', () => {
  for (const error of VOLUME_CASES) {
    const label =
      error.type === 'needsPassword'
        ? `needsPassword(${error.data.container}, wrong=${String(error.data.wrongAttempt)})`
        : error.type
    it(`words ${label}`, () => {
      assertErrorCopyRules(renderVolumeError(error), `volume ${label}`)
    })
  }

  it('names the path it was handed, which is what the user is looking for', () => {
    expect(renderVolumeError({ type: 'notFound', data: '/Volumes/share/holiday.raw' })).toContain(
      '/Volumes/share/holiday.raw',
    )
  })

  it('names both files when the copy of a changed one stays, and never says that nothing was saved', () => {
    const message = renderVolumeError({
      type: 'sourceChangedCopyStays',
      data: { path: '/docs/report.pdf', copy: '/docs/final.pdf' },
    })
    expect(message).toContain('/docs/report.pdf')
    expect(message).toContain('/docs/final.pdf')
    expect(message).not.toBe(renderVolumeError({ type: 'sourceChanged', data: '/docs/report.pdf' }))
  })

  it('names the locked container the backend said, a backup or an archive', () => {
    const backup = renderVolumeError({ type: 'needsPassword', data: { container: 'resticRepo', wrongAttempt: false } })
    expect(backup).toContain('backup')
    expect(backup).not.toContain('archive')
    const archive = renderVolumeError({ type: 'needsPassword', data: { container: 'archive', wrongAttempt: false } })
    expect(archive).toContain('archive')
  })

  // cmdr-reports#110: an SMB sharing violation, which a rename of an open file meets too.
  it('says a file in use is open somewhere else, and what to do about it', () => {
    const inUse = renderVolumeError({ type: 'fileInUse', data: '/Volumes/share/report.pdf' })
    expect(inUse).toContain('open somewhere else')
    expect(inUse).toContain('try again')
  })

  it('keeps a git failure speaking git rather than flattening it', () => {
    const git = renderVolumeError({ type: 'friendlyGit', data: { kind: 'notARepo', path: '/x', raw: null } })
    expect(git).toContain('git')
  })
})

describe('renderMutationError', () => {
  for (const error of MUTATION_CASES) {
    it(`words ${error.type}`, () => {
      assertErrorCopyRules(renderMutationError(error), `mutation ${error.type}`)
      assertErrorCopyRules(renderMutationError(error, 'folder'), `mutation ${error.type} (folder)`)
    })
  }

  it('quotes the name the user typed when it is taken, not the whole path', () => {
    expect(renderMutationError({ type: 'alreadyExists', name: 'notes.txt' })).toContain('“notes.txt”')
  })

  it('says what to do about two items under one name, since the toast is all a person gets', () => {
    expect(renderMutationError({ type: 'sharesItsName', name: 'caf\u00e9.txt' })).toBe(
      'This folder has two items called “caf\u00e9.txt”. The names look the same but are stored differently, and only one of the two opens from here. Cmdr can’t tell which one you picked, so nothing changed. If this is a network share, connect to it directly in Cmdr to reach both items, or rename one of them on the server.',
    )
  })

  it('never advises deleting an item nothing here can reach', () => {
    for (const kind of ['file', 'folder'] as const) {
      expect(renderMutationError({ type: 'nameOutOfReach', name: 'caf\u00e9.txt' }, kind)).toBe(
        'The folder already has an item called “caf\u00e9.txt”. Its name looks the same but is stored differently, and Cmdr can’t reach that item over this connection, so nothing changed. Pick another name, or if this is a network share, connect to it directly in Cmdr to reach that item.',
      )
    }
  })

  it('agrees with the live validation, so a turned-down name reads the way the red border read', () => {
    expect(renderMutationError({ type: 'nameEmpty' }, 'folder')).toBe('Folder name can’t be empty')
    expect(renderMutationError({ type: 'nameEmpty' }, 'file')).toBe('Filename can’t be empty')
  })

  it('names the refused name when the caller knows it, since a toast has no field beside it', () => {
    const refused: MutationError = { type: 'volume', error: { type: 'invalidName', data: 'U+0009' } }
    const named = renderMutationError(refused, 'file', 'tab\there.txt')
    expect(named).toContain('“tab\there.txt”')
    assertErrorCopyRules(named, 'mutation volume invalidName (named)')
    expect(renderMutationError(refused, 'file')).toBe(renderVolumeError(refused.error))
  })

  it('says a timeout may still land, because the backend’s deadline detaches rather than cancels', () => {
    expect(renderMutationError({ type: 'timedOut' }).toLowerCase()).toContain('may still')
  })

  it('never renders the untranslated detail as the message', () => {
    const rendered = renderMutationError({ type: 'unexpected', detail: 'a Rust panic nobody should read' })
    expect(rendered).not.toContain('Rust panic')
  })
})

describe('technicalDetail', () => {
  it('hands back the backend diagnostic for the fallback', () => {
    expect(technicalDetail({ type: 'unexpected', detail: 'join failure' })).toBe('join failure')
  })

  it('spells out the errno beside an I/O diagnostic', () => {
    expect(
      technicalDetail({ type: 'volume', error: { type: 'ioError', data: { message: 'i/o', rawOsError: 5 } } }),
    ).toBe('i/o (errno 5)')
  })

  it('hands back the OS’s own words when the Trash refused', () => {
    expect(
      technicalDetail({ type: 'trashRefused', reason: 'notPermitted', detail: 'NSFileWriteNoPermissionError' }),
    ).toBe('NSFileWriteNoPermissionError')
  })

  it('has nothing to add for a refusal that only carries a path', () => {
    expect(technicalDetail({ type: 'notFound', path: '/gone' })).toBeNull()
    expect(technicalDetail({ type: 'volume', error: { type: 'notFound', data: '/gone' } })).toBeNull()
  })
})

describe('MutationFailure', () => {
  it('survives the throw with its typed value intact', () => {
    try {
      throwMutationError({ type: 'alreadyExists', name: 'notes.txt' })
    } catch (e) {
      expect(asMutationError(e)).toEqual({ type: 'alreadyExists', name: 'notes.txt' })
      expect(e).toBeInstanceOf(Error)
    }
  })
})
