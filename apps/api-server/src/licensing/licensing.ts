import { Hono } from 'hono'
import {
  generateShortCode,
  isPaddleTransactionId,
  isValidNonce,
  isValidShortCode,
  mintLicenseKey,
  signKeyedValidationAnswer,
  signValidationAnswer,
  type LicenseType,
  type StoredLicense,
} from './license'
import { mintingSigner, parseTrustedKids, validationSigning, type LicenseSigner } from './signing-keys'
import { manualLicenses } from './manual-licenses'
import { adminLicenses } from './admin-licenses'
import { notifySale, saleNotices } from './sale-notices'
import { sendLicenseEmail, type EmailedLicense } from '../email/license'
import { sendDeviceCountAlert } from '../email/ops-alerts'
import { verifyPaddleWebhookMulti } from './paddle'
import {
  getSubscriptionStatus,
  getLicenseTypeFromPriceId,
  getCustomerDetails,
  getTransactionBusinessName,
  PaddleApiError,
  PaddleTransactionRefusedError,
  type ValidationResponse,
  type PriceIdMapping,
} from './paddle-api'
import { pruneStaleDevices, shouldAlert, type DeviceSet } from './device-tracking'
import { hasRevokingAdjustment, parseAdjustment, processAdjustment } from './refunds'
import {
  claimIssuance,
  classifyIssuance,
  classifyManualLicense,
  loadPaddleLicenseFacts,
  loadIssuance,
  loadManualLicense,
  markIssuanceDelivered,
  recordIssuedCodes,
  takeOverIssuance,
  type PaddleLicenseFacts,
} from './license-issuance'
import {
  type Bindings,
  type PaddleWebhookPayload,
  maxOrganizationNameLength,
  activationCountKey,
  enforceIpRateLimit,
  maxTransactionIdLength,
  redactEmail,
  getPaddleConfig,
  scheduleBackground,
} from '../types'
import { countOpsEvent, rejectedWebhookMessage } from '../ops-events'
import { utcDay } from './update-window'

const licensing = new Hono<{ Bindings: Bindings }>()

// Activate license - exchange short code for full cryptographic key
licensing.post('/activate', async (c) => {
  const limited = await enforceIpRateLimit(c.env.ACTIVATE_LIMITER, c.req)
  if (limited) return limited

  // The app also sends `trustedKids` here. Nothing reads it yet: a key it can't verify still comes
  // back, and the app says it needs a newer Cmdr. It's what a re-signed license would be picked by.
  const { code } = await c.req.json<{ code?: string; trustedKids?: unknown }>()

  if (!code || typeof code !== 'string' || code.length > 50) {
    return c.json({ error: 'Missing or invalid license code' }, 400)
  }

  const normalizedCode = code.trim().toUpperCase()

  if (!isValidShortCode(normalizedCode)) {
    return c.json({ error: 'Invalid license code format' }, 400)
  }

  // Look up the license data in KV
  const stored = await c.env.LICENSE_CODES.get<StoredLicense>(normalizedCode, 'json')

  if (!stored) {
    return c.json({ error: 'License code not found or expired' }, 404)
  }

  // Increment activation counter (fire-and-forget, non-blocking)
  const counterPromise = incrementActivationCount(c.env.LICENSE_CODES)
  try {
    c.executionCtx.waitUntil(counterPromise)
  } catch {
    // executionCtx unavailable (for example, in tests): await inline as fallback
    await counterPromise
  }

  return c.json({
    licenseKey: stored.fullKey,
    organizationName: stored.organizationName ?? null,
  })
})

/** Increment the KV activation counter. Failures are logged but never surface to the caller. */
async function incrementActivationCount(kv: KVNamespace): Promise<void> {
  try {
    const current = parseInt((await kv.get(activationCountKey)) ?? '0', 10)
    await kv.put(activationCountKey, String(current + 1))
  } catch (error) {
    console.error(
      'Activation counter increment failed (non-fatal):',
      error instanceof Error ? error.message : String(error),
    )
  }
}

