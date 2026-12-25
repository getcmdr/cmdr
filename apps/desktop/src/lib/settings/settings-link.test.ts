import { beforeEach, describe, expect, it, vi } from 'vitest'

const { openSettingsWindow } = vi.hoisted(() => ({ openSettingsWindow: vi.fn(() => Promise.resolve()) }))

vi.mock('./settings-window', async (importOriginal) => ({
  ...(await importOriginal<typeof import('./settings-window')>()),
  openSettingsWindow,
}))

import { withCapabilitiesPossibleOn, withEveryCapability } from '#lib/platform/test-platform.js'
import {
  receiveSettingsLink,
  resetSettingsLinkForTesting,
  setWizardShowingForSettingsLink,
  settingsLinkTarget,
} from './settings-link'
import { settingsRegistry } from './settings-registry'
import { isSettingsSection } from './settings-section-lookup'
import { settingAnchorId } from './settings-window'

beforeEach(() => {
  vi.clearAllMocks()
  resetSettingsLinkForTesting()
  return withEveryCapability()
})

describe('settingsLinkTarget', () => {
  it("answers the setting's own section and row", () => {
    expect(settingsLinkTarget('indexing.askForEachDrive')).toEqual({
      section: ['Indexing', 'Drive indexing'],
      anchor: settingAnchorId('indexing.askForEachDrive'),
    })
  })

  it('has nowhere to go for no ID, an unknown one, or a name every object carries', () => {
    for (const id of [null, 'indexing.neverExisted', 'INDEXING.ASKFOREACHDRIVE', 'constructor', '__proto__']) {
      expect(settingsLinkTarget(id)).toBeNull()
    }
  })

  it('has nowhere to go for a hidden setting', () => {
    const hidden = settingsRegistry.filter((setting) => setting.hidden)
    expect(hidden.length).toBeGreaterThan(0)
    for (const { id } of hidden) expect(settingsLinkTarget(id), id).toBeNull()
  })

  it('has nowhere to go for a setting this OS has no row for', () => {
    // The whole Image indexing page is missing on Windows, and the menu bar row on macOS.
    expect(settingsLinkTarget('mediaIndex.enabled')).not.toBeNull()
    expect(settingsLinkTarget('appearance.menuBar')).not.toBeNull()
    withCapabilitiesPossibleOn('windows')
    expect(settingsLinkTarget('mediaIndex.enabled')).toBeNull()
    withCapabilitiesPossibleOn('macos')
    expect(settingsLinkTarget('appearance.menuBar')).toBeNull()
  })

  it.each(['macos', 'windows', 'linux'] as const)('never names a page that would render blank on %s', (platform) => {
    withCapabilitiesPossibleOn(platform)
    for (const { id } of settingsRegistry) {
      const target = settingsLinkTarget(id)
      if (target) expect(isSettingsSection(target.section), id).toBe(true)
    }
  })

  it('names only IDs the backend lets through', () => {
    // `settings_link/parse.rs`: the alphabet and `MAX_SETTING_ID_BYTES`.
    for (const { id } of settingsRegistry) expect(id).toMatch(/^[A-Za-z0-9._-]{1,128}$/)
  })
})

describe('receiveSettingsLink', () => {
  it('opens Settings at the setting, as its own surface', () => {
    receiveSettingsLink('indexing.askForEachDrive')
    expect(openSettingsWindow).toHaveBeenCalledExactlyOnceWith(
      'external-link',
      ['Indexing', 'Drive indexing'],
      settingAnchorId('indexing.askForEachDrive'),
    )
  })

  it('opens Settings normally when there is nothing to point at', () => {
    receiveSettingsLink('indexing.neverExisted')
    expect(openSettingsWindow).toHaveBeenCalledExactlyOnceWith('external-link', undefined, undefined)
  })

  it('waits for onboarding to close, then opens the newest link once', () => {
    setWizardShowingForSettingsLink(true)
    receiveSettingsLink('indexing.neverExisted')
    receiveSettingsLink('indexing.askForEachDrive')
    expect(openSettingsWindow).not.toHaveBeenCalled()

    setWizardShowingForSettingsLink(false)
    setWizardShowingForSettingsLink(false)
    expect(openSettingsWindow).toHaveBeenCalledExactlyOnceWith(
      'external-link',
      ['Indexing', 'Drive indexing'],
      settingAnchorId('indexing.askForEachDrive'),
    )
  })

  it('opens nothing when onboarding closes with no link waiting', () => {
    setWizardShowingForSettingsLink(true)
    setWizardShowingForSettingsLink(false)
    expect(openSettingsWindow).not.toHaveBeenCalled()
  })

  it('holds a link that named no setting too', () => {
    setWizardShowingForSettingsLink(true)
    receiveSettingsLink(null)
    setWizardShowingForSettingsLink(false)
    expect(openSettingsWindow).toHaveBeenCalledOnce()
  })
})
