/**
 * Where the AI suggestions dialog was (#1929): the cursor row of each group and its scroll,
 * kept across restarts in `app-status.json`. A shared `disk` Map backs a fake
 * `@tauri-apps/plugin-store`, as in `app-status-store.progress-dialog.test.ts`.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { loadSuggestedOpsPlace, saveSuggestedOpsPlace, type SuggestedOpsPlace } from './app-status-store'

const disk = vi.hoisted(() => new Map<string, unknown>())

vi.mock('@tauri-apps/plugin-store', () => ({
  load: vi.fn(() =>
    Promise.resolve({
      get: (key: string) => Promise.resolve(disk.get(key)),
      set: (key: string, value: unknown) => {
        disk.set(key, value)
        return Promise.resolve()
      },
      save: () => Promise.resolve(),
    }),
  ),
}))

vi.mock('./settings/store-path', () => ({
  resolveStorePath: (name: string) => Promise.resolve(name),
}))

const PLACE: SuggestedOpsPlace = {
  activeGroupId: 7,
  groups: { '7': { path: '/Users/test_user_1/Downloads/a.zip', index: 41, scrollTop: 380 } },
}

describe('the AI suggestions dialog place', () => {
  beforeEach(() => {
    disk.clear()
  })

  it('is empty until the dialog was used', async () => {
    expect(await loadSuggestedOpsPlace()).toEqual({ activeGroupId: null, groups: {} })
  })

  it('reads back what was saved', async () => {
    await saveSuggestedOpsPlace(PLACE)
    expect(await loadSuggestedOpsPlace()).toEqual(PLACE)
  })

  it('drops a malformed group entry and keeps the rest', async () => {
    disk.set('suggestedOpsPlace', {
      activeGroupId: 'seven',
      groups: { '7': PLACE.groups['7'], '8': { path: 3, index: -1 }, x: null },
    })
    expect(await loadSuggestedOpsPlace()).toEqual({ activeGroupId: null, groups: { '7': PLACE.groups['7'] } })
  })

  it('reads something that is not a place as empty', async () => {
    disk.set('suggestedOpsPlace', 'here')
    expect(await loadSuggestedOpsPlace()).toEqual({ activeGroupId: null, groups: {} })
  })
})
