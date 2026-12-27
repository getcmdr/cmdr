import { describe, expect, it } from 'vitest'
import { shortItemName } from './short-item-name'

describe('shortItemName', () => {
  it('leaves an ordinary name alone', () => {
    expect(shortItemName('/work/Quarterly report.key')).toBe('Quarterly report.key')
  })

  it('takes a long one out of the middle, so the extension stays', () => {
    const short = shortItemName(`/work/${'a'.repeat(200)} final.key`)
    expect(short).toHaveLength(39)
    expect(short).toMatch(/^a+…a+ final\.key$/)
  })
})
