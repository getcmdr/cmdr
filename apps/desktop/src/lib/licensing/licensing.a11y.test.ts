/**
 * Tier 3 a11y tests for the licensing dialogs: About, Acknowledgements, the
 * commercial reminder, the expiration modal, and the license-key dialog.
 *
 * One file per component would cost about five times as much: `svelte-tests`
 * charges per test FILE, not per test (`docs/testing.md` § "What a test actually
 * costs"). Each block below keeps its component's own doc comment, props, and
 * assertions.
 *
 * No stub here disagrees between blocks: the five `#lib/tauri-commands` sets are
 * disjoint, so their union is what each block always saw, and `getCachedStatus`
 * was already a module-level mutable both the About and license-key blocks reset
 * in their own `beforeEach`. Every `#lib/*` stub spreads the real module first, so
 * a block that never stubbed one still sees its un-stubbed exports.
 */

import { describe, it, expect, vi, beforeEach, afterEach, onTestFinished } from 'vitest'
import { mount, tick } from 'svelte'
import { computeAccessibleDescription } from 'dom-accessibility-api'
import AboutWindow from './AboutWindow.svelte'
import AcknowledgementsDialog from './AcknowledgementsDialog.svelte'
import CommercialReminderModal from './CommercialReminderModal.svelte'
import ExpirationModal from './ExpirationModal.svelte'
import LicenseKeyDialog from './LicenseKeyDialog.svelte'
import RenewOffer from './RenewOffer.svelte'
import UpdateChoice from './UpdateChoice.svelte'
import UpdateChoiceDialog from './UpdateChoiceDialog.svelte'
import { openExternalUrl, type UpdateTerms } from '#lib/tauri-commands/index.js'
import { expectNoA11yViolations } from '#lib/test-a11y.js'

let mockCachedStatus: unknown = null
let mockLicenseInfo: unknown = null
let mockUpdateTerms: UpdateTerms | null = null

// The union of the licensing IPC the five dialogs reach for. The real module is
// spread first so a call outside the union behaves as it does un-merged.
vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
  openExternalUrl: vi.fn(() => Promise.resolve()),
  markCommercialReminderDismissed: vi.fn(() => Promise.resolve()),
  markExpirationModalShown: vi.fn(() => Promise.resolve()),
  verifyLicense: vi.fn(() => Promise.resolve({ info: {}, fullKey: '', shortCode: '' })),
  commitLicense: vi.fn(() => Promise.resolve()),
  validateLicenseWithServer: vi.fn(() => Promise.resolve(null)),
  getLicenseInfo: vi.fn(() => Promise.resolve(mockLicenseInfo)),
  getManagedLicenseState: vi.fn(() => Promise.resolve(null)),
  onManagedLicenseChanged: vi.fn(() => Promise.resolve(() => {})),
  resetLicense: vi.fn(() => Promise.resolve()),
  parseActivationError: vi.fn(() => null),
}))

vi.mock('./licensing-store.svelte', () => ({
  loadLicenseStatus: vi.fn(() => Promise.resolve()),
  getCachedStatus: () => mockCachedStatus,
  getCachedUpdateTerms: () => mockUpdateTerms,
  setCachedStatus: vi.fn(),
  isPendingVerification: () => false,
  setPendingVerification: vi.fn(),
}))

// `@tauri-apps/api/app` is dynamically imported when About mounts; stub it so
// getVersion() resolves without crashing.
vi.mock('@tauri-apps/api/app', () => ({
  getVersion: vi.fn(() => Promise.resolve('1.0.0')),
}))

// The real file is ~172 KB of generated JSON; a couple of representative rows
// exercise the same markup, including the URL-less case.
vi.mock('./load-third-party-packages', () => ({
  loadThirdPartyPackages: vi.fn(() =>
    Promise.resolve({
      rust: [
        { name: 'serde', version: '1.0.228', license: 'MIT OR Apache-2.0', url: 'https://github.com/serde-rs/serde' },
        { name: 'mystery', version: '1.0.0', license: 'MIT', url: '' },
      ],
      npm: [{ name: '@ark-ui/svelte', version: '5.22.1', license: 'MIT', url: 'https://ark-ui.com' }],
      vendored: [
        {
          name: 'Material Symbols',
          version: '',
          license: 'Apache-2.0',
          url: 'https://github.com/google/material-design-icons',
        },
      ],
    }),
  ),
}))

vi.mock('#lib/ui/toast/toast-store.svelte.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  addToast: vi.fn(() => 'id'),
}))

// These dialogs share one jsdom document, they portal into `document.body`, and
// axe resolves ARIA id references document-wide. Clearing between tests keeps each
// audit looking at its own dialog only.
afterEach(() => {
  document.body.innerHTML = ''
  mockUpdateTerms = null
})