const maxDeviceIdLength = 200
const deviceAlertThreshold = 6

// Validate license - called by app to check subscription status
licensing.post('/validate', async (c) => {
  const limited = await enforceIpRateLimit(c.env.VALIDATE_LIMITER, c.req)
  if (limited) return limited

  const body = await c.req.json<{
    transactionId?: string
    deviceId?: string
    nonce?: unknown
    trustedKids?: unknown
  }>()
  const { response, trackingPromise } = await handleValidation(body.transactionId, body.deviceId, c.env)
  if (trackingPromise) {
    c.executionCtx.waitUntil(trackingPromise)
  }
  // Only an answer bound to the app's nonce gets signed: without one it could be replayed. Apps
  // before signed answers send no nonce and read the plain fields, which stay beside it.
  const { transactionId, nonce } = body
  const signing = validationSigning(c.env, parseTrustedKids(body.trustedKids))
  if (
    response.status === 200 &&
    'status' in response.body &&
    typeof transactionId === 'string' &&
    transactionId.length <= maxTransactionIdLength &&
    isValidNonce(nonce) &&
    signing
  ) {
    const answer = { ...response.body, transactionId, nonce }
    const signedAnswer =
      signing.format === 'keyed'
        ? await signKeyedValidationAnswer(answer, signing.signer, new Date())
        : await signValidationAnswer(answer, signing.signer.privateKeyHex, new Date())
    return c.json({ ...response.body, signedAnswer }, 200)
  }
  return c.json(response.body, response.status)
})

/** Track a device for fair use monitoring. Never throws to callers (errors are logged). */
async function trackDevice(params: {
  seatTransactionId: string
  baseTransactionId: string
  customerId: string | undefined
  deviceId: string
  kv: KVNamespace
  deviceCounts: AnalyticsEngineDataset
  paddleConfig: { apiKey: string; environment: 'sandbox' | 'live' }
  smtp2goApiKey: string
}): Promise<void> {
  const kvKey = `devices:${params.seatTransactionId}`
  const now = new Date().toISOString()

  // Read current device set
  const stored = await params.kv.get<DeviceSet>(kvKey, 'json')
  const deviceSet: DeviceSet = stored ?? { devices: {} }

  // Add/update the device entry
  deviceSet.devices[params.deviceId] = now

  // Prune stale entries (older than 90 days)
  deviceSet.devices = pruneStaleDevices(deviceSet.devices, 90)

  const deviceCount = Object.keys(deviceSet.devices).length

  // Write Analytics Engine data point (fire-and-forget, non-blocking)
  params.deviceCounts.writeDataPoint({
    indexes: [params.seatTransactionId],
    blobs: [params.seatTransactionId, params.deviceId],
    doubles: [deviceCount],
  })

  // Alert if threshold crossed and not recently alerted
  if (shouldAlert(deviceCount, deviceSet.lastAlertedAt, deviceAlertThreshold)) {
    let customerEmail = 'unknown'
    if (params.customerId) {
      const customer = await getCustomerDetails(params.customerId, params.paddleConfig)
      if (customer) {
        customerEmail = customer.email
      }
    }

    await sendDeviceCountAlert({
      seatTransactionId: params.seatTransactionId,
      baseTransactionId: params.baseTransactionId,
      deviceCount,
      customerEmail,
      smtp2goApiKey: params.smtp2goApiKey,
      paddleEnvironment: params.paddleConfig.environment,
    })

    deviceSet.lastAlertedAt = now
  }

  // Single KV write (includes lastAlertedAt if alert was sent)
  await params.kv.put(kvKey, JSON.stringify(deviceSet))
}

