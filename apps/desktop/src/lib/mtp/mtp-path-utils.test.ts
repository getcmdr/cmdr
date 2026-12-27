/**
 * Tests for MTP path utility functions
 */
import { describe, it, expect } from 'vitest'
import { parseMtpPath, constructMtpPath, getMtpDisplayPath } from './mtp-path-utils'

describe('parseMtpPath', () => {
  it('parses a valid MTP path with device and storage IDs', () => {
    const result = parseMtpPath('mtp://0-5/65537')
    expect(result).toEqual({
      deviceId: '0-5',
      storageId: 65537,
      path: '',
    })
  })

  it('parses a valid MTP path with nested path', () => {
    const result = parseMtpPath('mtp://0-5/65537/DCIM/Camera')
    expect(result).toEqual({
      deviceId: '0-5',
      storageId: 65537,
      path: 'DCIM/Camera',
    })
  })

  it('parses a valid MTP path with single folder', () => {
    const result = parseMtpPath('mtp://device-123/1/Documents')
    expect(result).toEqual({
      deviceId: 'device-123',
      storageId: 1,
      path: 'Documents',
    })
  })

  it('returns null for non-MTP paths', () => {
    expect(parseMtpPath('/Users/test')).toBeNull()
    expect(parseMtpPath('file://path')).toBeNull()
    expect(parseMtpPath('')).toBeNull()
  })

  it('returns null for invalid MTP paths', () => {
    expect(parseMtpPath('mtp://')).toBeNull()
    expect(parseMtpPath('mtp://device')).toBeNull()
    expect(parseMtpPath('mtp://device/notanumber')).toBeNull()
  })
})

describe('constructMtpPath', () => {
  it('constructs a base MTP path without inner path', () => {
    expect(constructMtpPath('0-5', 65537)).toBe('mtp://0-5/65537')
  })

  it('constructs a path with empty string inner path', () => {
    expect(constructMtpPath('0-5', 65537, '')).toBe('mtp://0-5/65537')
  })

  it('constructs a path with "/" inner path', () => {
    expect(constructMtpPath('0-5', 65537, '/')).toBe('mtp://0-5/65537')
  })

  it('constructs a path with nested inner path', () => {
    expect(constructMtpPath('0-5', 65537, 'DCIM/Camera')).toBe('mtp://0-5/65537/DCIM/Camera')
  })

  it('normalizes inner path with leading slash', () => {
    expect(constructMtpPath('0-5', 65537, '/DCIM/Camera')).toBe('mtp://0-5/65537/DCIM/Camera')
  })

  it('handles single folder path', () => {
    expect(constructMtpPath('device', 1, 'Downloads')).toBe('mtp://device/1/Downloads')
  })
})

describe('getMtpDisplayPath', () => {
  it('returns "/" for storage root', () => {
    expect(getMtpDisplayPath('mtp://0-5/65537')).toBe('/')
  })

  it('returns display path for nested path', () => {
    expect(getMtpDisplayPath('mtp://0-5/65537/DCIM/Camera')).toBe('/DCIM/Camera')
  })

  it('returns display path for single folder', () => {
    expect(getMtpDisplayPath('mtp://0-5/65537/Documents')).toBe('/Documents')
  })

  it('returns original path for non-MTP paths', () => {
    expect(getMtpDisplayPath('/Users/test')).toBe('/Users/test')
  })
})
