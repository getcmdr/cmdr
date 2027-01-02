/**
 * A total order on version strings, by numeric dot-separated parts. A part that isn't all digits (like
 * `0-beta` in `0.62.0-beta.1`) sorts below any number, so a pre-release sits below its release; two such
 * parts compare as strings, and a missing part sorts lowest. Equal keys fall back to a string compare,
 * so only identical strings are equal. ❌ Never string `MAX`: it puts `0.9.0` above `0.10.0`.
 */
export function compareVersions(a: string, b: string): number {
  const partsA = a.split('.')
  const partsB = b.split('.')
  for (let i = 0; i < Math.max(partsA.length, partsB.length); i++) {
    const order = comparePart(partsA.at(i), partsB.at(i))
    if (order !== 0) return order
  }
  return a < b ? -1 : a > b ? 1 : 0
}

function comparePart(a: string | undefined, b: string | undefined): number {
  const numA = a !== undefined && /^\d+$/.test(a) ? Number(a) : null
  const numB = b !== undefined && /^\d+$/.test(b) ? Number(b) : null
  if (numA !== null && numB !== null) return numA - numB
  if (numA !== null) return 1
  if (numB !== null) return -1
  const textA = a ?? ''
  const textB = b ?? ''
  return textA < textB ? -1 : textA > textB ? 1 : 0
}
