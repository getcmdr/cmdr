/**
 * What the license dialog says when a key can't be checked by this version of Cmdr.
 */

import { afterEach, describe, expect, it, vi } from 'vitest'
import { mount, unmount } from 'svelte'
import LicenseKeyDialog from './LicenseKeyDialog.svelte'
import { tString } from '#lib/intl/messages.svelte.js'
import {
  commitLicense,
  getManagedLicenseState,
  onManagedLicenseChanged,
  verifyLicense,
} from '#lib/tauri-commands/index.js'

vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  // `parseActivationError` stays real: the wording hangs on it knowing the code.
  ...(await importOriginal<Record<string, unknown>>()),
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
  verifyLicense: vi.fn(),
  commitLicense: vi.fn(() => Promise.resolve()),
  getLicenseInfo: vi.fn(() => Promise.resolve(null)),
  getManagedLicenseState: vi.fn(() => Promise.resolve(null)),
  onManagedLicenseChanged: vi.fn(() => Promise.resolve(() => {})),
}))

let dialog: ReturnType<typeof mount> | undefined

afterEach(async () => {
  if (dialog) await unmount(dialog)
  dialog = undefined
  document.body.innerHTML = ''
})

describe('LicenseKeyDialog', () => {
  it('has no key field and no way to remove the license while the organization manages it', async () => {
    vi.mocked(getManagedLicenseState).mockResolvedValueOnce('notWorking')
    const target = document.createElement('div')
    document.body.appendChild(target)
    dialog = mount(LicenseKeyDialog, { target, props: { onClose: () => {}, onSuccess: () => {} } })

    await vi.waitFor(() => {
      expect(target.textContent).toContain(tString('licensing.section.managed'))
    })
    expect(target.textContent).toContain(tString('licensing.section.managedNotWorking'))
    expect(target.querySelector('input')).toBeNull()
    expect(target.textContent).not.toContain(tString('licensing.dialog.useDifferentKey'))
    expect(target.textContent).toContain(tString('licensing.dialog.close'))
  })

  it('closes when the organization takes the license over while a key is being entered', async () => {
    const onClose = vi.fn()
    const target = document.createElement('div')
    document.body.appendChild(target)
    dialog = mount(LicenseKeyDialog, { target, props: { onClose, onSuccess: () => {} } })
    await vi.waitFor(() => {
      expect(target.querySelector('input')).not.toBeNull()
    })

    vi.mocked(getManagedLicenseState).mockResolvedValueOnce('active')
    vi.mocked(onManagedLicenseChanged).mock.lastCall?.[0]()

    await vi.waitFor(() => {
      expect(onClose).toHaveBeenCalledOnce()
    })
  })

  it('says a newer Cmdr is needed for a key signed with one this version doesn’t know, and stores nothing', async () => {
    vi.mocked(verifyLicense).mockRejectedValueOnce({ code: 'unknownSigningKey' })
    const target = document.createElement('div')
    document.body.appendChild(target)
    dialog = mount(LicenseKeyDialog, { target, props: { onClose: () => {}, onSuccess: () => {} } })
    const input = await vi.waitFor(() => {
      const found = target.querySelector('input')
      if (!found) throw new Error('the key field isn’t there yet')
      return found
    })

    input.value = 'v2.k9.cGF5bG9hZA==.c2lnbmF0dXJl'
    input.dispatchEvent(new Event('input', { bubbles: true }))
    input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))

    await vi.waitFor(() => {
      const alert = target.querySelector('[role="alert"]')?.textContent ?? ''
      expect(alert).toContain(tString('licensing.error.needsNewerCmdr'))
    })
    expect(target.textContent).toContain(tString('licensing.error.needsNewerCmdrHint'))
    expect(commitLicense).not.toHaveBeenCalled()
  })
})