/** Fetch subscription status, returning the answer to give on failure. */
async function fetchSubscriptionResult(
  baseTransactionId: string,
  paddleConfig: { apiKey: string; environment: 'sandbox' | 'live' },
  ledger: PaddleLicenseFacts,
  db: D1Database,
): Promise<
  | { ok: true; result: NonNullable<Awaited<ReturnType<typeof getSubscriptionStatus>>> }
  | { ok: false; body: ValidationResponse | { error: string }; status: 200 | 502 }
> {
  let result
  try {
    result = await getSubscriptionStatus(baseTransactionId, paddleConfig)
  } catch (error) {
    if (error instanceof PaddleApiError) {
      console.error('Paddle API error during validation:', error.message)
      if (error instanceof PaddleTransactionRefusedError) {
        return { ok: false, ...(await answerForRefusedLookup(baseTransactionId, ledger, db)) }
      }
      return { ok: false, body: { error: 'upstream_error' }, status: 502 }
    }
    throw error
  }

  if (!result) {
    return { ok: false, body: invalidResponse(), status: 200 }
  }

  return { ok: true, result }
}

/**
 * The answer where Paddle refuses the lookup (403). A one-time purchase we fulfilled and never revoked
 * is `active`: it has no state only Paddle knows, since it never ends and its refunds reach our ledger.
 * Everything else keeps the 502, so the app keeps what it had. ❌ Never `invalid`: Paddle also answers
 * 403 to a key it doesn't accept, and then that would revoke every license. DETAILS.md § Refused lookups.
 */
async function answerForRefusedLookup(
  baseTransactionId: string,
  ledger: PaddleLicenseFacts,
  db: D1Database,
): Promise<{ body: ValidationResponse | { error: string }; status: 200 | 502 }> {
  const unanswered = { body: { error: 'upstream_error' }, status: 502 } as const
  if (ledger.revoked || !ledger.isOneTimePurchase) return unanswered
  try {
    if (await hasRevokingAdjustment(db, baseTransactionId)) return unanswered
  } catch (error) {
    console.error('Ledger read failed during validation:', error instanceof Error ? error.message : String(error))
    return unanswered
  }
  console.log('Paddle refused the lookup, answered a one-time purchase from the ledger')
  return {
    body: {
      status: 'active',
      type: 'commercial_perpetual',
      organizationName: ledger.organizationName,
      expiresAt: null,
      updatesUntil: ledger.updatesUntil,
    },
    status: 200,
  }
}

/** Core validation logic, extracted to keep route handler complexity low. */
async function handleValidation(
  transactionId: string | undefined,
  deviceId: string | undefined,
  env: Bindings,
): Promise<{
  response: { body: ValidationResponse | { error: string }; status: 200 | 502 }
  trackingPromise: Promise<void> | null
}> {
  if (!transactionId || typeof transactionId !== 'string' || transactionId.length > maxTransactionIdLength) {
    return { response: { body: invalidResponse(), status: 200 }, trackingPromise: null }
  }

  // Anything outside Paddle's id namespace is one we issued by hand, and Paddle would 404 on it.
  if (!isPaddleTransactionId(transactionId)) {
    return { response: await validateManualLicense(transactionId, env.TELEMETRY_DB), trackingPromise: null }
  }

  const baseTransactionId = transactionId.replace(/-\d+$/, '')

  // A refund leaves the transaction `completed` in Paddle, so only our ledger knows about it. Anything
  // else comes from Paddle, except where it refuses the lookup (`answerForRefusedLookup`).
  const ledger = await readPaddleLedger(baseTransactionId, env.TELEMETRY_DB)
  if (ledger === 'unreadable') {
    return { response: { body: { error: 'upstream_error' }, status: 502 }, trackingPromise: null }
  }
  if (ledger.revoked) return { response: { body: invalidResponse(), status: 200 }, trackingPromise: null }

  const paddleConfig = getPaddleConfig(env)
  if (!paddleConfig) {
    console.error('No Paddle API key configured')
    return { response: { body: { error: 'upstream_error' }, status: 502 }, trackingPromise: null }
  }

  const fetchResult = await fetchSubscriptionResult(baseTransactionId, paddleConfig, ledger, env.TELEMETRY_DB)
  if (!fetchResult.ok) {
    return { response: { body: fetchResult.body, status: fetchResult.status }, trackingPromise: null }
  }

  const { result } = fetchResult
  const body = paddleValidationBody(result, ledger)

  // Device tracking: runs after the response is sent via waitUntil, never affects latency
  const validDeviceId = isValidDeviceId(deviceId)
  const trackingPromise = validDeviceId
    ? trackDeviceSafe({
        seatTransactionId: transactionId,
        baseTransactionId,
        customerId: result.customerId ?? undefined,
        deviceId: validDeviceId,
        kv: env.LICENSE_CODES,
        deviceCounts: env.DEVICE_COUNTS,
        paddleConfig,
        smtp2goApiKey: env.SMTP2GO_API_KEY,
      })
    : null

  return { response: { body, status: 200 }, trackingPromise }
}

