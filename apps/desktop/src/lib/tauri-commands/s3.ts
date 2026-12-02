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
  S3BucketVersioning,
  SavedS3Place,
} from '#lib/ipc/bindings.js'

/**
 * The saved S3 place a volume id names, or `null` when none does. A saved place
 * carries the provider the listing doesn't: what an edit form and a secret writer
 * need.
 *
 * ❗ By the `volumeId` the backend published, ❌ never a frontend twin of the hash
 * Rust mints from `(host, port, key id, bucket)`: an id spelled twice can drift.
 */
export async function knownS3PlaceOf(volumeId: string): Promise<SavedS3Place | null> {
  return (await commands.getKnownS3Places()).find((place) => place.volumeId === volumeId) ?? null
}

/**
 * Saves the secret access key for one ACCOUNT (a provider's endpoint plus an
 * access key id), so every bucket under that key connects silently.
 *
 * This call is the "remember the secret" switch: `hasServerSecret` reads it
 * back, `forgetServerSecret` turns it off (both in `servers.ts`), and there's no second flag that could
 * disagree with the store.
 *
 * Throws a `KeychainFailure` if the store refused, or if the provider's fields
 * make no endpoint.
 */
export const saveS3Credentials = unwrapVoidIpc(() => commands.saveS3Credentials, throwKeychainError)

/**
 * Whether a registered S3 place can come back on its own as it stands, the
 * backend's own answer. `no_stored_secret` is the one to warn about: the switch
 * is on and nothing is stored. `null` when nothing S3 is registered under that id.
 * Ask when a banner renders rather than polling; it can reach the Keychain.
 */
export const getS3UnattendedReconnect = forwardIpc(() => commands.getS3UnattendedReconnect)

/**
 * What a planned copy, move, or delete costs at each involved provider's list
 * prices, one entry per priced provider. Reads the dialog's settled scan preview
 * by `previewId`, never S3, so it's cheap to ask unconditionally once the scan
 * settles: it answers `[]` when neither end is a priced S3 place or the preview
 * isn't settled. Pricing model: `apps/desktop/src-tauri/src/s3_costs/DETAILS.md`.
 */
export const estimateOperationCost = forwardIpc(() => commands.estimateOperationCost)

/**
 * Whether the bucket a path is in keeps older versions (`enabled`, `suspended`,
 * `off`), for the delete dialog's note that deleted bytes stay billed. `null`
 * when unknown: not an S3 volume, the account root, a refusal, or no answer
 * inside the backend's deadline. The backend asks S3 once per bucket per
 * connection, so it's cheap to ask whenever a delete dialog opens.
 */
export const getS3BucketVersioning = forwardIpc(() => commands.getS3BucketVersioning)
