/**
 * The settings-applier's live-apply wiring for `folderVisits.enabled`: off reaches the backend at
 * once, and nothing sent beside it can turn counting back on.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'

const setFolderVisitsEnabled = vi.fn<(enabled: boolean) => Promise<void>>(() => Promise.resolve())

/** What `folderVisits.enabled` reads as now. */
let stored = true

/** The change listener the applier registers, captured so the test can fire it. */
let changeListener: ((change: { id: string; value: unknown }) => void) | undefined

vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => {
  const actual = await importOriginal<Record<string, unknown>>()
  const noop = () => Promise.resolve()
  const stubbed: Record<string, unknown> = {}
  for (const key of Object.keys(actual)) {
    stubbed[key] = typeof actual[key] === 'function' ? noop : actual[key]
  }
  stubbed.setFolderVisitsEnabled = (enabled: boolean) => setFolderVisitsEnabled(enabled)
  return stubbed
})

vi.mock('#lib/settings/index.js', async (importOriginal) => {
  const actual = await importOriginal<typeof import('#lib/settings/index.js')>()
  return {
    ...actual,
    getSetting: (id: string) => (id === 'folderVisits.enabled' ? stored : actual.getSetting(id as never)),
    initializeSettings: vi.fn().mockResolvedValue(undefined),
    onSettingChange: (listener: (change: { id: string; value: unknown }) => void) => {
      changeListener = listener
      return () => {
        changeListener = undefined
      }
    },
  }
})

import { initSettingsApplier, cleanupSettingsApplier } from './settings-applier'

beforeEach(() => {
  setFolderVisitsEnabled.mockReset()
  setFolderVisitsEnabled.mockResolvedValue(undefined)
  stored = true
  changeListener = undefined
})

afterEach(() => {
  cleanupSettingsApplier()
})

/** Starts the applier, up to its own push at launch, which it doesn't wait for. */
async function launch() {
  await initSettingsApplier()
  await vi.waitFor(() => {
    expect(setFolderVisitsEnabled).toHaveBeenCalledOnce()
  })
}

function flip(value: boolean) {
  stored = value
  changeListener?.({ id: 'folderVisits.enabled', value })
}

describe('settings-applier: folderVisits.enabled', () => {
  it('pushes an off at launch', async () => {
    stored = false
    await launch()
    expect(setFolderVisitsEnabled.mock.calls).toEqual([[false]])
  })

  it('sends nothing while an earlier switch is on its way, then what the setting says by then', async () => {
    await launch()
    setFolderVisitsEnabled.mockClear()
    let arrived = () => {}
    setFolderVisitsEnabled.mockImplementationOnce(() => new Promise((resolve) => (arrived = resolve)))

    flip(true)
    await vi.waitFor(() => {
      expect(setFolderVisitsEnabled).toHaveBeenCalledOnce()
    })
    flip(true)
    flip(false)
    expect(setFolderVisitsEnabled).toHaveBeenCalledOnce()

    arrived()
    await vi.waitFor(() => {
      expect(setFolderVisitsEnabled).toHaveBeenCalledTimes(3)
    })
    expect(setFolderVisitsEnabled.mock.calls.slice(1)).toEqual([[false], [false]])
  })

  it('still sends the next switch after one that didn’t get through', async () => {
    await launch()
    setFolderVisitsEnabled.mockClear()
    setFolderVisitsEnabled.mockRejectedValueOnce(new Error('no backend'))
    flip(true)
    flip(false)
    await vi.waitFor(() => {
      expect(setFolderVisitsEnabled).toHaveBeenLastCalledWith(false)
    })
  })
})