/**
 * The answer for a live Paddle purchase. Status, type, and expiry come from Paddle; the name is the
 * one signed into the key, from our ledger, so the app shows the same name before and after its
 * first check-in. A row fulfilled before the ledger kept the name falls back to Paddle's
 * `custom_data`, truncated like fulfillment truncated it: that's exactly what those keys carry.
 *
 * Updates: a running subscription is entitled to them for as long as it runs, so it has no window of
 * its own (null). One that's over had them until the last day it paid for, or we don't know when, and
 * then we say nothing. ❌ Never the ledger's window, which is the first year's and says nothing about
 * the renewals. A one-time purchase gets the ledger's window.
 */
function paddleValidationBody(
  result: NonNullable<Awaited<ReturnType<typeof getSubscriptionStatus>>>,
  ledger: PaddleLicenseFacts,
): ValidationResponse {
  // Only a subscription ends, and Paddle can stop naming a billing period once it has. One canceled for
  // the end of its period is still `active` in Paddle until then.
  const hasEnded = result.status !== 'active'
  const isSubscription = hasEnded || result.expiresAt !== null
  const subscriptionWindow = hasEnded ? utcDay(result.expiresAt) : null
  return {
    status: result.status === 'canceled' ? 'expired' : result.status,
    type: isSubscription ? 'commercial_subscription' : 'commercial_perpetual',
    organizationName: ledger.organizationName ?? truncateOrgName(result.customData?.organizationName) ?? null,
    expiresAt: result.expiresAt,
    updatesUntil: isSubscription ? subscriptionWindow : ledger.updatesUntil,
  }
}

/**
 * Whether the purchase was refunded, the name signed into its keys, and its update window.
 * `unreadable` (the ledger read threw) answers 502 `upstream_error`, the same as a Paddle outage, so
 * the app keeps its cached status rather than reading a D1 blip as anything.
 */
async function readPaddleLedger(baseTransactionId: string, db: D1Database): Promise<PaddleLicenseFacts | 'unreadable'> {
  try {
    return await loadPaddleLicenseFacts(db, baseTransactionId)
  } catch (error) {
    console.error('Ledger read failed during validation:', error instanceof Error ? error.message : String(error))
    return 'unreadable'
  }
}

/**
 * Answer for a manually issued license out of the `license_issuance` ledger, which is the whole
 * record of it: there is no Paddle transaction behind a manual license.
 *
 * A ledger read that throws answers 502 `upstream_error`, exactly like a Paddle outage does, so the
 * app falls back to its cached status instead of dropping a working license to Personal.
 *
 * Device tracking doesn't run here: the fair-use alert resolves the customer through the Paddle
 * API, and a manual license has no Paddle customer to resolve.
 */
