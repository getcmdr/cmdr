import { afterAll, beforeAll, describe, expect, it } from 'vitest'
import { createTestHarness } from 'wrangler'
import * as ed from '@noble/ed25519'
import {
  keyedValidationAnswerSignaturePrefix,
  licenseV2SignaturePrefix,
  validationAnswerSignaturePrefix,
  type LicenseData,
} from './license'

/**
 * Key rotation as a rehearsal, in the REAL Worker: the server is switched to the second dev key the way
 * `docs/guides/rotating-license-keys.md` switches production, then a license is minted, activated, and
 * validated. The app's half is `apps/desktop/src-tauri/src/licensing/rotation_rehearsal_test.rs`.
 *
 * ❌ Never give this harness its own compatibility settings (`production-runtime.test.ts` says why).
 */

const adminToken = 'test-admin-token'
const firstKey = ed.utils.randomSecretKey()
// ❌ TEST ONLY: the private half of the app's second dev key, public on purpose.
const secondKey = new TextEncoder().encode('cmdr-TEST-ONLY-dev-license-key-2')
const nonce = '0123456789abcdef0123456789abcdef'

function toHex(bytes: Uint8Array): string {
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, '0')).join('')
}

function base64ToBytes(base64: string): Uint8Array {
  return Uint8Array.from(atob(base64), (char) => char.charCodeAt(0))
}

const server = createTestHarness({
  workers: [
    {
      configPath: new URL('../../wrangler.toml', import.meta.url),
      secrets: {
        ED25519_PRIVATE_KEY: toHex(firstKey),
        ED25519_PRIVATE_KEY_K2: toHex(secondKey),
        LICENSE_SIGNING_KID: 'k2',
        ADMIN_API_TOKEN: adminToken,
      },
    },
  ],
})

/** Starting the harness builds the Worker and boots workerd, so it's slower than a normal test. */
beforeAll(async () => {
  await server.listen()
  await server.getWorker<{ TELEMETRY_DB: D1Database }>().applyD1Migrations('TELEMETRY_DB')
}, 60_000)

afterAll(async () => {
  await server.close()
})

async function post(path: string, body: Record<string, unknown>): Promise<{ status: number; body: unknown }> {
  const response = await server.fetch(`http://api.getcmdr.com${path}`, {
    method: 'POST',
    headers: { Authorization: `Bearer ${adminToken}`, 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  })
  return { status: response.status, body: JSON.parse(await response.text()) as unknown }
}

async function verifies(prefix: string, payload: string, signature: string, key: Uint8Array): Promise<boolean> {
  const message = new Uint8Array([...new TextEncoder().encode(prefix), ...base64ToBytes(payload)])
  return await ed.verifyAsync(base64ToBytes(signature), message, await ed.getPublicKeyAsync(key))
}

interface ValidateBody {
  status: string
  signedAnswer?: { payload: string; signature: string }
}

interface Minted {
  code: string
  fullKey: string
  transactionId: string
}

async function mint(note: string): Promise<Minted> {
  const { status, body } = await post('/admin/generate', { email: 'test_user_1@example.com', note })
  expect(status).toBe(200)
  return body as Minted
}

/** The key a short code is exchanged for. An app from before key ids sends no `trustedKids`. */
async function activate(code: string, trustedKids?: string[]): Promise<string> {
  const { status, body } = await post('/activate', { code, trustedKids })
  expect(status).toBe(200)
  return (body as { licenseKey: string }).licenseKey
}

async function validate(
  transactionId: string,
  trustedKids?: string[],
): Promise<{ status: string; payload: string; signature: string }> {
  const { body } = await post('/validate', { transactionId, nonce, trustedKids })
  const { status, signedAnswer } = body as ValidateBody
  return { status, payload: signedAnswer?.payload ?? '', signature: signedAnswer?.signature ?? '' }
}

describe('a server switched to the second signing key', () => {
  const trustedKids = ['k1', 'k2']

  it('mints a v2 license that activates and validates', async () => {
    const minted = await mint('Rotation rehearsal')

    const licenseKey = await activate(minted.code, trustedKids)
    expect(licenseKey).toBe(minted.fullKey)
    const [version, kid, payload, signature] = licenseKey.split('.')
    expect([version, kid]).toEqual(['v2', 'k2'])
    expect(await verifies(`${licenseV2SignaturePrefix}k2\n`, payload, signature, secondKey)).toBe(true)
    const license = JSON.parse(new TextDecoder().decode(base64ToBytes(payload))) as LicenseData
    expect(license.transactionId).toBe(minted.transactionId)

    const answer = await validate(license.transactionId, trustedKids)
    expect(answer.status).toBe('active')
    const prefix = `${keyedValidationAnswerSignaturePrefix}k2\n`
    expect(await verifies(prefix, answer.payload, answer.signature, secondKey)).toBe(true)
  })

  it('still hands the license over to an app that sends no trusted keys', async () => {
    const minted = await mint('Rotation rehearsal, older app')

    expect(await activate(minted.code)).toBe(minted.fullKey)
  })

  it('keeps answering older apps with the first key, in the format they read', async () => {
    const answer = await validate('manual-UNKNOWN2')

    expect(await verifies(validationAnswerSignaturePrefix, answer.payload, answer.signature, firstKey)).toBe(true)
    expect(JSON.parse(new TextDecoder().decode(base64ToBytes(answer.payload)))).not.toHaveProperty('kid')
  })
})
