/**
 * Tests for the couplings of a system beside macOS: only its own texts, only where the picture
 * shows them, and never a byte outside the field it owns.
 */

import { describe, it, expect } from 'vitest'
import { hasOwnText, SUPPLEMENT_PLATFORMS, supplementFor } from './capture-platforms.ts'
import {
  coupleSupplement,
  keepPlaced,
  placeSupplementKeys,
  renderSupplementCoverage,
  supplementCoverage,
  trimToOwnText,
} from './supplement-coupling.ts'

const [linux] = SUPPLEMENT_PLATFORMS

const ENGLISH = {
  'x.reveal': '{platform, select, macos {Show in Finder} linuxGnome {Show in Files} other {Show in file manager}}',
  'x.trash': '{platform, select, windows {Move to the Recycle Bin} other {Move to trash}}',
  'x.secret': '{platform, select, macos {Saved in Keychain} other {Saved in your keyring}}',
  'x.ok': 'OK',
}

const CATALOG_FACTS = { english: ENGLISH, visibility: new Map() }

const image = (lines: string[]) => ({ sha256: 'x', lines })

describe('hasOwnText', () => {
  it('is true only where the system reads other words than macOS', () => {
    expect(hasOwnText(ENGLISH['x.reveal'], linux)).toBe(true)
    expect(hasOwnText(ENGLISH['x.secret'], linux)).toBe(true)
    // Windows' own branch is nothing to Linux, which reads what macOS reads.
    expect(hasOwnText(ENGLISH['x.trash'], linux)).toBe(false)
    expect(hasOwnText(ENGLISH['x.ok'], linux)).toBe(false)
  })
})

describe('supplementFor', () => {
  it('names a system with pictures of its own, and nothing for the macOS set', () => {
    expect(supplementFor('linux')?.id).toBe('linux')
    expect(supplementFor('darwin')).toBeNull()
  })
})

describe('trimToOwnText', () => {
  it('keeps the keys with their own text, and drops a surface left with none', () => {
    const report = {
      dialog: { screenshot: 'dialog.png', keys: ['x.ok', 'x.reveal', 'x.gone'] },
      plain: { screenshot: 'plain.png', keys: ['x.ok', 'x.trash'] },
    }
    expect(trimToOwnText(report, ENGLISH, linux)).toEqual({ dialog: { screenshot: 'dialog.png', keys: ['x.reveal'] } })
  })
})

describe('placeSupplementKeys', () => {
  const report = {
    menu: { screenshot: 'menu.png', keys: ['x.reveal', 'x.ok'] },
    dialog: { screenshot: 'dialog.png', keys: ['x.reveal', 'x.secret'] },
  }

  it('takes the first surface whose picture shows this system’s words', () => {
    const ocr = { 'menu.png': image(['Copy path']), 'dialog.png': image(['Show in Files', 'Saved in your keyring']) }
    expect([...placeSupplementKeys(report, ocr, CATALOG_FACTS, linux)]).toEqual([
      ['x.reveal', 'linux/dialog.png'],
      ['x.secret', 'linux/dialog.png'],
    ])
  })

  it('refuses a picture of the macOS words, and one nobody read', () => {
    expect(placeSupplementKeys(report, { 'menu.png': image(['Show in Finder']) }, CATALOG_FACTS, linux).size).toBe(0)
  })
})

describe('placeSupplementKeys, for a text no picture can show', () => {
  // Regression: the OS draws the window title, but “Preferences” also stands inside a command's
  // name, so the title was coupled to the shortcut list.
  it('never takes a look-alike as proof', () => {
    const surfaces = { list: { screenshot: 'list.png', keys: ['x.title'] } }
    const ocr = { 'list.png': image(['Open preferences']) }
    const english = { 'x.title': '{platform, select, macos {Settings} other {Preferences}}' }
    expect(placeSupplementKeys(surfaces, ocr, { english, visibility: new Map() }, linux).size).toBe(1)
    const visibility = new Map([['x.title', 'screenReader' as const]])
    expect(placeSupplementKeys(surfaces, ocr, { english, visibility }, linux).size).toBe(0)
  })
})

describe('keepPlaced', () => {
  it('drops a surface no key is placed on, and placing again gives the same answer', () => {
    const report = {
      menu: { screenshot: 'menu.png', keys: ['x.reveal'] },
      dialog: { screenshot: 'dialog.png', keys: ['x.reveal', 'x.secret'] },
    }
    const ocr = { 'menu.png': image(['Copy path']), 'dialog.png': image(['Show in Files']) }
    const placed = placeSupplementKeys(report, ocr, CATALOG_FACTS, linux)
    const kept = keepPlaced(report, placed, linux)
    expect(Object.keys(kept)).toEqual(['dialog'])
    expect(placeSupplementKeys(kept, ocr, CATALOG_FACTS, linux)).toEqual(placed)
  })
})

const CATALOG = `{
  "x.reveal": "${ENGLISH['x.reveal']}",
  "@x.reveal": {
    "description": "Button.",
    "screenshot": "dialog.png",
    "screenshotNote": "A note."
  },

  "x.ok": "OK",
  "@x.ok": {
    "description": "Button.",
    "screenshotLinux": "linux/old.png"
  }
}
`

describe('coupleSupplement', () => {
  it('sets its own field, clears a coupling nothing produces, and leaves every other byte', () => {
    const { text, stale } = coupleSupplement(CATALOG, 'screenshotLinux', new Map([['x.reveal', 'linux/a.png']]))
    expect(text).toBe(
      CATALOG.replace('"A note."', '"A note.",\n    "screenshotLinux": "linux/a.png"').replace(
        ',\n    "screenshotLinux": "linux/old.png"',
        '',
      ),
    )
    expect(stale).toEqual([
      { key: 'x.reveal', screenshot: 'linux/a.png', current: undefined },
      { key: 'x.ok', screenshot: undefined, current: 'linux/old.png' },
    ])
  })

  it('changes nothing on a second run', () => {
    const images = new Map([['x.reveal', 'linux/a.png']])
    const { text } = coupleSupplement(CATALOG, 'screenshotLinux', images)
    expect(coupleSupplement(text, 'screenshotLinux', images)).toEqual({ text, stale: [] })
  })
})

describe('supplementCoverage', () => {
  it('counts only the keys with their own text', () => {
    const areas = supplementCoverage(ENGLISH, new Map([['x.reveal', 'linux/a.png']]), linux)
    expect(areas).toEqual([{ area: 'x', total: 2, pictured: 1 }])
    expect(renderSupplementCoverage(areas, linux)).toContain('**1 / 2 keys have a Linux picture.**')
  })
})
