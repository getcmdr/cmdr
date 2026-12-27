import type { EnumOption } from './types'
import { formatRoundSize } from '#lib/units/byte-size.js'

/**
 * A preset size option built in base 1024, labelled with its IEC symbol in the UI
 * language ("100 MiB", "3 GiB"). A getter, so a language change relabels it live.
 */
export function binarySizeOption(byteCount: number): EnumOption {
  return {
    value: byteCount,
    get label() {
      return formatRoundSize(byteCount, 'binary')
    },
  }
}
