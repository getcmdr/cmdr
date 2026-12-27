/**
 * Fails when a hand-written frontend type no longer matches what Rust sends
 * (`check-type-drift-lib.ts` has what it compares and why).
 *
 * Run: `pnpm check type-drift`, or `node scripts/check-type-drift.ts` from `apps/desktop`.
 */

import { readFileSync } from 'node:fs'
import path from 'node:path'

import { findTypeDrift, frontendFiles, WIRE_FILE } from './check-type-drift-lib.ts'

// A missing file throws, so a moved one can't drop out of the comparison.
const desktopDir = path.join(import.meta.dirname, '..')
const read = (file: string) => readFileSync(path.join(desktopDir, file), 'utf8')

const { compared, drift } = findTypeDrift(read(WIRE_FILE), frontendFiles(desktopDir).map(read))

if (drift.length > 0) {
  console.log(`These hand-written types don't match what Rust sends (${WIRE_FILE}):\n`)
  for (const line of drift) console.log(`  ❌ ${line}`)
  console.log(
    '\nUpdate the frontend type, or regenerate the bindings if the Rust type is newer: `pnpm bindings:regen`.',
  )
  process.exit(1)
}
console.log(`${String(compared.length)} types in sync`)
