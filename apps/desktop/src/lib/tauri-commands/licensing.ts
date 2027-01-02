// License commands

import type { UnlistenFn } from '@tauri-apps/api/event'
import { commands, events, type AppStatus, type LicenseActivationError } from '#lib/ipc/bindings.js'
import { forwardIpc, throwIpcError, unwrapIpc } from './ipc-types'

export type { LicenseType, ManagedLicenseState, UpdateChoice, UpdateTerms } from '#lib/ipc/bindings.js'

/** The `THIRD-PARTY-NOTICES.md` inside this build, or `null` when it's missing. */
export function getThirdPartyNoticesPath(): Promise<string | null> {
  return commands.getThirdPartyNoticesPath()
}

/** Application license status */
export type LicenseStatus = AppStatus

/** License information. One the organization manages leaves `email`, `transactionId`, and `shortCode` empty. */
export interface LicenseInfo {
  email: string
  transactionId: string
  issuedAt: string
  organizationName: string | null
  licenseType: string | null
  shortCode: string | null
  // The end date signed into the key (RFC 3339), only on a dated license
  expiresAt: string | null
}

/** Result of verifying a license key without persisting it. */
export interface VerifyResult {
  info: LicenseInfo
  fullKey: string
  shortCode: string | null
}

/** Typed activation error returned by the backend. */
export type { LicenseActivationError } from '#lib/ipc/bindings.js'

/** Error codes from the license activation flow. */
export type LicenseActivationErrorCode = LicenseActivationError['code']

/** Every code, exhaustive by type: a variant the enum gains fails to compile until it's listed. */
const ACTIVATION_ERROR_CODES: Record<LicenseActivationErrorCode, true> = {
  invalidFormat: true,
  badEncoding: true,
  badSignature: true,
  badPayload: true,
  unknownSigningKey: true,
  shortCodeNotFound: true,
  networkError: true,
  serverError: true,
  serverBusy: true,
  storageError: true,
}

const validActivationErrorCodes = new Set<string>(Object.keys(ACTIVATION_ERROR_CODES))

/**
 * Parses a Tauri invoke error into a typed activation error.
 *
 * Tauri 2 serializes `Serialize`-implementing error types directly as the rejection value.
 * The value may arrive as a parsed object or as a JSON string (depending on Tauri version/config).
 */
export function parseActivationError(e: unknown): LicenseActivationError | null {
  // Case 1: already a parsed object with a `code` field
  if (typeof e === 'object' && e !== null && 'code' in e) {
    const obj = e
    if (typeof obj.code === 'string' && validActivationErrorCodes.has(obj.code)) {
      return e as LicenseActivationError
    }
  }

  // Case 2: JSON string (Tauri may wrap the serialized error in a string)
  if (typeof e === 'string') {
    try {
      const parsed: unknown = JSON.parse(e)
      if (typeof parsed === 'object' && parsed !== null && 'code' in parsed) {
        const obj = parsed
        if (typeof obj.code === 'string' && validActivationErrorCodes.has(obj.code)) {
          return parsed as LicenseActivationError
        }
      }
    } catch {
      // Not JSON, fall through
    }
  }

  return null
}

/**
 * Gets the current application license status.
 * @returns Current license status (personal, commercial, or expired)
 */
export const getLicenseStatus = forwardIpc(() => commands.getLicenseStatus)

/** Verifies a license key offline without writing anything to disk. */
export const verifyLicense = unwrapIpc(() => commands.verifyLicense)

/** Persists a verified license key to disk and updates caches. */
export const commitLicense = unwrapIpc(() => commands.commitLicense)

/**
 * Gets information about the current stored license.
 * @returns License info if a valid license is stored, null otherwise
 */
export const getLicenseInfo = forwardIpc(() => commands.getLicenseInfo)

/** How the license the organization manages is doing, or null when the license is the person's own business. */
export const getManagedLicenseState = forwardIpc(() => commands.getManagedLicenseState)

/** The organization's license came, went, or changed what it's worth. Ask for the status again. */
export function onManagedLicenseChanged(handler: () => void): Promise<UnlistenFn> {
  return events.managedLicenseChanged.listen(() => {
    handler()
  })
}

/**
 * Until when the license's updates run and what the person chose for afterwards, or null when there's nothing to say
 * (Personal, a subscription).
 */
export const getUpdateTerms = forwardIpc(() => commands.getUpdateTerms)

/** What to do with updates the license doesn't include. Can be changed anytime. */
export const chooseUpdates = forwardIpc(() => commands.chooseUpdates)

/** The question about this version is on screen, so it won't come back for it. */
export const markUpdateQuestionShown = forwardIpc(() => commands.markUpdateQuestionShown)

/** The end of updates or the person's choice changed. `chosen`: they just picked, in whichever window. */
export function onUpdateTermsChanged(handler: (change: { chosen: boolean }) => void): Promise<UnlistenFn> {
  return events.updateTermsChanged.listen((event) => {
    handler(event.payload)
  })
}

/**
 * Marks the expiration modal as shown to prevent showing it again.
 */
export const markExpirationModalShown = forwardIpc(() => commands.markExpirationModalShown)

/**
 * Marks the commercial reminder as dismissed (resets the 30-day timer).
 */
export const markCommercialReminderDismissed = forwardIpc(() => commands.markCommercialReminderDismissed)

/**
 * Resets all license data (debug builds only).
 */
export const resetLicense = forwardIpc(() => commands.resetLicense)

/**
 * Checks if the license needs re-validation with the server.
 * Should be called on app startup to determine if validateLicenseWithServer should be invoked.
 * @returns True if validation is needed (7+ days since last validation)
 */
export const needsLicenseValidation = forwardIpc(() => commands.needsLicenseValidation)

/**
 * Checks if a server validation has ever completed for the current license.
 * Returns false if the license was committed locally but never verified with the server.
 */
export const hasLicenseBeenValidated = forwardIpc(() => commands.hasLicenseBeenValidated)

/**
 * Validates the license with the license server.
 * If transactionId is provided, uses it directly (for pre-commit validation).
 * If omitted, reads from the stored license (for periodic re-validation).
 */
export async function validateLicenseWithServer(transactionId?: string): Promise<LicenseStatus> {
  const res = await commands.validateLicenseWithServer(transactionId ?? null)
  if (res.status === 'error') throwIpcError(res.error)
  return res.data
}
