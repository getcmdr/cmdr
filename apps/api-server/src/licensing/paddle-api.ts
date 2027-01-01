import type { LicenseType } from './license'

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
interface PaddleConfig {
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

/** Thrown when the Paddle API is unreachable or returns a server error (not a "not found"). */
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

/**
 * Why Paddle turned a lookup down, for the log: its error code, or that the body wasn't its JSON (a
 * block page from the proxy in front of it). ❌ Never log `error.detail`: it quotes the transaction id.
 */
async function paddleReason(response: Response): Promise<string> {
  let json: unknown
  try {
    json = JSON.parse(await response.text())
  } catch {
    return 'not JSON'
  }
  const error = json && typeof json === 'object' ? (json as { error?: unknown }).error : null
  const code = error && typeof error === 'object' ? (error as { code?: unknown }).code : null
  // Paddle's codes are snake_case words. Nothing with a digit gets through, so no id can.
  return typeof code === 'string' && /^[a-z_]{1,64}$/.test(code) ? code : 'no error code'
}

/**
 * Get subscription status from Paddle API.
 * Returns null if transaction not found (Paddle 404).
 * Throws PaddleTransactionRefusedError if Paddle refuses the transaction lookup (403), and
 * PaddleApiError if the Paddle API is unreachable or answers anything else.
 */
export async function getSubscriptionStatus(
  transactionId: string,
  config: PaddleConfig,
): Promise<SubscriptionResult | null> {
  const baseUrl = config.environment === 'sandbox' ? 'https://sandbox-api.paddle.com' : 'https://api.paddle.com'

  const txnResult = await fetchTransaction(baseUrl, transactionId, config.apiKey)
  if (!txnResult) return null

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

  const subResult = await fetchSubscription(baseUrl, txnResult.subscriptionId, config.apiKey)
  if (!subResult) return null

  return {
    status: subResult.status,
    expiresAt: subResult.expiresAt ?? null,
    customData,
    customerId: txnResult.customerId,
  }
}

/**
 * Fetch transaction from Paddle API.
 * Returns null for 404 (transaction not found). Throws PaddleTransactionRefusedError on a 403 and
 * PaddleApiError on other failures.
 */
async function fetchTransaction(
  baseUrl: string,
  transactionId: string,
  apiKey: string,
): Promise<{
  subscriptionId: string | undefined
  customData: { organizationName?: string } | undefined
  customerId: string | null
} | null> {
  let response: Response
  try {
    response = await fetch(`${baseUrl}/transactions/${transactionId}`, {
      headers: { Authorization: `Bearer ${apiKey}` },
    })
  } catch (error) {
    throw new PaddleApiError(`Paddle API unreachable: ${error instanceof Error ? error.message : String(error)}`)
  }

  if (response.status === 404) {
    return null
  }
  if (!response.ok) {
    const message = `Paddle API returned HTTP ${String(response.status)} for transaction (${await paddleReason(response)})`
    throw response.status === 403 ? new PaddleTransactionRefusedError(message) : new PaddleApiError(message)
  }

  const json: unknown = await response.json()
  return extractTransactionData(json)
}

/**
 * Fetch subscription from Paddle API.
 * Returns null for 404 (subscription not found). Throws PaddleApiError on other failures.
 */
async function fetchSubscription(
  baseUrl: string,
  subscriptionId: string,
  apiKey: string,
): Promise<{ status: 'active' | 'expired' | 'canceled'; expiresAt: string | undefined } | null> {
  let response: Response
  try {
    response = await fetch(`${baseUrl}/subscriptions/${subscriptionId}`, {
      headers: { Authorization: `Bearer ${apiKey}` },
    })
  } catch (error) {
    throw new PaddleApiError(`Paddle API unreachable: ${error instanceof Error ? error.message : String(error)}`)
  }

  if (response.status === 404) {
    return null
  }
  if (!response.ok) {
    throw new PaddleApiError(
      `Paddle API returned HTTP ${String(response.status)} for subscription (${await paddleReason(response)})`,
    )
  }

  const json: unknown = await response.json()
  return extractSubscriptionData(json)
}

/** Unwraps the `{ data: ... }` envelope common to all Paddle API responses. */
function unwrapPaddleData(json: unknown): Record<string, unknown> | null {
  if (!json || typeof json !== 'object') return null
  const obj = json as Record<string, unknown>
  if (!obj.data || typeof obj.data !== 'object') return null
  return obj.data as Record<string, unknown>
}

/** Extract transaction data from Paddle API response */
function extractTransactionData(json: unknown): {
  subscriptionId: string | undefined
  customData: { organizationName?: string } | undefined
  customerId: string | null
} | null {
  const data = unwrapPaddleData(json)
  if (!data) return null

  const subscriptionId = typeof data.subscription_id === 'string' ? data.subscription_id : undefined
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

/** Extract subscription data from Paddle API response */
function extractSubscriptionData(json: unknown): {
  status: 'active' | 'expired' | 'canceled'
  expiresAt: string | undefined
} | null {
  const data = unwrapPaddleData(json)
  if (!data) return null

  const paddleStatus = typeof data.status === 'string' ? data.status : 'unknown'
  const status = mapPaddleStatus(paddleStatus)

  let expiresAt: string | undefined
  if (data.current_billing_period && typeof data.current_billing_period === 'object') {
    const period = data.current_billing_period as Record<string, unknown>
    expiresAt = typeof period.ends_at === 'string' ? period.ends_at : undefined
  }

  return { status, expiresAt }
}

/** Map Paddle subscription status to our status */
function mapPaddleStatus(paddleStatus: string): 'active' | 'expired' | 'canceled' {
  if (paddleStatus === 'active' || paddleStatus === 'trialing' || paddleStatus === 'past_due') {
    return 'active'
  }
  if (paddleStatus === 'canceled') {
    return 'canceled'
  }
  return 'expired'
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