async function validateManualLicense(
  transactionId: string,
  db: D1Database,
): Promise<{ body: ValidationResponse | { error: string }; status: 200 | 502 }> {
  let record
  try {
    record = await loadManualLicense(db, transactionId)
  } catch (error) {
    console.error('Ledger read failed during validation:', error instanceof Error ? error.message : String(error))
    return { body: { error: 'upstream_error' }, status: 502 }
  }

  if (!record) return { body: invalidResponse(), status: 200 }

  const state = classifyManualLicense(record, Date.now())
  if (state === 'invalid') return { body: invalidResponse(), status: 200 }

  return {
    body: {
      status: state,
      type: record.licenseType,
      organizationName: record.organizationName,
      expiresAt: record.expiresAt,
      updatesUntil: record.updatesUntil,
    },
    status: 200,
  }
}

function isValidDeviceId(deviceId: unknown): string | null {
  if (typeof deviceId === 'string' && deviceId.length > 0 && deviceId.length <= maxDeviceIdLength) {
    return deviceId
  }
  return null
}

/** Wraps trackDevice in a try/catch so it never affects the validation response. */
async function trackDeviceSafe(params: Parameters<typeof trackDevice>[0]): Promise<void> {
  try {
    await trackDevice(params)
  } catch (error) {
    console.error('Device tracking error (non-fatal):', error instanceof Error ? error.message : String(error))
  }
}

/** Helper to create invalid response */
function invalidResponse(): ValidationResponse {
  return {
    status: 'invalid',
    type: null,
    organizationName: null,
    expiresAt: null,
  }
}

// Paddle webhook: a completed purchase mints licenses, a refund or chargeback revokes them
licensing.post('/webhook/paddle', async (c) => {
  const body = await c.req.text()
  const signature = c.req.header('Paddle-Signature') ?? ''

  // Verify webhook signature against both live and sandbox secrets
  const isValid = await verifyPaddleWebhookMulti(body, signature, [
    c.env.PADDLE_WEBHOOK_SECRET_LIVE,
    c.env.PADDLE_WEBHOOK_SECRET_SANDBOX,
  ])
  if (!isValid) {
    console.error('Webhook signature verification failed')
    await scheduleBackground(
      c,
      countOpsEvent(c.env.TELEMETRY_DB, 'webhook-signature-rejected', rejectedWebhookMessage('Paddle')),
    )
    return c.json({ error: 'Invalid signature' }, 401)
  }

  let payload: PaddleWebhookPayload
  try {
    payload = JSON.parse(body) as PaddleWebhookPayload
  } catch {
    console.error('Failed to parse webhook body as JSON')
    return c.json({ error: 'Invalid JSON' }, 400)
  }
  console.log('Received webhook:', payload.event_type)

  try {
    return await dispatchWebhookEvent(payload, c.env, (work) => scheduleBackground(c, work))
  } catch (error) {
    console.error('Webhook processing failed:', error instanceof Error ? error.message : String(error))
    return c.json({ error: 'Internal server error' }, 500)
  }
})

/** Route a verified webhook to its handler: a purchase mints, an adjustment may revoke, the rest is acknowledged. */
async function dispatchWebhookEvent(
  payload: PaddleWebhookPayload,
  env: Bindings,
  background: Background,
): Promise<Response> {
  if (payload.event_type === 'transaction.completed') {
    if (isSubscriptionFollowUp(payload.data?.origin)) {
      console.log('Subscription follow-up transaction, nothing to issue:', payload.data?.id, payload.data?.origin)
      return Response.json({ status: 'ignored', event: payload.event_type, origin: payload.data?.origin })
    }
    return await processCompletedTransaction(payload, env, background)
  }
  if (payload.event_type === 'adjustment.created' || payload.event_type === 'adjustment.updated') {
    const adjustment = parseAdjustment(payload.data)
    if (!adjustment) {
      console.error('Adjustment webhook without a usable adjustment id, transaction id, action, or status')
      return Response.json({ error: 'Invalid adjustment' }, { status: 400 })
    }
    return await processAdjustment(adjustment, payload.event_id ?? null, env)
  }
  return Response.json({ status: 'ignored', event: payload.event_type })
}

