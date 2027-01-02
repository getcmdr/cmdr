import type { LicenseType } from './license'
import { utcDay } from './update-window'

/**
 * Response from /validate endpoint
 */
export interface ValidationResponse {
  status: 'active' | 'expired' | 'invalid'
  type: LicenseType | null
  organizationName: string | null
  expiresAt: string | null
  /**
   * The last UTC day of updates (`YYYY-MM-DD`), null for forever. Missing when we don't know (the app
   * then takes nothing away) and on every `invalid`. ❌ Never null for "unknown".
   */
  updatesUntil?: string | null
}

/**
 * Configuration for Paddle API
 */
export interface PaddleConfig {
  apiKey: string
  environment: 'sandbox' | 'live'
}

/** Result from subscription status check */
interface SubscriptionResult {
  status: 'active' | 'expired' | 'canceled'
  expiresAt: string | null
  customData: { organizationName?: string } | null
  customerId: string | null
}

/** Thrown when the Paddle API is unreachable or its answer isn't one we can trust (not a "not found"). */
export class PaddleApiError extends Error {
  constructor(message: string) {
    super(message)
    this.name = 'PaddleApiError'
  }
}

/**
 * Paddle answered 403 to a transaction lookup: it refused to say, which is neither "no such
 * purchase" (404) nor an outage. A 403 can mean our own key isn't accepted, or that Paddle
 * won't serve the lookup for reasons unrelated to the purchase. ❌ So never read it as `invalid`. Only the
 * transaction lookup throws it: a refused SUBSCRIPTION lookup stays a plain `PaddleApiError`, because
 * only Paddle knows whether a subscription still runs.
 */
export class PaddleTransactionRefusedError extends PaddleApiError {
  constructor(message: string) {
    super(message)
    this.name = 'PaddleTransactionRefusedError'
  }
}

/** The body as text, or null when the connection drops before it's all here. */
async function readBody(response: Response): Promise<string | null> {
  try {
    return await response.text()
  } catch {
    return null
  }
}

function parseJson(text: string | null): { json: unknown } | null {
  try {
    return text === null ? null : { json: JSON.parse(text) as unknown }
  } catch {
    return null
  }
}

/**
 * Why Paddle turned a lookup down: its error code, or that the body wasn't its JSON (a block page
 * from the proxy in front of it). For the log, and to know Paddle's own 404 from any other. ❌ Never
 * log `error.detail`: it quotes the transaction id.
 */
function refusalReason(body: string | null): string {
  const parsed = parseJson(body)
  if (!parsed) return 'not JSON'
  const { json } = parsed
  const error = json && typeof json === 'object' ? (json as { error?: unknown }).error : null
  const code = error && typeof error === 'object' ? (error as { code?: unknown }).code : null
  // Paddle's codes are snake_case words. Nothing with a digit gets through, so no id can.
  return typeof code === 'string' && /^[a-z_]{1,64}$/.test(code) ? code : 'no error code'
}

/**
 * What's wrong with a successful answer, in words of our own. ❌ Never quote a value from the body: it can carry an
 * id or a name.
 */
type UnreadableReason =
  | 'body broke off'
  | 'empty body'
  | 'not JSON'
  | 'no data'
  | 'other id'
  | 'unknown status'
  | 'no subscription id'
  | 'no billing period'

type Entity = 'transaction' | 'subscription'

/** A success that isn't the answer we asked for is a broken upstream, so `/validate` says 502, never a verdict. */
function unreadable(entity: Entity, reason: UnreadableReason): PaddleApiError {
  return new PaddleApiError(`Paddle API sent a success we can't read for ${entity} (${reason})`)
}

/**
 * Get subscription status from Paddle API.
 * Returns null if Paddle says there's no such transaction (its own 404).
 * Throws PaddleTransactionRefusedError if Paddle refuses the transaction lookup (403), and
 * PaddleApiError if the Paddle API is unreachable, or answers anything we can't read as the purchase.
 */
export async function getSubscriptionStatus(
  transactionId: string,
  config: PaddleConfig,
): Promise<SubscriptionResult | null> {
  const baseUrl = config.environment === 'sandbox' ? 'https://sandbox-api.paddle.com' : 'https://api.paddle.com'

  const api = { baseUrl, apiKey: config.apiKey }

  const transaction = await fetchEntity('transaction', transactionId, api)
  if (!transaction) return null
  const txnResult = readTransaction(transaction)

  const customData = txnResult.customData?.organizationName
    ? { organizationName: txnResult.customData.organizationName }
    : null

  // If no subscription, it's a one-time purchase (always active)
  if (!txnResult.subscriptionId) {
    return {
      status: 'active',
      expiresAt: null,
      customData,
      customerId: txnResult.customerId,
    }
  }

  const subscription = await fetchEntity('subscription', txnResult.subscriptionId, api)
  if (!subscription) return null
  const subResult = readSubscription(subscription)

  return {
    status: subResult.status,
    expiresAt: subResult.expiresAt,
    customData,
    customerId: txnResult.customerId,
  }
}

