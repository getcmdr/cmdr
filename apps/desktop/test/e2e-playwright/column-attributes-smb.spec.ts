/**
 * E2E for the Attributes column on an SMB row (#2129): a share has no POSIX owner bits worth showing, so a row
 * wears its DOS attributes as letters (Read-only `R`, Hidden `H`, System `S`, Archive `A`), straight from the
 * listing at no extra I/O. The Docker Samba fixture holds a read-only, hidden file and a plain one, both put there
 * by `smbclient`; the app reaches the share the way a person who adds a server by its IP does (a direct
 * connection, not a mount).
 *
 * **Linux Docker lane only**, like `smb.spec.ts`: on macOS the fixture's tools (`smbclient`) and a mount permission
 * dialog headless E2E can't approve aren't there. Requires `--features playwright-e2e,smb-e2e` and the SMB containers.
 */

import os from 'os'
import { waitBudget } from './wait-budget.js'
import { test, expect } from './fixtures.js'
import {
  guestServerIp,
  setupSmb,
  teardownSmb,
  unmountGuestShareFrom,
  smbGuestCommands,
  smbWriteFile,
  SMB_E2E_SUITE_DIR,
  SMB_GUEST_HOST,
  SMB_GUEST_PORT,
  SMB_GUEST_SHARE,
} from '../e2e-shared/smb-fixtures.js'
import { ensureMcpClient, mcpCall, mcpReadResource, mcpSelectVolume } from '../e2e-shared/mcp-client.js'
import { ensureAppReady } from './helpers.js'
import { cellText, restoreDefaultColumns, toggleFromMenu } from './column-helpers.js'

const READONLY_HIDDEN = 'dos-readonly-hidden.txt'
const PLAIN = 'dos-plain.txt'

// macOS: no `smbclient`, and mounting needs a permission dialog headless E2E can't approve (`smb.spec.ts` says why).
// oxlint-disable-next-line typescript/unbound-method -- conditional skip
const describeSmb = process.platform === 'darwin' ? test.describe.skip : test.describe

/** Puts `name` in the share's suite folder, then sets DOS `modes` (`+rh`) on it, on the server. */
function putWithModes(name: string, modes: string | null): void {
  smbWriteFile(SMB_GUEST_HOST, SMB_GUEST_PORT, SMB_GUEST_SHARE, `${SMB_E2E_SUITE_DIR}/${name}`, 'x')
  if (modes !== null) smbGuestCommands(`setmode ${SMB_E2E_SUITE_DIR}/${name} ${modes}`)
}

function removeFromShare(name: string): void {
  try {
    // A read-only file refuses `del` until the bit is cleared.
    smbGuestCommands(`setmode ${SMB_E2E_SUITE_DIR}/${name} -rhsa; del ${SMB_E2E_SUITE_DIR}/${name}`)
  } catch {
    // Not there: nothing to remove.
  }
}

describeSmb('Attributes column on an SMB share', () => {
  test.describe.configure({ timeout: waitBudget(120000), retries: 1 })

  test.beforeAll(() => {
    setupSmb()
  })

  test.afterAll(() => {
    removeFromShare(READONLY_HIDDEN)
    removeFromShare(PLAIN)
    teardownSmb()
  })

  test('a read-only, hidden file shows R and H; a plain one shows neither', async ({ tauriPage }) => {
    const address = guestServerIp()
    test.skip(address === null, 'needs the guest server’s IP (Linux Docker)')
    if (address === null) return

    putWithModes(READONLY_HIDDEN, '+rh')
    putWithModes(PLAIN, null)
    await ensureAppReady(tauriPage)
    await ensureMcpClient(tauriPage)
    await mcpCall('set_setting', { id: 'listing.showHiddenFiles', value: true }).catch(() => {})
    const name = 'SMB Attributes Test'
    const added = await tauriPage.evaluate<{ host: { id: string } }>(
      `window.__TAURI_INTERNALS__.invoke('connect_to_server', ${JSON.stringify({
        address: `smb://${address}`,
        name,
        username: null,
        checkReachability: true,
      })})`,
    )
    try {
      await mcpSelectVolume('left', 'Servers')
      await mcpCall('move_cursor', { pane: 'left', filename: name })
      await mcpCall('open_under_cursor', {})
      await mcpCall('await', { pane: 'left', condition: 'has_item', value: SMB_GUEST_SHARE, timeoutSeconds: 30 })
      await mcpCall('move_cursor', { pane: 'left', filename: SMB_GUEST_SHARE })
      await mcpCall('open_under_cursor', {})
      await mcpCall('await', { pane: 'left', condition: 'has_item', value: SMB_E2E_SUITE_DIR, timeoutSeconds: 30 })
      await mcpCall('move_cursor', { pane: 'left', filename: SMB_E2E_SUITE_DIR })
      await mcpCall('open_under_cursor', {})
      await mcpCall('await', { pane: 'left', condition: 'has_item', value: READONLY_HIDDEN, timeoutSeconds: 30 })
      await mcpCall('set_view_mode', { pane: 'left', mode: 'full' })

      await toggleFromMenu(tauriPage, 'attributes')
      await expect
        .poll(async () => cellText(tauriPage, READONLY_HIDDEN, 'attributes'), { timeout: waitBudget(10000) })
        .toMatch(/R/)
      const flagged = (await cellText(tauriPage, READONLY_HIDDEN, 'attributes')) ?? ''
      expect(flagged, 'DOS letters, Read-only before Hidden').toMatch(/R.*H/)
      expect((await cellText(tauriPage, PLAIN, 'attributes')) ?? '', 'a plain file wears no R or H').not.toMatch(/[RH]/)
      expect(await mcpReadResource('cmdr://state')).toContain('volumeId:')
    } finally {
      await restoreDefaultColumns(tauriPage).catch(() => {})
      // Back to the defaults (Brief, no dotfiles), or every later spec in the shard inherits them: in Full view each
      // `cmdr://state` row carries its details, so `smb.spec.ts`'s `rows[0] === '..'` checks never match.
      await mcpCall('set_view_mode', { pane: 'left', mode: 'brief' }).catch(() => {})
      await mcpCall('set_setting', { id: 'listing.showHiddenFiles', value: false }).catch(() => {})
      await mcpSelectVolume('left', os.platform() === 'linux' ? 'Root' : 'Macintosh HD').catch(() => {})
      await tauriPage
        .evaluate(
          `window.__TAURI_INTERNALS__.invoke('forget_saved_smb_host', { id: ${JSON.stringify(added.host.id)} })`,
        )
        .catch(() => {})
      unmountGuestShareFrom(address)
    }
  })
})