/**
 * Transactions Paddle creates on its own from an existing subscription: a renewal, a one-off charge,
 * a plan or seat change, a payment-method update. Each completes with a NEW `txn_` id, but the
 * buyer's key names the subscription's FIRST transaction and keeps validating through the
 * subscription's status, so fulfilling one would only mail a second, redundant set of licenses.
 * A missing or unknown origin still fulfills: a paying buyer left without a key is the worse miss.
 * (Origins from https://developer.paddle.com/webhooks/transactions/transaction-completed, 2026-10-06.)
 */
const subscriptionFollowUpOrigins: ReadonlySet<string> = new Set([
  'subscription_recurring',
  'subscription_charge',
  'subscription_update',
  'subscription_payment_method_change',
])

function isSubscriptionFollowUp(origin: string | undefined): boolean {
  return origin !== undefined && subscriptionFollowUpOrigins.has(origin)
}

/** Work that runs after the response is sent (`waitUntil`), so nobody waits on it. */
type Background = (work: Promise<void>) => Promise<void>

/** Process a completed Paddle transaction: claim it, mint licenses if needed, email them. */
async function processCompletedTransaction(
  payload: PaddleWebhookPayload,
  env: Bindings,
  background: Background,
): Promise<Response> {
  const purchaseData = extractPurchaseData(payload)
  if (!purchaseData) {
    console.error('Missing customer_id or transaction ID in webhook payload')
    return Response.json({ error: 'Missing customer_id or transaction ID' }, { status: 400 })
  }

  const claim = await claimFulfillment(env.TELEMETRY_DB, purchaseData.transactionId, payload.event_id ?? null)
  if (!claim.proceed) return claim.response

  console.log('Processing transaction:', purchaseData.transactionId, 'for customer:', purchaseData.customerId)

  // Determine Paddle API config (sandbox vs live based on PADDLE_ENVIRONMENT)
  const paddleConfig = getPaddleConfig(env)
  if (!paddleConfig) {
    console.error('No Paddle API key configured')
    return Response.json({ error: 'Server configuration error' }, { status: 500 })
  }

  // Fetch customer details from Paddle API
  const customer = await getCustomerDetails(purchaseData.customerId, paddleConfig)
  if (!customer) {
    console.error('Failed to fetch customer details for:', purchaseData.customerId)
    return Response.json({ error: 'Failed to fetch customer details' }, { status: 500 })
  }

  console.log('Customer:', redactEmail(customer.email))

  // Determine license type from price ID
  const priceIds: PriceIdMapping = {
    commercialSubscription: env.PRICE_ID_COMMERCIAL_SUBSCRIPTION,
    commercialPerpetual: env.PRICE_ID_COMMERCIAL_PERPETUAL,
  }
  // Unknown price IDs fall back to a subscription, for backwards compatibility
  const licenseType: LicenseType =
    (purchaseData.priceId ? getLicenseTypeFromPriceId(purchaseData.priceId, priceIds) : null) ??
    'commercial_subscription'

  const resolvedName = await resolveOrganizationName(purchaseData, paddleConfig)
  if (!resolvedName.ok) {
    return Response.json({ error: 'Failed to fetch the business for the transaction' }, { status: 500 })
  }
  const organizationName = resolvedName.name

  // Mint only when this claim has no codes yet. A redelivery that inherited codes re-sends those,
  // so a lost email costs a duplicate message, never a second set of usable licenses.
  let licenses: EmailedLicense[]
  if (claim.shortCodes.length === 0) {
    // One moment for every seat's key and the ledger row, so the ledger's date is the key's date.
    const issuedAt = new Date().toISOString()
    licenses = await mintLicenses({
      customerEmail: customer.email,
      transactionId: purchaseData.transactionId,
      quantity: purchaseData.quantity,
      licenseType,
      organizationName,
      issuedAt,
      signer: mintingSigner(env),
      kv: env.LICENSE_CODES,
    })
    await recordIssuedCodes(env.TELEMETRY_DB, {
      transactionId: purchaseData.transactionId,
      shortCodes: licenses.map((license) => license.shortCode),
      quantity: purchaseData.quantity,
      licenseType,
      customerEmail: customer.email,
      organizationName: organizationName ?? null,
      issuedAt,
    })
  } else {
    licenses = await readStoredLicenses(env.LICENSE_CODES, claim.shortCodes)
  }
  const shortCodes = licenses.map((license) => license.shortCode)

  await sendLicenseEmail({
    to: customer.email,
    customerName: customer.name ?? 'there',
    licenses,
    productName: env.PRODUCT_NAME,
    supportEmail: env.SUPPORT_EMAIL,
    smtp2goApiKey: env.SMTP2GO_API_KEY,
    organizationName,
    licenseType,
  })

  await markIssuanceDelivered(env.TELEMETRY_DB, purchaseData.transactionId, new Date())

  // Only now, with the buyer served: the sale notice to David is best-effort and never throws, so it
  // can't hold up Paddle's 200 or put a fulfilled purchase back up for retry (`sale-notices.ts`).
  await background(notifySale(env, purchaseData.transactionId).then(() => undefined))

  console.log('Licenses sent to:', redactEmail(customer.email), 'type:', licenseType, 'quantity:', shortCodes.length)
  return Response.json({
    status: 'ok',
    email: customer.email,
    licenseType,
    quantity: shortCodes.length,
  })
}

