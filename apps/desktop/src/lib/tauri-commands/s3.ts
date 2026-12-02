// S3 accounts: the account's secret, the unattended-reconnect query, and the
// list-price cost estimate a Copy, Move, or Delete dialog shows.
// Connecting, cancelling, disconnecting, pinning, and forgetting go through the
// protocol-agnostic `servers.ts`, which takes S3 places like any other.
//
// The model (an account is an endpoint plus an access key id; its places are
// buckets plus the account root) and every connect outcome:
// `crates/cmdr-s3/DETAILS.md`.

import { commands } from '#lib/ipc/bindings.js'
import type { SavedS3Place } from '#lib/ipc/bindings.js'
import { throwKeychainError } from '#lib/servers/keychain-failure.js'
import { forwardIpc, unwrapVoidIpc } from './ipc-types'

export type {
  ClashPlan,
  CostEstimate,
  CostEstimateRequest,
  KnownClash,
  S3ProviderChoice,
  S3UnattendedReconnect,
  SavedS3Place,
} from '#lib/ipc/bindings.js'

/**
 * The saved S3 place a volume id names, or `null` when none does.
 *
 * ❗ By the `volumeId` the backend published, ❌ never a frontend twin of the hash
 * Rust mints from `(host, port, key id, bucket)`.
 */
export async function knownS3PlaceOf(volumeId: string): Promise<SavedS3Place | null> {
  return (await commands.getKnownS3Places()).find((place) => place.volumeId === volumeId) ?? null
}

/** Throws `KeychainFailure` if the store refused or the provider fields make no endpoint. */
export const saveS3Credentials = unwrapVoidIpc(() => commands.saveS3Credentials, throwKeychainError)

export const getS3UnattendedReconnect = forwardIpc(() => commands.getS3UnattendedReconnect)

export const estimateOperationCost = forwardIpc(() => commands.estimateOperationCost)