/**
 * Tier 3 a11y tests for `AboutWindow.svelte`.
 *
 * About dialog shows app name, version, license info, and a few
 * external links. The license description varies with cached license
 * status (personal/commercial/expired). Tests cover the three
 * meaningful variants.
 */
describe('AboutWindow a11y', () => {
  beforeEach(() => {
    mockCachedStatus = null
  })

  it('personal license (no status) has no a11y violations', async () => {
    mockCachedStatus = null
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(AboutWindow, { target, props: { onClose: () => {} } })
    await tick()
    await expectNoA11yViolations(target)
  })

  it('commercial perpetual license has no a11y violations', async () => {
    mockCachedStatus = {
      type: 'commercial',
      licenseType: 'commercial_perpetual',
      organizationName: 'Acme Corp',
      expiresAt: null,
    }
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(AboutWindow, { target, props: { onClose: () => {} } })
    await tick()
    await expectNoA11yViolations(target)
  })

  it('commercial subscription license has no a11y violations', async () => {
    mockCachedStatus = {
      type: 'commercial',
      licenseType: 'commercial_subscription',
      organizationName: 'Acme Corp',
      expiresAt: '2027-01-01',
    }
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(AboutWindow, { target, props: { onClose: () => {} } })
    await tick()
    await expectNoA11yViolations(target)
  })

  it('expired license has no a11y violations', async () => {
    mockCachedStatus = {
      type: 'expired',
      expiredAt: '2025-12-01',
    }
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(AboutWindow, { target, props: { onClose: () => {} } })
    await tick()
    await expectNoA11yViolations(target)
  })
})

/**
 * Tier 3 a11y tests for `AcknowledgementsDialog.svelte`.
 *
 * The dialog has two states worth checking: the brief loading state before the
 * generated package list resolves, and the loaded state with the two long
 * link lists. The lists are the interesting case, since hundreds of links in a
 * scrollable region is where a11y usually goes wrong.
 */
describe('AcknowledgementsDialog a11y', () => {
  function mountDialog(): HTMLElement {
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(AcknowledgementsDialog, { target, props: { onClose: () => {} } })
    return target
  }

  /**
   * Waits for the dynamic package-list import to land. A fixed number of `tick()`s
   * isn't enough (the `import()` settles over an unknown number of macrotasks), and
   * getting this wrong silently re-runs the loading-state assertions instead of the
   * loaded ones.
   */
  async function waitForPackages(target: HTMLElement): Promise<void> {
    for (let attempt = 0; attempt < 100; attempt++) {
      await new Promise((resolve) => setTimeout(resolve, 5))
      await tick()
      if (target.querySelector('.package-list li')) return
    }
    throw new Error("The package list never rendered; the dialog's dynamic import didn't resolve")
  }

  it('has no a11y violations while the list is loading', async () => {
    const target = mountDialog()
    await tick()
    await expectNoA11yViolations(target)
  })

  it('has no a11y violations once the package lists are rendered', async () => {
    const target = mountDialog()
    await waitForPackages(target)
    // The four stubbed rows, never the real ~850: axe over the real list costs seconds
    // (10+ under coverage), which timed out on a loaded CI runner.
    expect(target.querySelectorAll('.package-list li')).toHaveLength(4)
    await expectNoA11yViolations(target)
  })
})

/**
 * Tier 3 a11y tests for `CommercialReminderModal.svelte`.
 */
describe('CommercialReminderModal a11y', () => {
  it('default render has no a11y violations', async () => {
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(CommercialReminderModal, { target, props: { onClose: () => {} } })
    await tick()
    await expectNoA11yViolations(target)
  })
})

/**
 * Tier 3 a11y tests for `ExpirationModal.svelte`.
 */
describe('ExpirationModal a11y', () => {
  it('with org name has no a11y violations', async () => {
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(ExpirationModal, {
      target,
      props: {
        organizationName: 'Acme Corp',
        expiredAt: '2025-03-01T00:00:00Z',
        onClose: () => {},
      },
    })
    await tick()
    await expectNoA11yViolations(target)
  })

  it('without org name has no a11y violations', async () => {
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(ExpirationModal, {
      target,
      props: {
        organizationName: null,
        expiredAt: '2025-03-01T00:00:00Z',
        onClose: () => {},
      },
    })
    await tick()
    await expectNoA11yViolations(target)
  })
})

/**
 * Tier 3 a11y tests for `LicenseKeyDialog.svelte`.
 *
 * Dialog has three rendered branches: loading (short-lived), entry
 * (no existing license), and details (existing license). Entry is the
 * default for a fresh user; details shows the stored key info with a
 * "Use a different key" reset flow. Tests cover entry, details, and
 * the reset-confirm sub-state.
 */