/**
 * Look one entity up by id. Null means Paddle itself says it doesn't exist, which `/validate` signs as
 * `invalid`, so it takes a 404 that carries Paddle's `not_found`: a proxy's 404 page and the
 * `invalid_url` of a moved endpoint say nothing about the purchase. Throws `PaddleApiError` on anything
 * else that isn't this entity's data (`PaddleTransactionRefusedError` on a transaction's 403).
 */
async function fetchEntity(
  entity: Entity,
  id: string,
  { baseUrl, apiKey }: { baseUrl: string; apiKey: string },
): Promise<Record<string, unknown> | null> {
  let response: Response
  try {
    response = await fetch(`${baseUrl}/${entity}s/${encodeURIComponent(id)}`, {
      headers: { Authorization: `Bearer ${apiKey}` },
    })
  } catch (error) {
    throw new PaddleApiError(`Paddle API unreachable: ${error instanceof Error ? error.message : String(error)}`)
  }

  const body = await readBody(response)
  if (!response.ok) {
    const reason = refusalReason(body)
    if (response.status === 404 && reason === 'not_found') return null
    const message = `Paddle API returned HTTP ${String(response.status)} for ${entity} (${reason})`
    throw response.status === 403 && entity === 'transaction'
      ? new PaddleTransactionRefusedError(message)
      : new PaddleApiError(message)
  }

  if (body === null) throw unreadable(entity, 'body broke off')
  if (body.trim() === '') throw unreadable(entity, 'empty body')
  const parsed = parseJson(body)
  if (!parsed) throw unreadable(entity, 'not JSON')
  const data = unwrapPaddleData(parsed.json)
  if (!data) throw unreadable(entity, 'no data')
  if (data.id !== id) throw unreadable(entity, 'other id')
  return data
}

/** Unwraps the `{ data: ... }` envelope common to all Paddle API responses. */
function unwrapPaddleData(json: unknown): Record<string, unknown> | null {
  if (!json || typeof json !== 'object') return null
  const obj = json as Record<string, unknown>
  if (!obj.data || typeof obj.data !== 'object' || Array.isArray(obj.data)) return null
  return obj.data as Record<string, unknown>
}

/** Every status Paddle documents for a transaction (https://developer.paddle.com/api-reference/transactions/get-transaction, 2027-01-02). */
const transactionStatuses: ReadonlySet<unknown> = new Set([
  'draft',
  'ready',
  'billed',
  'paid',
  'completed',
  'canceled',
  'past_due',
])

/** The fields we read off a transaction. `subscription_id` decides the license type, so it has to be there, null included. */
function readTransaction(data: Record<string, unknown>): {
  subscriptionId: string | null
  customData: { organizationName?: string } | undefined
  customerId: string | null
} {
  if (!transactionStatuses.has(data.status)) throw unreadable('transaction', 'unknown status')
  const subscriptionId = data.subscription_id
  if (subscriptionId !== null && (typeof subscriptionId !== 'string' || subscriptionId === '')) {
    throw unreadable('transaction', 'no subscription id')
  }
  const customerId = typeof data.customer_id === 'string' ? data.customer_id : null

  let customData: { organizationName?: string } | undefined
  if (data.custom_data && typeof data.custom_data === 'object') {
    const cd = data.custom_data as Record<string, unknown>
    customData = {
      organizationName: typeof cd.organizationName === 'string' ? cd.organizationName : undefined,
    }
  }

  return { subscriptionId, customData, customerId }
}

/**
 * Paddle's subscription statuses as ours, all five it documents
 * (https://developer.paddle.com/api-reference/subscriptions/get-subscription, 2027-01-02). One that
 * isn't here is unreadable, ❌ never `expired`: that would end a license over a word we don't know.
 */
const subscriptionStatuses: ReadonlyMap<unknown, 'active' | 'expired' | 'canceled'> = new Map([
  ['active', 'active'],
  ['trialing', 'active'],
  ['past_due', 'active'],
  ['canceled', 'canceled'],
  ['paused', 'expired'],
] as const)

/**
 * The fields we read off a subscription. Paddle's billing period is null only for a paused or canceled
 * one; a running one without an end would pass for a one-time purchase.
 */
