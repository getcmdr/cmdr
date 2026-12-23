/** Tests for what each system's capture launches, and where one refuses to start. */

import { describe, it, expect } from 'vitest'
import { captureHost } from './capture-host.ts'

describe('captureHost', () => {
  it('keeps the macOS run on its own set, with every pass and the locale arguments', () => {
    const host = captureHost('darwin', {})
    expect(host.supplement).toBeNull()
    expect(host.hasFullDiskAccess).toBe(true)
    expect(host.launchArgs).toEqual([
      '-AppleLocale',
      'en_US',
      '-AppleLanguages',
      '(en-US)',
      '-AppleShowScrollBars',
      'WhenScrolling',
    ])
  })

  it('photographs the container’s binary on Linux, with no macOS-only launch', () => {
    const host = captureHost('linux', { TAURI_BINARY: '/target/Cmdr' })
    expect(host.supplement?.id).toBe('linux')
    expect(host.binary('')).toBe('/target/Cmdr')
    expect(host.hasFullDiskAccess).toBe(false)
    expect(host.launchArgs).toEqual([])
  })

  it('refuses to start where no capture runs, naming the command that does it', () => {
    expect(() => captureHost('linux', {})).toThrow('pnpm i18n:shots:linux')
    expect(() => captureHost('win32', { TAURI_BINARY: 'x' })).toThrow('win32')
  })
})
