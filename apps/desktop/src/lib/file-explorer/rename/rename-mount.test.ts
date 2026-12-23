import { describe, it, expect } from 'vitest'
import type { RenameTarget } from './rename-state.svelte'
import { renameEditorRow } from './rename-mount'

function target(overrides: Partial<RenameTarget> = {}): RenameTarget {
  return {
    path: '/dir/file.txt',
    originalName: 'file.txt',
    parentPath: '/dir',
    isDirectory: false,
    nameKind: 'file',
    initiator: 'user',
    ...overrides,
  }
}

/** Drawn rows on these paths, from index 1 (below `..`). */
const rows = (...paths: string[]) => paths.map((path, i) => ({ file: { path }, globalIndex: i + 1 }))

describe('renameEditorRow (path-based identity)', () => {
  it('is the row on the target path, wherever the cursor is', () => {
    expect(renameEditorRow(target({ path: '/dir/b' }), rows('/dir/a', '/dir/b'), 2)).toBe(2)
    expect(renameEditorRow(target({ path: '/dir/b' }), rows('/dir/a', '/dir/b'), 1)).toBe(2)
  })

  it('is no row when the target is not drawn, or there is none', () => {
    expect(renameEditorRow(target({ path: '/dir/c' }), rows('/dir/a', '/dir/b'), 1)).toBeUndefined()
    expect(renameEditorRow(null, rows('/dir/file.txt'), 1)).toBeUndefined()
    expect(renameEditorRow(undefined, rows('/dir/file.txt'), 1)).toBeUndefined()
  })

  // A watcher diff that inserts or removes OTHER rows shifts every row's position but
  // never its path. Pre-fix (index identity) a different file that slid into the
  // target's old row got the editor.
  it('follows the target after a diff moved it', () => {
    expect(renameEditorRow(target({ path: '/dir/a' }), rows('/dir/0', '/dir/a'), 1)).toBe(2)
  })

  // A mounted share lists two look-alike files on one path. The field mounted on both rows.
  it('is the row under the cursor when two rows share the path', () => {
    const twins = rows('/dir/twin', '/dir/twin', '/dir/z')
    expect(renameEditorRow(target({ path: '/dir/twin' }), twins, 1)).toBe(1)
    expect(renameEditorRow(target({ path: '/dir/twin' }), twins, 2)).toBe(2)
    expect(renameEditorRow(target({ path: '/dir/twin' }), twins, 3)).toBe(1)
  })
})