/** Either this delivery owns the fulfillment (with any codes it inherited), or it has a response. */
type ClaimOutcome = { proceed: true; shortCodes: string[] } | { proceed: false; response: Response }

/**
 * Decide whether this delivery should fulfill the transaction. Paddle redelivers the same event
 * (60 attempts over 3 days on live), and a captured webhook can be replayed, so the durable
 * `license_issuance` row is what keeps a purchase to one set of licenses. See `license-issuance.ts`.
 */
async function claimFulfillment(db: D1Database, transactionId: string, eventId: string | null): Promise<ClaimOutcome> {
  const now = new Date()
  if (await claimIssuance(db, { transactionId, eventId, now })) {
    return { proceed: true, shortCodes: [] }
  }

  const record = await loadIssuance(db, transactionId)
  if (!record) return { proceed: false, response: retryLater(transactionId) }

  const state = classifyIssuance(record, now.getTime())
  if (state === 'revoked') {
    console.log('Transaction was refunded, not fulfilling it:', transactionId)
    return { proceed: false, response: Response.json({ status: 'revoked', transactionId }) }
  }
  if (state === 'delivered') {
    console.log('Transaction already fulfilled:', transactionId)
    return { proceed: false, response: Response.json({ status: 'already_processed', transactionId }) }
  }
  if (state === 'in_flight') return { proceed: false, response: retryLater(transactionId) }

  // The claim went stale (a delivery died mid-flight). Take it over, unless another delivery got
  // there first, in which case this one steps aside.
  if (!(await takeOverIssuance(db, record, now))) return { proceed: false, response: retryLater(transactionId) }
  return { proceed: true, shortCodes: state === 'resend' ? record.shortCodes : [] }
}

/** Tell Paddle to redeliver: someone else is fulfilling this transaction right now. */
function retryLater(transactionId: string): Response {
  console.log('Fulfillment already in flight, asking Paddle to redeliver:', transactionId)
  return Response.json({ status: 'in_progress', transactionId }, { status: 503 })
}

/** Truncate organization name to max allowed length */
function truncateOrgName(name: string | null | undefined): string | undefined {
  return typeof name === 'string' ? name.slice(0, maxOrganizationNameLength) : undefined
}

/**
 * The organization a purchase's licenses are issued to. The business the buyer entered in Paddle's
 * checkout wins: it's the name on their invoice, entered beside a VAT id. Without one, the name
 * typed into our pricing page's modal (`custom_data.organizationName`) stands in.
 */
