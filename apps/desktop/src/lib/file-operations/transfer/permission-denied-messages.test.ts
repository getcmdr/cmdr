import { describe, expect, it } from 'vitest'
import type { WriteOperationError } from '#lib/file-explorer/types.js'
import type { ProgressAtStop } from '#lib/tauri-commands/index.js'
import { formatInteger } from '#lib/intl/number-format.js'
import { getUserFriendlyMessage } from './transfer-error-messages'

describe('a refused permanent delete', () => {
  const error: WriteOperationError = {
    type: 'permission_denied',
    path: '/Applications/Test App.app/Contents/Helpers',
    message: 'Permission denied (os error 13)',
    errno: 13,
    refusal: 'folderPermissions',
    refusedFolder: '/Applications/Test App.app/Contents/Helpers',
    side: null,
  }
  const progress = (filesDone: number): ProgressAtStop => ({
    filesDone,
    filesTotal: 1529,
    bytesDone: 0,
    bytesTotal: 0,
    sourcesRemoved: null,
    sourcesLeft: null,
    itemsMoved: null,
  })

  // A permanent delete can't be undone, so one the OS stopped partway says what's already gone.
  // ERR-RB2XQ (cmdr-reports#122): an app bundle's root-owned folder stopped it, and the dialog
  // said only that the folder was refused.
  it('says how many files it already removed', () => {
    expect(getUserFriendlyMessage(error, 'delete', progress(312)).message).toContain(
      `Cmdr had already deleted ${formatInteger(312)} of ${formatInteger(1529)} files when it stopped.`,
    )
  })

  // The plural rides on the total, so a one-file delete reads "1 of 1 file", never "1 of 1 files".
  it('agrees the noun with the total', () => {
    const one: ProgressAtStop = { ...progress(1), filesTotal: 1 }
    expect(getUserFriendlyMessage(error, 'delete', one).message).toContain(
      'Cmdr had already deleted 1 of 1 file when it stopped.',
    )
  })

  // A delete that walks for itself stops with its count so far as "done" and no total: "deleted 5,000 of 0 files".
  it('says nothing about it when the files were only counted', () => {
    const counting: ProgressAtStop = { ...progress(5000), filesTotal: 0 }
    expect(getUserFriendlyMessage(error, 'delete', counting).message).not.toContain('already deleted')
  })

  it('says nothing about it when nothing was removed, or for another operation', () => {
    expect(getUserFriendlyMessage(error, 'delete', progress(0)).message).not.toContain('already deleted')
    expect(getUserFriendlyMessage(error, 'delete').message).not.toContain('already deleted')
    expect(getUserFriendlyMessage(error, 'copy', progress(312)).message).not.toContain('already deleted')
  })
})

describe('a move that stopped partway (#2528)', () => {
  const error: WriteOperationError = { type: 'io_error', path: '/a', message: 'Input/output error' }
  const progress = (itemsMoved: number | null): ProgressAtStop => ({
    filesDone: 0,
    filesTotal: 3,
    bytesDone: 0,
    bytesTotal: 0,
    sourcesRemoved: null,
    sourcesLeft: null,
    itemsMoved,
  })

  it('says how many items it had moved, whatever stopped it', () => {
    const said = (moved: number | null) => getUserFriendlyMessage(error, 'move', progress(moved)).message
    expect(said(1)).toContain('Cmdr had already moved 1 item when it stopped.')
    expect(said(1_234)).toContain(`Cmdr had already moved ${formatInteger(1_234)} items when it stopped.`)
    expect(said(0)).not.toContain('already moved')
    expect(said(null)).not.toContain('already moved')
  })
})
