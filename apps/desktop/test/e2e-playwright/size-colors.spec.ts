/**
 * "Size colors" in the windows beside the main one.
 *
 * Each window sets its own palette from its own copy of the settings, and Transfers and the viewer
 * get theirs through the restricted snapshot, since their capabilities grant no store. Vitest runs
 * every window's init (`lib/settings/tier-palettes.test.ts`); only real windows show the ACL, the
 * snapshot, the cross-window event, and the stylesheet working together.
 */

import { waitBudget } from './wait-budget.js'
import fs from 'fs'
import path from 'path'
import { test, expect } from './fixtures.js'
import {
  closeScopedWindow,
  ensureAppReady,
  getFixtureRoot,
  openQueueWindow,
  openSettingsWindowViaProd,
  openViewerWindow,
} from './helpers.js'
import { ensureMcpClient, mcpCall } from '../e2e-shared/mcp-client.js'
import type { TauriPage } from '@srsholmes/tauri-playwright'

const SIZE_COLORS = 'appearance.sizeColors'

async function setSizeColors(palette: 'none' | 'rainbow'): Promise<void> {
  await mcpCall('set_setting', { id: SIZE_COLORS, value: palette })
}

/** What `settings.json` holds: a restricted window opening reads the file, which lags by the save debounce. */
function sizeColorsOnDisk(): unknown {
  const dataDir = process.env.CMDR_DATA_DIR
  if (!dataDir) throw new Error('CMDR_DATA_DIR is not set; this spec needs an isolated app instance')
  try {
    const settings = JSON.parse(fs.readFileSync(path.join(dataDir, 'settings.json'), 'utf-8')) as Record<
      string,
      unknown
    >
    return settings[SIZE_COLORS]
  } catch {
    return undefined // Mid-write, or never written: the caller polls.
  }
}

/**
 * How the window paints a size of some megabytes: in the plain secondary text color, or in color. A window that just
 * opened can answer before its page has a body, so that's a state of its own for the caller's poll.
 */
async function sizePaint(page: TauriPage): Promise<'plain' | 'colored' | 'no page yet'> {
  return page.evaluate<'plain' | 'colored' | 'no page yet'>(`(function () {
    if (!document.body) return 'no page yet'
    var size = document.createElement('span')
    size.className = 'size-mb'
    var plain = document.createElement('span')
    plain.style.color = 'var(--color-text-secondary)'
    document.body.append(size, plain)
    var same = getComputedStyle(size).color === getComputedStyle(plain).color
    size.remove()
    plain.remove()
    return same ? 'plain' : 'colored'
  })()`)
}

const windows: { name: string; open: (main: TauriPage) => Promise<TauriPage> }[] = [
  { name: 'Transfers', open: openQueueWindow },
  { name: 'the viewer', open: (main) => openViewerWindow(main, path.join(getFixtureRoot(), 'left', 'file-a.txt')) },
  { name: 'Settings', open: openSettingsWindowViaProd },
]

test.describe('Size colors in every window', () => {
  for (const { name, open } of windows) {
    test(`${name} takes the palette at start and follows a change to None`, async ({ tauriPage }) => {
      const main = tauriPage as TauriPage
      await ensureAppReady(main)
      await ensureMcpClient(main)
      let opened: TauriPage | undefined
      try {
        await setSizeColors('rainbow')
        await expect.poll(sizeColorsOnDisk, { timeout: waitBudget(10000) }).toBe('rainbow')

        opened = await open(main)
        const page = opened
        await expect.poll(() => sizePaint(page), { timeout: waitBudget(10000) }).toBe('colored')

        await setSizeColors('none')
        await expect.poll(() => sizePaint(page), { timeout: waitBudget(10000) }).toBe('plain')
      } finally {
        await setSizeColors('none')
        if (opened?.targetWindow) await closeScopedWindow(main, opened, opened.targetWindow)
      }
    })
  }
})
