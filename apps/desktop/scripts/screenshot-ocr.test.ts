/**
 * Tests for the cache rules of the tracked OCR text: which images get read again, and
 * what the next file keeps.
 */

import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { describe, it, expect } from 'vitest'
import { imagesToRead, mergeOcrText, refreshOcrText, type OcrText } from './screenshot-ocr.ts'

const existing: OcrText = {
  'a.png': { sha256: 'aaa', lines: ['A'] },
  'b.png': { sha256: 'bbb', lines: ['B'] },
  'gone.png': { sha256: 'ggg', lines: ['G'] },
}

describe('imagesToRead', () => {
  it('reads only images whose hash moved or that have no entry', () => {
    const onDisk: Record<string, string> = { 'a.png': 'aaa', 'b.png': 'b2', 'c.png': 'ccc' }
    const read = imagesToRead(['a.png', 'b.png', 'c.png'], existing, (file) => onDisk[file] ?? null)
    expect(read).toEqual([
      { file: 'b.png', sha256: 'b2' },
      { file: 'c.png', sha256: 'ccc' },
    ])
  })

  it('reads nothing when the images are not on disk (CI, or a checkout without PNGs)', () => {
    expect(imagesToRead(['a.png', 'z.png'], existing, () => null)).toEqual([])
  })
})

describe('mergeOcrText', () => {
  it('keeps unchanged entries, takes fresh ones, drops what the report no longer names, and sorts', () => {
    const merged = mergeOcrText(['b.png', 'a.png'], existing, { 'b.png': { sha256: 'b2', lines: ['B2'] } })
    expect(Object.keys(merged)).toEqual(['a.png', 'b.png'])
    expect(merged['a.png']).toEqual(existing['a.png'])
    expect(merged['b.png']).toEqual({ sha256: 'b2', lines: ['B2'] })
  })
})

describe('refreshOcrText', () => {
  it("keeps the developer's own addresses out of what it read", () => {
    const dir = mkdtempSync(join(tmpdir(), 'cmdr-ocr-test-'))
    try {
      writeFileSync(join(dir, 'a.png'), 'image')
      const engine = (paths: readonly string[]) =>
        new Map(
          paths.map((path) => [
            path,
            ['homeshare on 192.168.7.8', 'Google Drive (someone@mail.test)', 'photos on box', 'Copy'],
          ]),
        )
      const text = refreshOcrText(
        dir,
        ['a.png'],
        {},
        () => {},
        engine,
        () => [{ shown: /photos on box/g, placeholder: 'testshare on testnas' }],
      )
      expect(text['a.png'].lines).toEqual([
        'testshare on 192.168.50.10',
        'Google Drive (test_user_1@example.com)',
        'testshare on testnas',
        'Copy',
      ])
    } finally {
      rmSync(dir, { recursive: true, force: true })
    }
  })
})
