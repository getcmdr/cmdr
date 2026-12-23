/**
 * The Explorer menu labels' codegen. What it emits is held to the real catalogs, and to the app's own
 * language pick, by `src-tauri/src/intl/explorer_labels_test.rs`.
 */

import { describe, expect, it } from 'vitest'
import { emitExplorerLabels, explorerLabels } from './gen-explorer-labels-lib.ts'

describe('explorerLabels', () => {
  const key = 'settings.finderExtension.card'

  it('keeps a language that reads like English, so the search stops there', () => {
    const { labels } = explorerLabels({
      nl: { [key]: 'Open in Cmdr' },
      en: { [key]: 'Open in Cmdr' },
      'en-GB': {},
      'en-XA': { [key]: 'Ōpēn' },
    })
    expect(labels).toEqual([
      { language: 'en', script: 'latn', text: 'Open in Cmdr' },
      { language: 'nl', script: 'latn', text: 'Open in Cmdr' },
    ])
  })

  it('tells the two Chinese scripts apart, and names the regions that read Traditional once', () => {
    const { labels, defaultScripts, regionScripts } = explorerLabels({
      en: { [key]: 'e' },
      zh: { [key]: 's' },
      'zh-Hant': { [key]: 't' },
    })
    expect(labels.map(({ script, text }) => [script, text])).toEqual([
      ['latn', 'e'],
      ['hans', 's'],
      ['hant', 't'],
    ])
    expect(defaultScripts).toEqual([
      ['en', 'latn'],
      ['zh', 'hans'],
    ])
    expect(regionScripts.filter(([, region]) => region === 'tw')).toEqual([['zh', 'tw', 'hant']])
  })

  it('refuses a regional text the handler could not pick', () => {
    expect(() => explorerLabels({ es: { [key]: 'a' }, 'es-419': { [key]: 'b' }, en: { [key]: 'e' } })).toThrow(/es-419/)
  })

  it('refuses to generate from a catalog with no English label', () => {
    expect(() => explorerLabels({ de: { [key]: 'x' } })).toThrow()
  })

  it('escapes the text it emits', () => {
    expect(emitExplorerLabels(explorerLabels({ en: { [key]: 'a "b"' } }))).toContain(String.raw`text: "a \"b\""`)
  })
})
