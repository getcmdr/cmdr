/**
 * Tier-3 tests for `LicenseSection.svelte`: a Personal install sees what its free license
 * covers and when it needs a commercial one, right above the two buttons; a licensed install
 * sees its own license facts and nothing that reads like an upsell.
 */

import { describe, it, expect, vi, beforeEach, onTestFinished } from 'vitest'
import { withPlatform } from '#lib/platform/test-platform.js'
import { mount, tick, unmount } from 'svelte'
import type { LicenseInfo, LicenseStatus, ManagedLicenseState } from '#lib/tauri-commands/index.js'

const { license } = vi.hoisted(() => ({
  license: {
    info: null as LicenseInfo | null,
    status: null as LicenseStatus | null,
    managed: null as ManagedLicenseState | null,
    /** The section's listener for a changed organization license, while it's mounted. */
    changed: null as (() => void) | null,
  },
}))
vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  getLicenseInfo: vi.fn(() => Promise.resolve(license.info)),
  getLicenseStatus: vi.fn(() => Promise.resolve(license.status)),
  getManagedLicenseState: vi.fn(() => Promise.resolve(license.managed)),
  onManagedLicenseChanged: vi.fn((handler: () => void) => {
    license.changed = handler
    return Promise.resolve(() => {
      license.changed = null
    })
  }),
  openExternalUrl: vi.fn(() => Promise.resolve()),
  emitExecuteCommand: vi.fn(() => Promise.resolve()),
}))

import LicenseSection from './LicenseSection.svelte'

async function mountSection(): Promise<HTMLElement> {
  const target = document.createElement('div')
  document.body.appendChild(target)
  mount(LicenseSection, { target })
  await settled()
  return target
}

async function settled(): Promise<void> {
  for (let i = 0; i < 10; i++) await Promise.resolve()
  await tick()
}

function buttonLabels(target: HTMLElement): string[] {
  return Array.from(target.querySelectorAll('.actions button')).map((b) => b.textContent.trim())
}

describe('LicenseSection', () => {
  beforeEach(() => {
    license.managed = null
    license.info = null
    license.status = { type: 'personal', showCommercialReminder: false }
  })

  it('lists what Personal includes and when work needs a commercial license, above the two buttons', async () => {
    onTestFinished(withPlatform('macos'))
    const target = await mountSection()
    const items = Array.from(target.querySelectorAll('.included-list li')).map((li) => li.textContent.trim())
    expect(items).toEqual([
      'Every file manager feature',
      'All your own Macs, for your personal use',
      'Automatic updates',
      'Cmdr AI, free during the beta, on your own API key or on-device',
    ])
    expect(target.querySelector('.commercial-line')?.textContent).toContain('needs a commercial license')
    expect(buttonLabels(target)).toEqual(['Enter license key', 'Get a license'])
    target.remove()
  })

  it.each([
    ['windows', 'All your own PCs, for your personal use'],
    ['linux', 'All your own computers, for your personal use'],
  ] as const)('names the machines the way %s does', async (platform, line) => {
    onTestFinished(withPlatform(platform))
    const target = await mountSection()
    const items = Array.from(target.querySelectorAll('.included-list li')).map((li) => li.textContent.trim())
    expect(items[1]).toBe(line)
    target.remove()
  })

  it('sizes its buttons like the other Settings buttons', async () => {
    const target = await mountSection()
    const buttons = Array.from(target.querySelectorAll('.actions button'))
    expect(buttons.length).toBe(2)
    for (const button of buttons) expect(button.classList.contains('btn-mini')).toBe(true)
    target.remove()
  })

  const orgLicense: LicenseInfo = {
    email: '',
    transactionId: '',
    issuedAt: '2026-01-01T00:00:00Z',
    organizationName: 'Test Org',
    licenseType: 'commercial_perpetual',
    shortCode: null,
    expiresAt: null,
  }

  it('says the organization manages the license, and offers no way to change it', async () => {
    license.info = orgLicense
    license.status = {
      type: 'commercial',
      licenseType: 'commercial_perpetual',
      organizationName: 'Test Org',
      expiresAt: null,
    }
    license.managed = 'active'
    const target = await mountSection()
    expect(target.textContent).toContain('Managed by your organization')
    expect(target.textContent).toContain('Test Org')
    expect(target.querySelector('.managed-detail')).toBeNull()
    expect(target.querySelectorAll('button')).toHaveLength(0)
    target.remove()
  })

  it.each([
    ['notWorking', 'Your IT team can fix this.'],
    ['waitingForServer', 'once it can reach the license server'],
  ] as const)('says what a %s key means, with no upsell and nothing to press', async (state, words) => {
    license.managed = state
    const target = await mountSection()
    expect(target.textContent).toContain('Managed by your organization')
    expect(target.querySelector('.managed-detail')?.textContent).toContain(words)
    expect(target.querySelector('.included')).toBeNull()
    expect(target.querySelectorAll('button')).toHaveLength(0)
    target.remove()
  })

  it('follows the organization’s license while it is open, and stops when it closes', async () => {
    const target = document.createElement('div')
    document.body.appendChild(target)
    const section = mount(LicenseSection, { target })
    await settled()
    expect(buttonLabels(target)).toEqual(['Enter license key', 'Get a license'])

    license.info = orgLicense
    license.managed = 'active'
    license.changed?.()
    await settled()
    expect(target.textContent).toContain('Managed by your organization')

    license.info = null
    license.managed = null
    license.changed?.()
    await settled()
    expect(buttonLabels(target)).toEqual(['Enter license key', 'Get a license'])

    await unmount(section)
    expect(license.changed).toBeNull()
    target.remove()
  })

  it('shows a licensed install its license, without the Personal list or the upsell line', async () => {
    license.info = {
      email: 'test_user_1@example.com',
      transactionId: 'txn_12345678',
      issuedAt: '2026-01-01T00:00:00Z',
      organizationName: null,
      licenseType: 'commercial_perpetual',
      shortCode: 'CMDR-AAAA-BBBB-CCCC',
      expiresAt: null,
    }
    license.status = {
      type: 'commercial',
      licenseType: 'commercial_perpetual',
      organizationName: null,
      expiresAt: null,
    }
    const target = await mountSection()
    expect(target.textContent).toContain('Commercial perpetual')
    expect(target.textContent).toContain('CMDR-AAAA-BBBB-CCCC')
    expect(target.querySelector('.included')).toBeNull()
    expect(target.querySelector('.commercial-line')).toBeNull()
    expect(buttonLabels(target)).toEqual(['Manage license key'])
    target.remove()
  })
})
