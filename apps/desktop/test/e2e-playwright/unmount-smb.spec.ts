/**
 * Acceptance test for unmounting an SMB share on Linux, against real GVFS and Samba: the share really goes, the pane
 * on it goes home, and a file being written there comes out whole.
 *
 * The path no unit test can prove: `gio mount -u` takes a share away while files are open on it and says it worked, so
 * the waiting is Cmdr's own (`eject/platform/gvfs_unmount.rs`).
 *
 * Linux only, like `smb.spec.ts`.
 */

import fs from 'fs'
import path from 'path'
import { waitBudget } from './wait-budget.js'
import { test, expect } from './fixtures.js'
import {
  setupSmb,
  teardownSmb,
  guestMountPoint,
  requireGuestSuite,
  smbGuestCommands,
  SMB_E2E_SUITE_DIR,
  SMB_GUEST_HOST,
} from '../e2e-shared/smb-fixtures.js'
import { initMcpClient, mcpAwaitPath, mcpCall, mcpNavToPath, mcpReadResource } from '../e2e-shared/mcp-client.js'
import { ensureAppReady } from './helpers.js'

test.setTimeout(waitBudget(90_000))

/** The guest share's volume id. ❗ Its folder's name starts with `smb-` too, so the hash at the end is what tells. */
const SHARE_ID = new RegExp(`\\bsmb-${SMB_GUEST_HOST}-[\\w-]*-[0-9a-f]{16}\\b`)

/**
 * Whether GVFS lists the share mounted at `mount`. ❌ Not `existsSync`: the kernel goes on answering for a share's path
 * for about a second after it unmounted.
 */
function gvfsLists(mount: string): boolean {
  return fs.readdirSync(path.dirname(mount)).includes(path.basename(mount))
}

/** Opens the share mounted at `mount` in the left pane and answers the id of the volume it's on. */
async function openTheShare(mount: string): Promise<string> {
  await mcpNavToPath('left', mount)
  await mcpAwaitPath('left', mount, 30)
  let id: string | undefined
  await expect
    .poll(async () => (id = SHARE_ID.exec(await mcpReadResource('cmdr://state'))?.[0]), {
      timeout: waitBudget(10_000),
    })
    .toBeDefined()
  return id ?? ''
}

// oxlint-disable-next-line typescript/unbound-method -- conditional skip
const describeSmb = process.platform === 'darwin' ? test.describe.skip : test.describe

describeSmb('Unmounting an SMB share', () => {
  test.beforeAll(async () => {
    setupSmb()
    // A share mounted again right after an unmount takes a moment to exist for the kernel, too.
    await expect.poll(() => guestMountPoint(), { timeout: waitBudget(5_000) }).not.toBeNull()
    await requireGuestSuite()
  })

  test.afterAll(() => {
    teardownSmb()
  })

  test('waits for a file being written there, then takes the share out of GVFS and sends the pane home', async ({
    tauriPage,
  }) => {
    await ensureAppReady(tauriPage)
    await initMcpClient(tauriPage)
    const mount = guestMountPoint() ?? ''
    const id = await openTheShare(mount)
    const writing = fs.openSync(`${mount}/${SMB_E2E_SUITE_DIR}/half-written.txt`, 'w')
    let unmounting: Promise<string>
    try {
      fs.writeSync(writing, 'first half, ')
      unmounting = mcpCall('eject', { volumeId: id })
      // Past the first attempt: `gio` alone would have taken the share by now, and the rest would go nowhere. The
      // eject tries again for about three seconds.
      await new Promise((resolve) => setTimeout(resolve, 300))
      expect(gvfsLists(mount)).toBe(true)
      fs.writeSync(writing, 'second half')
    } finally {
      fs.closeSync(writing)
    }

    await unmounting
    expect(gvfsLists(mount), 'gone by the time Cmdr says so').toBe(false)
    expect(smbGuestCommands(`get ${SMB_E2E_SUITE_DIR}/half-written.txt -`)).toContain('first half, second half')
    // The pane's own line, ❌ not any mention: a share Cmdr mounted before keeps its saved row, path and all.
    await expect
      .poll(async () => (await mcpReadResource('cmdr://state')).includes(`\n  path: ${mount}`), {
        timeout: waitBudget(15_000),
      })
      .toBe(false)
  })
})