function readSubscription(data: Record<string, unknown>): {
  status: 'active' | 'expired' | 'canceled'
  expiresAt: string | null
} {
  const status = subscriptionStatuses.get(data.status)
  if (!status) throw unreadable('subscription', 'unknown status')

  const period = data.current_billing_period
  if (period === null && status !== 'active') return { status, expiresAt: null }
  const endsAt = period && typeof period === 'object' ? (period as Record<string, unknown>).ends_at : null
  if (typeof endsAt !== 'string' || utcDay(endsAt) === undefined) {
    throw unreadable('subscription', 'no billing period')
  }
  return { status, expiresAt: endsAt }
}

/** One hung request must not hold up the cron tick it runs in. */
const listTimeoutMs = 20_000

export interface PaddlePage {
  data: Record<string, unknown>[]
  hasMore: boolean
}

/**
 * One page of a Paddle list, for the daily comparison (`refund-comparison.ts`). Throws
 * `PaddleApiError` on anything but a page we can read: an unreadable one must never pass for an empty
 * one, which would say "no refunds". Page on with `after`, set to the last id.
 */
export async function listPaddlePage(
  config: PaddleConfig,
  list: 'adjustments' | 'transactions',
  query: Record<string, string>,
): Promise<PaddlePage> {
  const baseUrl = config.environment === 'sandbox' ? 'https://sandbox-api.paddle.com' : 'https://api.paddle.com'
  let response: Response
  try {
    response = await fetch(`${baseUrl}/${list}?${new URLSearchParams(query).toString()}`, {
      headers: { Authorization: `Bearer ${config.apiKey}` },
      signal: AbortSignal.timeout(listTimeoutMs),
    })
  } catch (error) {
    throw new PaddleApiError(`Paddle API unreachable: ${error instanceof Error ? error.message : String(error)}`)
  }

  const body = await readBody(response)
  if (!response.ok) {
    const hint = response.status === 403 ? `. Does the API key have the ${list.slice(0, -1)}.read permission?` : ''
    throw new PaddleApiError(
      `Paddle API returned HTTP ${String(response.status)} for the ${list} list (${refusalReason(body)})${hint}`,
    )
  }

  const page = parseJson(body)?.json as
    | { data?: unknown; meta?: { pagination?: { has_more?: unknown } | null } | null }
    | null
    | undefined
  const hasMore = page?.meta?.pagination?.has_more
  if (!Array.isArray(page?.data) || typeof hasMore !== 'boolean' || (hasMore && page.data.length === 0)) {
    throw new PaddleApiError(`Paddle API sent a page of ${list} we can't read`)
  }
  return { data: recordList(page.data), hasMore }
}

/**
 * Determine license type from Paddle price ID.
 * This mapping needs to be updated when products are created in Paddle.
 */
export function getLicenseTypeFromPriceId(priceId: string, priceIds: PriceIdMapping): LicenseType | null {
  if (priceIds.commercialSubscription && priceId === priceIds.commercialSubscription) {
    return 'commercial_subscription'
  }
  if (priceIds.commercialPerpetual && priceId === priceIds.commercialPerpetual) {
    return 'commercial_perpetual'
  }
  return null
}

export interface PriceIdMapping {
  commercialSubscription?: string
  commercialPerpetual?: string
}

/**
 * Customer details from Paddle API. A Paddle customer carries no business: the business (name and
 * VAT id from checkout's business form) hangs off the transaction, `getTransactionBusinessName`.
 */
export interface CustomerDetails {
  email: string
  name: string | null
}

/**
 * Fetch customer details from Paddle API using customer ID.
 * Returns null if customer not found or API error.
 */
export async function getCustomerDetails(customerId: string, config: PaddleConfig): Promise<CustomerDetails | null> {
  const baseUrl = config.environment === 'sandbox' ? 'https://sandbox-api.paddle.com' : 'https://api.paddle.com'

  try {
    const response = await fetch(`${baseUrl}/customers/${customerId}`, {
      headers: { Authorization: `Bearer ${config.apiKey}` },
    })

    if (!response.ok) {
      console.error('Failed to fetch customer:', response.status)
      return null
    }

    const json: unknown = await response.json()
    return extractCustomerData(json)
  } catch (error) {
    console.error('Paddle API error fetching customer:', error)
    return null
  }
}

/** Extract customer data from Paddle API response */
function extractCustomerData(json: unknown): CustomerDetails | null {
  const data = unwrapPaddleData(json)
  if (!data) return null

  const email = typeof data.email === 'string' ? data.email : null
  if (!email) return null

  const name = typeof data.name === 'string' ? data.name : null

  return { email, name }
}

/**
 * The name of the business a transaction was invoiced to: what the buyer entered in the business
 * form of Paddle's checkout, as it stood when it was added to the transaction (Paddle's `include=
 * business` snapshot). Null when the transaction has no business. Throws `PaddleApiError` when
 * Paddle is unreachable or answers anything but a 200, including a 404: fulfillment only asks for a
 * transaction Paddle just told it about, so a miss is something to retry, never "no business".
 * (Shape per https://developer.paddle.com/api-reference/transactions/get-transaction, checked 2026-12-18.)
 */
