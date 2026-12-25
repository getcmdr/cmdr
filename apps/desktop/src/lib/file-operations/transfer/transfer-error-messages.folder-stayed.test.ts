/** The message for a permanent delete that ran to its end and left a folder standing. */
import { describe, it, expect } from 'vitest'
import type { WriteOperationError } from '#lib/file-explorer/types.js'
import { getUserFriendlyMessage } from './transfer-error-messages'

describe('folder_stayed', () => {
  const path = '/share/letters'

  it('names the folder, keeps what refused, and says the rest is gone', () => {
    const cause: WriteOperationError = {
      type: 'permission_denied',
      path,
      message: 'm',
      errno: 13,
      refusal: 'folderPermissions',
      refusedFolder: '/share',
      side: null,
    }
    const plain = getUserFriendlyMessage(cause, 'delete')
    const result = getUserFriendlyMessage({ type: 'folder_stayed', path, holdsItems: false, cause }, 'delete')

    expect(result.title).toBe(plain.title)
    expect(result.suggestion).toBe(plain.suggestion)
    expect(result.message).toBe(
      `/share/letters is still there. ${plain.message} Cmdr deleted everything else it could.`,
    )
  })

  it('leaves out a cause that has nothing to add', () => {
    const cause: WriteOperationError = { type: 'io_error', path, message: 'Input/output error (os error 5)' }
    const result = getUserFriendlyMessage({ type: 'folder_stayed', path, holdsItems: false, cause }, 'delete')
    expect(result.message).toBe('/share/letters is still there. Cmdr deleted everything else it could.')
  })
})