describe('LicenseKeyDialog a11y', () => {
  beforeEach(() => {
    mockLicenseInfo = null
    mockCachedStatus = null
  })

  it('entry state (no existing license) has no a11y violations', async () => {
    mockLicenseInfo = null
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(LicenseKeyDialog, { target, props: { onClose: () => {}, onSuccess: () => {} } })
    // Flush the getLicenseInfo() microtask so `isLoading` flips to false.
    await new Promise((r) => setTimeout(r, 0))
    await tick()
    await expectNoA11yViolations(target)
  })

  // A failed activation used to be silent to a screen reader: the error was a bare `<p>`
  // inserted under the field. It now lands in an alert region that's there before it, and
  // the key field names it as its description.
  it('announces a failed activation and ties the error to the key field', async () => {
    const { verifyLicense } = await import('#lib/tauri-commands/index.js')
    vi.mocked(verifyLicense).mockRejectedValueOnce(new Error('bad key'))
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(LicenseKeyDialog, { target, props: { onClose: () => {}, onSuccess: () => {} } })
    await new Promise((r) => setTimeout(r, 0))
    await tick()

    const alert = target.querySelector('[role="alert"]')
    expect(alert).not.toBeNull()
    expect(alert?.textContent.trim()).toBe('')

    const input = target.querySelector('input') as HTMLInputElement
    input.value = 'CMDR-AAAA-BBBB-CCCC'
    input.dispatchEvent(new Event('input', { bubbles: true }))
    await tick()
    const activate = [...target.querySelectorAll('button')].find((b) => b.textContent.trim() === 'Activate')
    activate?.click()
    await new Promise((r) => setTimeout(r, 0))
    await tick()

    const error = alert?.querySelector('.error-message')
    expect(error?.textContent.trim()).not.toBe('')
    expect(input.getAttribute('aria-invalid')).toBe('true')
    expect(computeAccessibleDescription(input)).toContain(error?.textContent.trim())
    await expectNoA11yViolations(target)
  })

  it('details state (existing commercial license) has no a11y violations', async () => {
    mockLicenseInfo = {
      organizationName: 'Acme Corp',
      licenseType: 'commercial_perpetual',
      shortCode: 'CMDR-ABCD-EFGH-1234',
      transactionId: 'txn-1',
    }
    mockCachedStatus = {
      type: 'commercial',
      licenseType: 'commercial_perpetual',
      organizationName: 'Acme Corp',
      expiresAt: null,
    }
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(LicenseKeyDialog, { target, props: { onClose: () => {}, onSuccess: () => {} } })
    await new Promise((r) => setTimeout(r, 0))
    await tick()
    await expectNoA11yViolations(target)
  })

  it('details state (subscription with expiry) has no a11y violations', async () => {
    mockLicenseInfo = {
      organizationName: 'Acme Corp',
      licenseType: 'commercial_subscription',
      shortCode: 'CMDR-WXYZ-1234-5678',
      transactionId: 'txn-2',
    }
    mockCachedStatus = {
      type: 'commercial',
      licenseType: 'commercial_subscription',
      organizationName: 'Acme Corp',
      expiresAt: '2027-01-01',
    }
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(LicenseKeyDialog, { target, props: { onClose: () => {}, onSuccess: () => {} } })
    await new Promise((r) => setTimeout(r, 0))
    await tick()
    await expectNoA11yViolations(target)
  })
})

/**
 * Updates that ended: what the dialogs say to someone whose license doesn't include this version, or the next one, and
 * the question itself with its two parts, which Settings > License shows too.
 */
