/**
 * What differs between the systems `i18n-capture.ts` runs on: where the artifacts land, which
 * binary it launches and how, which launches the system has a surface for, and what a green run
 * still owes. Everything else about a capture is one path.
 *
 * - **macOS** runs on the developer's Mac: the check runner's E2E binary, the en-US and scrollbar
 *   launch arguments, every pass, and the shared store.
 * - **Linux** runs inside the E2E container, which `scripts/e2e-linux.sh --i18n-shots` starts with
 *   the binary already built (`TAURI_BINARY`), so nothing on the machine can reach a picture.
 *
 * Windows gets its own branch in `captureHost` once it can launch the app for the driver
 * (`capture-platforms.ts` holds its row).
 */

import { mkdirSync, mkdtempSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import type { SupplementPlatform } from './capture-platforms.ts'
import { EN_US_LOCALE_ARGS, OVERLAY_SCROLLBAR_ARGS } from '../test/e2e-shared/pin-locale.ts'
import { supplementFor } from './capture-platforms.ts'
import { ensureE2eBinary, reserveFreePort } from './capture-runtime.ts'

const DATA_DIR_PREFIX = join(tmpdir(), 'cmdr-i18n-capture-data-')
const STEADY_DATA_DIR = `${DATA_DIR_PREFIX}steady`
const STEADY_MCP_PORT = 19_860

/** One system's answers for a capture run. */
export interface CaptureHost {
  /** The system's row when its pictures are its own set, null for the macOS set. */
  supplement: SupplementPlatform | null
  /** The E2E binary to photograph. */
  binary: (logPrefix: string) => string
  /** Creates the run's fresh, empty data dir. The dialogs' demo folder lives in it, so a path can show. */
  makeDataDir: () => string
  /** The port for a launch's MCP server. Settings shows it. */
  mcpPort: () => Promise<number>
  /** Process arguments of every launch. */
  launchArgs: readonly string[]
  /** Whether the system has a Full Disk Access gate, the only reason for the FDA launches. */
  hasFullDiskAccess: boolean
}

/**
 * The host for a Node `process.platform`. Throws where no capture runs, naming the command that does.
 * @param env the orchestrator's environment (`TAURI_BINARY` in the container)
 */
export function captureHost(
  nodePlatform: NodeJS.Platform,
  env: Readonly<Record<string, string | undefined>>,
): CaptureHost {
  if (nodePlatform === 'darwin') {
    return {
      supplement: null,
      binary: ensureE2eBinary,
      makeDataDir: () => mkdtempSync(DATA_DIR_PREFIX),
      mcpPort: reserveFreePort,
      launchArgs: [...EN_US_LOCALE_ARGS, ...OVERLAY_SCROLLBAR_ARGS],
      hasFullDiskAccess: true,
    }
  }
  const supplement = supplementFor(nodePlatform)
  if (supplement === null) throw new Error(`the translator capture doesn't run on ${nodePlatform} yet`)
  const binary = env.TAURI_BINARY
  if (binary === undefined || binary === '') {
    throw new Error(`the ${supplement.name} capture runs in its container; start it with \`${supplement.command}\``)
  }
  return {
    supplement,
    binary: () => binary,
    // The container is fresh, so one steady name can't meet an earlier run's leftovers, nor a port another server.
    makeDataDir: () => {
      mkdirSync(STEADY_DATA_DIR)
      return STEADY_DATA_DIR
    },
    mcpPort: () => Promise.resolve(STEADY_MCP_PORT),
    launchArgs: [],
    hasFullDiskAccess: false,
  }
}
