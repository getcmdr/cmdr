/**
 * Generate an Ed25519 key pair for license signing.
 *
 *   node scripts/generate-keys.js                   the pair for local dev, or a first setup
 *   node scripts/generate-keys.js --offline-backup  the production backup: printed, never saved
 *
 * IMPORTANT: Keep the private key SECRET. Never commit it.
 * The public key goes into the app. Rotating keys: docs/guides/rotating-license-keys.md
 */

import * as ed from '@noble/ed25519'
import { writeFileSync, mkdirSync } from 'fs'

const verificationFile = 'apps/desktop/src-tauri/src/licensing/verification.rs'
const runbook = 'docs/guides/rotating-license-keys.md'

async function generatePair() {
  const privateKey = ed.utils.randomSecretKey()
  const publicKey = await ed.getPublicKeyAsync(privateKey)

  // A pair that can't sign and verify is worth finding now, not on the day it's needed.
  const probe = new TextEncoder().encode('cmdr key pair check')
  if (!(await ed.verifyAsync(await ed.signAsync(probe, privateKey), probe, publicKey))) {
    throw new Error("The new pair didn't verify its own signature. Don't use it.")
  }
  return {
    privateKeyHex: Buffer.from(privateKey).toString('hex'),
    publicKeyHex: Buffer.from(publicKey).toString('hex'),
  }
}

/** Prints the pair and nothing else: no file, so nothing is left to delete. */
async function printOfflineBackup() {
  const { privateKeyHex, publicKeyHex } = await generatePair()
  console.log('PRIVATE KEY (into Bitwarden, and nowhere else):')
  console.log(privateKeyHex)
  console.log('\nPUBLIC KEY (into the app):')
  console.log(publicKeyHex)
  console.log(`\nNothing was saved to disk. Next steps: ${runbook}`)
}

async function saveDevPair() {
  const { privateKeyHex, publicKeyHex } = await generatePair()

  console.log('Generated Ed25519 key pair:\n')
  console.log('PRIVATE KEY (keep secret):')
  console.log(privateKeyHex)
  console.log('\nPUBLIC KEY (goes into the app):')
  console.log(publicKeyHex)

  // Save to files
  mkdirSync('keys', { recursive: true })
  writeFileSync('keys/private.key', privateKeyHex)
  writeFileSync('keys/public.key', publicKeyHex)

  console.log('\nKeys saved to:')
  console.log('  - keys/private.key (DO NOT COMMIT)')
  console.log('  - keys/public.key')
  console.log('\nFor local dev:')
  console.log('1. Set ED25519_PRIVATE_KEY in apps/api-server/.dev.vars')
  console.log(`2. Paste the public key into the k1 entry of DEV_KEYS in ${verificationFile},`)
  console.log('   and into the pinned copy in verification_test.rs beside it')
  console.log('\nNever replace the production k1 entry: that invalidates every license already sold.')
  console.log(`A new production key is a new entry: ${runbook}`)
}

const run = process.argv.includes('--offline-backup') ? printOfflineBackup : saveDevPair

run().catch((error) => {
  console.error(error)
  process.exitCode = 1
})
