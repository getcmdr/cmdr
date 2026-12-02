// License commands

import { commands, type LicenseActivationError as BindingsLicenseActivationError } from '#lib/ipc/bindings.js'
import { forwardIpc, throwIpcError, unwrapIpc } from './ipc-types'

/** License types */
export type LicenseType = 'commercial_subscription' | 'commercial_perpetual'

/** Application license status */
export type LicenseStatus =
  | { type: 'personal'; showCommercialReminder: boolean }
  | { type: 'commercial'; licenseType: LicenseType; organizationName: string | null; expiresAt: string | null }
  | { type: 'expired'; organizationName: string | null; expiredAt: string; showModal: boolean }

/** License information from activation */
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

/**
 * Error codes from the license activation flow, read off the Rust `LicenseActivationError` enum's
 * bindings, so a new variant can't be missing here.
 */
export type LicenseActivationErrorCode = BindingsLicenseActivationError['code']

/** Typed activation error returned by the backend. */
export interface LicenseActivationError {
  code: LicenseActivationErrorCode
  detail?: string
}

/** Every code, exhaustive by type: a variant the enum gains fails to compile until it's listed. */
const ACTIVATION_ERROR_CODES: Record<LicenseActivationErrorCode, true> = {
  invalidFormat: true,
  badEncoding: true,
  badSignature: true,
  badPayload: true,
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

export const getLicenseStatus = forwardIpc(() => commands.getLicenseStatus)

export const verifyLicense = unwrapIpc(() => commands.verifyLicense)

export const commitLicense = unwrapIpc(() => commands.commitLicense)

export const getLicenseInfo = forwardIpc(() => commands.getLicenseInfo)

export const markExpirationModalShown = forwardIpc(() => commands.markExpirationModalShown)

export const markCommercialReminderDismissed = forwardIpc(() => commands.markCommercialReminderDismissed)

/** Resets all license data (debug builds only). */
export const resetLicense = forwardIpc(() => commands.resetLicense)

export const needsLicenseValidation = forwardIpc(() => commands.needsLicenseValidation)

export const hasLicenseBeenValidated = forwardIpc(() => commands.hasLicenseBeenValidated)

/**
 * Validates the license with the license server (explicit `transactionId` for pre-commit,
 * or stored license when omitted).
 */
export async function validateLicenseWithServer(transactionId?: string): Promise<LicenseStatus> {
  const res = await commands.validateLicenseWithServer(transactionId ?? null)
  if (res.status === 'error') throwIpcError(res.error)
  return res.data
}