async function resolveOrganizationName(
  purchaseData: PurchaseData,
  paddleConfig: { apiKey: string; environment: 'sandbox' | 'live' },
): Promise<{ ok: true; name: string | undefined } | { ok: false }> {
  if (!purchaseData.businessId) return { ok: true, name: purchaseData.organizationName }
  try {
    const businessName = await getTransactionBusinessName(purchaseData.transactionId, paddleConfig)
    return { ok: true, name: truncateOrgName(businessName) ?? purchaseData.organizationName }
  } catch (error) {
    if (!(error instanceof PaddleApiError)) throw error
    console.error('Failed to fetch the business for:', purchaseData.transactionId, error.message)
    return { ok: false }
  }
}

interface PurchaseData {
  customerId: string
  transactionId: string
  priceId: string | undefined
  quantity: number
  organizationName: string | undefined
  /** Paddle `biz_...` when the buyer entered business details at checkout. */
  businessId: string | undefined
}

/** Extract purchase data from webhook payload (customer fetched separately via API) */
function extractPurchaseData(payload: PaddleWebhookPayload): PurchaseData | null {
  const customerId = payload.data?.customer_id
  const transactionId = payload.data?.id

  if (!customerId || !transactionId) return null

  return {
    customerId,
    transactionId,
    priceId: payload.data?.items?.[0]?.price?.id,
    quantity: payload.data?.items?.[0]?.quantity ?? 1,
    organizationName: truncateOrgName(payload.data?.custom_data?.organizationName),
    businessId: businessIdOf(payload),
  }
}

function businessIdOf(payload: PaddleWebhookPayload): string | undefined {
  const businessId = payload.data?.business_id
  return typeof businessId === 'string' && businessId.length > 0 ? businessId : undefined
}

/** Generate one signed license per seat and store each under its short code in KV. */
async function mintLicenses(params: {
  customerEmail: string
  transactionId: string
  quantity: number
  licenseType: LicenseType
  organizationName: string | undefined
  /** ISO 8601, signed into every seat; the same value goes on the ledger row. */
  issuedAt: string
  signer: LicenseSigner
  kv: KVNamespace
}): Promise<EmailedLicense[]> {
  const licenses: EmailedLicense[] = []

  for (let i = 0; i < params.quantity; i++) {
    // Generate the short code first so it can be embedded in the signed payload
    const shortCode = generateShortCode()

    const licenseData = {
      email: params.customerEmail,
      // Each license gets a unique transaction ID suffix for quantity > 1
      transactionId: params.quantity > 1 ? `${params.transactionId}-${String(i + 1)}` : params.transactionId,
      issuedAt: params.issuedAt,
      type: params.licenseType,
      organizationName: params.organizationName,
      shortCode,
    }

    const fullKey = await mintLicenseKey(licenseData, params.signer)
    const stored: StoredLicense = {
      fullKey,
      organizationName: params.organizationName,
    }
    await params.kv.put(shortCode, JSON.stringify(stored), {
      // Keys never expire - perpetual licenses last forever
      // For subscriptions, server validation handles expiry
    })

    licenses.push({ shortCode, fullKey })
  }

  return licenses
}

/**
 * The full keys behind codes an earlier delivery minted, so a resent email carries them too. A code
 * missing from KV still goes out on its own: holding back the whole email over it would leave the
 * buyer with nothing.
 */
async function readStoredLicenses(kv: KVNamespace, shortCodes: string[]): Promise<EmailedLicense[]> {
  return Promise.all(
    shortCodes.map(async (shortCode) => {
      const stored = await kv.get<StoredLicense>(shortCode, 'json')
      return stored ? { shortCode, fullKey: stored.fullKey } : { shortCode }
    }),
  )
}

// Minting and revoking hand-issued licenses, and listing everything we've ever issued, are their own
// features, mounted here so the licensing area stays one route module from `index.ts`'s point of view.
licensing.route('/', manualLicenses)
licensing.route('/', adminLicenses)
licensing.route('/', saleNotices)

export { licensing }
