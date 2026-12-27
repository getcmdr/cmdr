import { describe, it, expect } from 'vitest'
import { truncateMiddle, formatFileCount } from './drag-image-renderer'

describe('truncateMiddle', () => {
  it('returns the name unchanged if shorter than max', () => {
    expect(truncateMiddle('short.txt', 36)).toBe('short.txt')
  })

  it('returns the name unchanged if exactly max length', () => {
    const name = 'a'.repeat(30) + '.json'
    expect(truncateMiddle(name, 35)).toBe(name)
  })

  it('truncates middle of long name preserving extension', () => {
    const name = 'this-is-a-very-long-filename-that-exceeds.txt'
    const result = truncateMiddle(name, 20)
    expect(result).toContain('\u2026')
    expect(result).toMatch(/\.txt$/)
    expect(result.length).toBeLessThanOrEqual(20)
  })

  it('handles names without extension', () => {
    const name = 'a-very-long-name-without-extension'
    const result = truncateMiddle(name, 15)
    expect(result).toContain('\u2026')
    expect(result.length).toBeLessThanOrEqual(15)
  })

  it('handles names with dot at start (hidden files)', () => {
    const name = '.very-long-hidden-configuration-file'
    const result = truncateMiddle(name, 15)
    expect(result.length).toBeLessThanOrEqual(15)
  })

  it('handles very short max length gracefully', () => {
    const name = 'longname.verylongext'
    const result = truncateMiddle(name, 5)
    expect(result.length).toBeLessThanOrEqual(5)
    expect(result).toContain('\u2026')
  })
})

describe('formatFileCount', () => {
  it('formats singular file count', () => {
    expect(formatFileCount(1)).toBe('1 file')
  })

  it('formats plural file count', () => {
    expect(formatFileCount(3)).toBe('3 files')
  })

  it('formats zero files', () => {
    expect(formatFileCount(0)).toBe('0 files')
  })

  it('formats large count', () => {
    expect(formatFileCount(1234)).toBe('1234 files')
  })
})
