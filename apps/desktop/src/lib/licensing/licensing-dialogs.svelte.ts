/**
 * What the license shows in the main window: the expiration and reminder popups at launch, the
 * About window, the license key dialog, and whether the title bar says "Personal use only". The
 * status itself is `licensing-store.svelte.ts`'s; `+page.svelte` renders off this.
 */

import {
  getCachedStatus,
  hideExpirationModal,
  isLicenseManaged,
  loadLicenseStatus,
  triggerValidationIfNeeded,
} from './licensing-store.svelte'
import { updateLicenseCommandName } from '#lib/commands/command-registry.js'
import { onManagedLicenseChanged, type LicenseStatus } from '#lib/tauri-commands/index.js'

export function createLicensingDialogs() {
  let showExpired = $state(false)
  let expiredOrgName = $state<string | null>(null)
  let expiredAt = $state('')
  let showCommercialReminder = $state(false)
  let showAbout = $state(false)
  let showLicenseKey = $state(false)
  /**
   * Whether the title bar says "Personal use only". Mirrors Rust's
   * `licensing::get_window_title` (a personal or an expired licence both count
   * as personal use; a commercial one gets the bare brand name). Starts false,
   * so the title reads "Cmdr" for the beat before the licence status loads.
   *
   * A boolean rather than the finished string: the title is a catalog key, so
   * deriving it from this makes it re-render on a language switch by
   * construction. Fetching the finished string from Rust left it in the
   * launch language until the next relaunch.
   */
  let isPersonalUse = $state(false)

  /** What the main window says about the license when no popup is open. */
  function show(licenseStatus: LicenseStatus): void {
    // Update command palette label to match native menu. With the organization's license there's no
    // key to enter, whatever that one is worth.
    updateLicenseCommandName(licenseStatus.type !== 'personal' || isLicenseManaged())

    // Window title: personal and expired both read as "personal use".
    isPersonalUse = licenseStatus.type !== 'commercial'
  }

  /** Follows the organization's license while the app runs. Never opens a popup. Returns the unsubscriber. */
  async function followManagedLicense(): Promise<() => void> {
    try {
      return await onManagedLicenseChanged(() => {
        loadLicenseStatus()
          .then(show)
          .catch(() => {
            // Like at launch: the app goes on with what it knew.
          })
      })
    } catch {
      // No backend (a page outside Tauri): there's nothing to follow.
      return () => {}
    }
  }

  /** At launch: reads the status from the cache (fast, no network) and opens the popup it asks for, if any. */
  async function load(): Promise<void> {
    try {
      const licenseStatus = await loadLicenseStatus()

      // Fire-and-forget: validate with server in background if needed.
      // Updates the cache silently; next launch picks up the result.
      void triggerValidationIfNeeded()

      if (licenseStatus.type === 'expired' && licenseStatus.showModal) {
        showExpired = true
        expiredOrgName = licenseStatus.organizationName
        expiredAt = licenseStatus.expiredAt
      }

      if (licenseStatus.type === 'personal' && licenseStatus.showCommercialReminder) {
        showCommercialReminder = true
      }

      show(licenseStatus)
    } catch {
      // License check failed (expected in E2E tests without Tauri backend)
      // App continues without license features
    }
  }

  return {
    get showExpired() {
      return showExpired
    },
    get expiredOrgName() {
      return expiredOrgName
    },
    get expiredAt() {
      return expiredAt
    },
    get showCommercialReminder() {
      return showCommercialReminder
    },
    get showAbout() {
      return showAbout
    },
    get showLicenseKey() {
      return showLicenseKey
    },
    get isPersonalUse() {
      return isPersonalUse
    },
    /** Whether one of the two launch popups is up, which other startup popups wait for. */
    get startupModalOpen() {
      return showExpired || showCommercialReminder
    },
    load,
    followManagedLicense,
    setAbout: (show: boolean) => {
      showAbout = show
    },
    setLicenseKey: (show: boolean) => {
      showLicenseKey = show
    },
    closeExpired: () => {
      showExpired = false
      hideExpirationModal()
    },
    closeCommercialReminder: () => {
      showCommercialReminder = false
    },
    closeAbout: () => {
      showAbout = false
    },
    closeLicenseKey: () => {
      showLicenseKey = false
      // The dialog writes the activated licence into the store before closing,
      // so the cached status is already the fresh one here.
      isPersonalUse = getCachedStatus()?.type !== 'commercial'
    },
    licenseKeyAccepted: () => {
      showLicenseKey = false
      // Refresh the window title and command palette label to reflect new license status
      updateLicenseCommandName(true)
      isPersonalUse = getCachedStatus()?.type !== 'commercial'
      // Show the About window so user can see their license status
      showAbout = true
    },
  }
}
