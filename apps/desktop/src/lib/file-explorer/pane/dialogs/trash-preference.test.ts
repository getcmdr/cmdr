/**
 * The "Use the trash" setting (`fileOperations.useTrash`): what it does to a delete
 * confirmation's props before the dialog (or a skipped confirmation) sees them.
 */

import { summarizeDeleteItems } from '#lib/file-operations/delete/delete-dialog-utils.js'
import { describe, expect, it } from 'vitest'
import { applyTrashPreference } from './trash-preference'
import type { DeleteDialogPropsData } from './dialog-props'

function deleteProps(overrides: Partial<DeleteDialogPropsData> = {}): DeleteDialogPropsData {
  return {
    sourcePaneSide: 'left',
    initiator: 'user',
    items: summarizeDeleteItems([{ name: 'first.jpg', size: 10, isDirectory: false, isSymlink: false }]),
    sourcePaths: ['/Users/test/first.jpg'],
    sourceFolderPath: '/Users/test',
    isPermanent: false,
    supportsTrash: true,
    isFromCursor: true,
    sourceVolumeId: 'root',
    ...overrides,
  }
}

describe('applyTrashPreference', () => {
  it('leaves an F8 delete as a trash while the trash is in use', () => {
    const props = deleteProps()
    expect(applyTrashPreference(props, true)).toBe(props)
  })

  it('turns an F8 delete into a permanent one, and says why, while the trash is turned off', () => {
    const routed = applyTrashPreference(deleteProps(), false)
    expect(routed.isPermanent).toBe(true)
    expect(routed.trashTurnedOff).toBe(true)
  })

  it('keeps a Shift+F8 delete permanent either way', () => {
    expect(applyTrashPreference(deleteProps({ isPermanent: true }), true).isPermanent).toBe(true)
    expect(applyTrashPreference(deleteProps({ isPermanent: true }), false).isPermanent).toBe(true)
  })

  it('keeps everything else the dialog needs as it was', () => {
    const props = deleteProps({ sourcePaths: ['/a', '/b'], supportsTrash: true, initiator: 'agent' })
    const routed = applyTrashPreference(props, false)
    expect(routed).toEqual({ ...props, isPermanent: true, trashTurnedOff: true })
  })

  it('names no turned-off trash on a volume that has none: its own banner already says why', () => {
    const routed = applyTrashPreference(deleteProps({ isPermanent: true, supportsTrash: false }), false)
    expect(routed.isPermanent).toBe(true)
    expect(routed.trashTurnedOff).toBeUndefined()
  })
})