describe('Updates that ended', () => {
  const NOT_COVERED = 'This version of Cmdr came out after your updates ended'
  const ended: UpdateTerms = {
    window: { kind: 'until', lastDay: '2027-10-21' },
    managed: false,
    hasEnded: true,
    coversRunningVersion: false,
    choice: 'personalUse',
    startsNext: null,
  }

  function linkUrls(target: HTMLElement): (string | null)[] {
    return Array.from(target.querySelectorAll('a')).map((link) => link.getAttribute('href'))
  }

  it('About names the state and links the renewal, not a new license', async () => {
    mockCachedStatus = { type: 'personal', showCommercialReminder: false }
    mockUpdateTerms = ended
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(AboutWindow, { target, props: { onClose: () => {} } })
    await tick()
    expect(target.textContent).toContain(NOT_COVERED)
    expect(linkUrls(target)).toContain('https://getcmdr.com/renew')
    expect(linkUrls(target)).not.toContain('https://getcmdr.com/pricing')
    await expectNoA11yViolations(target)
  })

  it('About leaves the renewal to IT for an organization’s license', async () => {
    mockUpdateTerms = { ...ended, managed: true }
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(AboutWindow, { target, props: { onClose: () => {} } })
    await tick()
    expect(target.textContent).toContain(NOT_COVERED)
    expect(linkUrls(target)).not.toContain('https://getcmdr.com/renew')
    expect(linkUrls(target)).not.toContain('https://getcmdr.com/pricing')
  })

  it('the reminder offers a renewal, never the price of a new license', async () => {
    mockUpdateTerms = ended
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(CommercialReminderModal, { target, props: { onClose: () => {} } })
    await tick()
    expect(target.textContent).toContain(NOT_COVERED)
    expect(target.textContent).not.toContain('$59')
    // One way to renew, the button.
    expect(linkUrls(target)).toEqual([])
    expect(target.textContent).not.toContain('Want new versions')
    Array.from(target.querySelectorAll('button'))
      .find((button) => button.textContent.trim() === 'Renew license')
      ?.click()
    expect(openExternalUrl).toHaveBeenLastCalledWith('https://getcmdr.com/renew')
    await expectNoA11yViolations(target)
  })

  it.each([true, false])(
    'the two choices are a named group, with this version covered: %s',
    async (coversRunningVersion) => {
      const target = document.createElement('div')
      document.body.appendChild(target)
      mount(UpdateChoice, {
        target,
        props: {
          choice: 'stayOnVersion',
          coversRunningVersion,
          managed: false,
          ariaLabel: 'New versions',
          onChoose: vi.fn(),
        },
      })
      await tick()
      expect(target.querySelector('[role="radiogroup"]')?.getAttribute('aria-label')).toBe('New versions')
      expect(target.textContent.includes('stays valid for this version')).toBe(coversRunningVersion)
      await expectNoA11yViolations(target)
    },
  )

  it.each([
    [true, true, 'only your IT team can renew it'],
    [false, true, 'Want new versions for work too? Renew your license and they’ll keep coming.'],
    [false, false, 'Want to use this version for work? Renew your license.'],
  ])('the way to renew, managed: %s, this version covered: %s', async (managed, coversRunningVersion, words) => {
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(RenewOffer, { target, props: { managed, coversRunningVersion } })
    await tick()
    expect(target.textContent).toContain(words)
    expect(linkUrls(target)).toEqual(managed ? [] : ['https://getcmdr.com/renew'])
    await expectNoA11yViolations(target)
  })

  async function mountQuestion(managed: boolean) {
    const onChoose = vi.fn()
    const onClose = vi.fn()
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(UpdateChoiceDialog, {
      target,
      props: { version: '0.70.0', lastDay: '2027-10-21', managed, onChoose, onClose },
    })
    await tick()
    const button = (label: string) =>
      Array.from(target.querySelectorAll('button')).find((b) => b.textContent.trim() === label)
    return { target, onChoose, onClose, button }
  }

  it.each([
    [true, 'your IT team needs to renew the license'],
    [false, 'you’ll need to renew'],
  ])('the question says who renews, managed: %s', async (managed, words) => {
    const { target } = await mountQuestion(managed)
    expect(target.textContent).toContain(words)
  })

  it('the question chooses nothing by itself, and hands over what was picked', async () => {
    const { target, onChoose, onClose, button } = await mountQuestion(false)
    expect(target.textContent).toContain('updates until October 21, 2027, and Cmdr 0.70.0 came out after that')
    expect(target.querySelectorAll('input:checked')).toHaveLength(0)
    expect(button('Continue')?.disabled).toBe(true)
    target
      .querySelector('[role="dialog"]')
      ?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))
    expect(onChoose).not.toHaveBeenCalled()
    await expectNoA11yViolations(target)

    target.querySelector<HTMLInputElement>('input[value="stayOnVersion"]')?.click()
    await vi.waitFor(() => {
      expect(button('Continue')?.disabled).toBe(false)
    })
    button('Continue')?.click()
    expect(onChoose).toHaveBeenCalledExactlyOnceWith('stayOnVersion')

    button('Decide later')?.click()
    expect(onClose).toHaveBeenCalledOnce()
  })

  it('the question takes no key press meant for what was under it', async () => {
    vi.useFakeTimers()
    onTestFinished(() => {
      vi.useRealTimers()
    })
    const { target, onChoose, onClose } = await mountQuestion(false)
    expect(document.activeElement?.closest('[role="dialog"]')).toBeNull()
    for (const key of [' ', 'ArrowDown', 'Enter', 'a']) {
      const press = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true })
      document.activeElement?.dispatchEvent(press)
      expect(press.defaultPrevented, key).toBe(true)
    }
    expect(target.querySelectorAll('input:checked')).toHaveLength(0)
    expect(onChoose).not.toHaveBeenCalled()
    expect(onClose).not.toHaveBeenCalled()
  })

  it('the question points to IT when the organization manages the license', async () => {
    const { target } = await mountQuestion(true)
    expect(target.textContent).toContain('only your IT team can renew it')
    expect(linkUrls(target)).toEqual([])
    await expectNoA11yViolations(target)
  })
})