export async function getTransactionBusinessName(transactionId: string, config: PaddleConfig): Promise<string | null> {
  const baseUrl = config.environment === 'sandbox' ? 'https://sandbox-api.paddle.com' : 'https://api.paddle.com'
  let response: Response
  try {
    response = await fetch(`${baseUrl}/transactions/${encodeURIComponent(transactionId)}?include=business`, {
      headers: { Authorization: `Bearer ${config.apiKey}` },
    })
  } catch (error) {
    throw new PaddleApiError(`Paddle API unreachable: ${error instanceof Error ? error.message : String(error)}`)
  }
  if (!response.ok) {
    throw new PaddleApiError(`Paddle API returned HTTP ${String(response.status)} for transaction business`)
  }
  const data = unwrapPaddleData(await response.json())
  if (!data) throw new PaddleApiError('Paddle API answered a transaction without its data')
  return stringField(data.business, 'name')
}

/** What the sale notice says about a purchase, read off Paddle's transaction with its customer and address. */
export interface SaleDetails {
  transactionId: string
  status: string
  /** ISO 8601: when Paddle billed it, or when the transaction was created if it never says. */
  billedAt: string | null
  currencyCode: string
  /** What the buyer paid, tax included, in the currency's smallest unit (cents), as Paddle sends it. */
  grandTotalMinor: number
  /** What reaches us after Paddle's fee and tax, in the same unit. Null when Paddle leaves it out. */
  earningsMinor: number | null
  productName: string | null
  priceName: string | null
  quantity: number
  /** ISO 3166-1 alpha-2, for example `DE`. */
  countryCode: string | null
  buyerName: string | null
  buyerEmail: string | null
  businessName: string | null
}

/**
 * Fetch one transaction with its customer, address, and business, for the sale notice.
 * Returns null on a 404. Throws `PaddleApiError` when Paddle is unreachable or answers otherwise.
 */
export async function getSaleDetails(transactionId: string, config: PaddleConfig): Promise<SaleDetails | null> {
  const baseUrl = config.environment === 'sandbox' ? 'https://sandbox-api.paddle.com' : 'https://api.paddle.com'
  let response: Response
  try {
    response = await fetch(
      `${baseUrl}/transactions/${encodeURIComponent(transactionId)}?include=customer,address,business`,
      { headers: { Authorization: `Bearer ${config.apiKey}` } },
    )
  } catch (error) {
    throw new PaddleApiError(`Paddle API unreachable: ${error instanceof Error ? error.message : String(error)}`)
  }
  if (response.status === 404) return null
  if (!response.ok) {
    throw new PaddleApiError(`Paddle API returned HTTP ${String(response.status)} for transaction`)
  }
  const data = unwrapPaddleData(await response.json())
  if (!data) throw new PaddleApiError('Paddle API answered a transaction without its data')
  return extractSaleDetails(transactionId, data)
}

function stringField(object: unknown, key: string): string | null {
  if (!object || typeof object !== 'object') return null
  const value = (object as Record<string, unknown>)[key]
  return typeof value === 'string' && value.length > 0 ? value : null
}

/** Paddle sends amounts as integer strings in the smallest unit ("5900" is $59.00). */
function minorAmount(value: string | null): number | null {
  if (value === null || !/^-?\d+$/.test(value)) return null
  return Number(value)
}

function recordList(value: unknown): Array<Record<string, unknown>> {
  return Array.isArray(value) ? (value as Array<Record<string, unknown>>) : []
}

function extractSaleDetails(transactionId: string, data: Record<string, unknown>): SaleDetails {
  const details = data.details && typeof data.details === 'object' ? (data.details as Record<string, unknown>) : {}
  const totals = details.totals
  const firstItem = recordList(data.items).at(0)
  const firstLineItem = recordList(details.line_items).at(0)
  return {
    transactionId,
    status: stringField(data, 'status') ?? 'unknown',
    billedAt: stringField(data, 'billed_at') ?? stringField(data, 'created_at'),
    currencyCode: stringField(data, 'currency_code') ?? stringField(totals, 'currency_code') ?? 'USD',
    grandTotalMinor: minorAmount(stringField(totals, 'grand_total')) ?? 0,
    earningsMinor: minorAmount(stringField(totals, 'earnings')),
    productName: stringField(firstLineItem?.product, 'name'),
    priceName: stringField(firstItem?.price, 'name'),
    quantity: typeof firstItem?.quantity === 'number' ? firstItem.quantity : 1,
    countryCode: stringField(data.address, 'country_code'),
    buyerName: stringField(data.customer, 'name'),
    buyerEmail: stringField(data.customer, 'email'),
    businessName: stringField(data.business, 'name'),
  }
}
