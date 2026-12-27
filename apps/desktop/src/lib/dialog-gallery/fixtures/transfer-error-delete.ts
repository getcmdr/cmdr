/** Permanent deletes the engine refuses before anything goes, for `transfer-error.ts`'s gallery states. */
import type { TransferErrorFixture } from './transfer-error-extra-states.js'

export const deleteRefusals = {
  // A permanent delete of five items, three of which hold folders Cmdr can't change.
  folders_not_writable: {
    operationType: 'delete',
    error: {
      type: 'folders_not_writable',
      path: '/Users/test_user_11/projects/node_modules',
      itemCount: 5,
      ownedByAnotherUser: 2,
      readOnly: 1,
      locked: 0,
      named: [
        { path: '/Users/test_user_11/projects/node_modules', block: 'ownedByAnotherUser', lock: null },
        { path: '/Users/test_user_11/projects/build', block: 'ownedByAnotherUser', lock: null },
        { path: '/Users/test_user_11/projects/archive', block: 'readOnly', lock: null },
      ],
    },
  },
  // A permanent delete of a project folder holding a mounted NAS share.
  mounted_volume_inside: {
    operationType: 'delete',
    error: { type: 'mounted_volume_inside', mountPoint: '/Users/test_user_11/projects/backup/nas', action: 'delete' },
  },
} satisfies Record<string, TransferErrorFixture>
