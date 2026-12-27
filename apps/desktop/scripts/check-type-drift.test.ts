import { readFileSync } from 'node:fs'
import path from 'node:path'
import { describe, expect, it } from 'vitest'

import { findTypeDrift, frontendFiles, WIRE_FILE } from './check-type-drift-lib.ts'

const desktopDir = path.join(import.meta.dirname, '..')
const read = (file: string) => readFileSync(path.join(desktopDir, file), 'utf8')

const drift = (wire: string, frontend: string) => findTypeDrift(wire, [frontend]).drift

describe('the real types', () => {
  const wire = read(WIRE_FILE)
  const frontend = frontendFiles(desktopDir).map(read)

  it('match what Rust sends', () => {
    expect(findTypeDrift(wire, frontend).drift).toEqual([])
  })

  // One field per Rust file whose types the frontend writes by hand, at least.
  it.each([
    ['ListingStats', 'crates/cmdr-listing/src/stats.rs'],
    ['WriteOperationConfig', 'crates/cmdr-operations/src/types.rs'],
    ['OversizedFile', 'crates/cmdr-operations/src/types/errors/payloads.rs'],
    ['LocationInfo', 'crates/cmdr-fs/src/volume/location.rs'],
    ['FileEntry', 'crates/cmdr-fs/src/entry.rs'],
    ['ShareInfo', 'crates/cmdr-smb/src/types.rs'],
    ['KnownNetworkShare', 'crates/cmdr-network/src/known_shares.rs'],
    // The wrappers in `tauri-commands/`.
    ['DirStats', 'src-tauri/src/indexing'],
    ['LicenseInfo', 'src-tauri/src/licensing'],
    ['VolumeList', 'src-tauri/src/commands/volumes.rs'],
    ['VolumesChanged', 'src-tauri/src/volume_broadcast.rs'],
  ])('a field added to `%s` (%s) is seen', (name) => {
    const planted = wire.replace(`export type ${name} = {`, `export type ${name} = {\n  plantedField: number`)
    expect(planted).not.toBe(wire)

    const found = findTypeDrift(planted, frontend).drift

    expect(found).toHaveLength(1)
    expect(found[0]).toContain('.plantedField: Rust has this field')
  })

  it.each(['WriteOperationPhase', 'LocationCategory', 'AuthMode', 'AuthOptions', 'WriteOperationError'])(
    'a variant added to `%s` is seen',
    (name) => {
      // A short union is on one line, without the leading `|`.
      const planted = wire.replace(new RegExp(`(export type ${name} =)( ')?`), (_, head: string, oneLine?: string) =>
        oneLine ? `${head} 'planted_variant' | '` : `${head} 'planted_variant'`,
      )
      expect(planted).not.toBe(wire)

      expect(findTypeDrift(planted, frontend).drift).toEqual([
        `${name}: Rust has \`'planted_variant'\`, the frontend's type doesn't`,
      ])
    },
  )
})

describe('which types are compared', () => {
  it('leaves out an alias of a wire type, which has nothing written by hand', () => {
    const bindings = "import { type ScanConflict, type ShareInfo as Wire } from '#lib/ipc/bindings.js'\n"
    const wire = "export type ScanConflict = { path: string }\nexport type ShareInfo = { kind: 'a' }"
    expect(drift(wire, `${bindings}export type Conflict = ScanConflict\nexport type Kind = Wire['kind']`)).toEqual([])
    // Only from the bindings, and only while Rust still exports it.
    expect(drift(wire, 'export type Conflict = ScanConflict')[0]).toContain('Rust exports no `Conflict`')
    expect(drift('', `${bindings}export type Conflict = ScanConflict`)[0]).toContain('Rust exports no `Conflict`')
  })

  it('compares a name both of two files declare, in each', () => {
    const { drift: found } = findTypeDrift('export type ShareInfo = { name: string; port: number }', [
      'export interface ShareInfo { name: string }',
      'export interface ShareInfo { name: string; port: number }',
    ])
    expect(found).toEqual(["ShareInfo.port: Rust has this field, the frontend's type doesn't"])
  })

  it('compares a type exported apart from its declaration', () => {
    const wire = 'export type ShareInfo = { name: string }'
    expect(drift(wire, 'interface ShareInfo { port: number }\nexport type { ShareInfo }')).toHaveLength(2)
    expect(drift(wire, 'interface Local { name: string; port: number }\nexport { type Local as ShareInfo }')).toEqual([
      "ShareInfo.port: the frontend's type has this field, Rust doesn't",
    ])
    expect(drift(wire, 'interface Private { port: number }')).toEqual([])
  })

  it('asks for the fields an interface inherits, which it would not see', () => {
    expect(
      drift('export type ShareInfo = { name: string }', 'export interface ShareInfo extends Named { port: number }'),
    ).toEqual(["ShareInfo: write out the fields it inherits, so they're compared too"])
  })
})

describe('what counts as drift', () => {
  it('a field or value only the frontend has', () => {
    expect(
      drift('export type ShareInfo = { name: string }', 'export interface ShareInfo { name: string; old: number }'),
    ).toEqual(["ShareInfo.old: the frontend's type has this field, Rust doesn't"])
    expect(drift("export type AuthMode = 'a'", "export type AuthMode = 'a' | 'b'")).toEqual([
      "AuthMode: the frontend's type has `'b'`, Rust doesn't",
    ])
  })

  it('a field of another type, down through lists and aliases', () => {
    expect(drift('export type ShareInfo = { size: number }', 'export interface ShareInfo { size: string }')).toEqual([
      "ShareInfo.size: Rust has `number`, the frontend's type doesn't",
      "ShareInfo.size: the frontend's type has `string`, Rust doesn't",
    ])
    expect(
      drift('export type ShareInfo = { names: string[] }', 'export interface ShareInfo { names: readonly number[] }'),
    ).toHaveLength(2)
    expect(
      drift(
        "type Kind = 'x'\nexport type Kinds = 'a' | 'b'\nexport type ShareInfo = { kind: Kinds }",
        "export interface ShareInfo { kind: 'a' }",
      ),
    ).toEqual(["ShareInfo.kind: Rust has `'b'`, the frontend's type doesn't"])
  })

  it('a map of another value or key, whichever way it is spelled', () => {
    const wire = 'export type ShareInfo = { ids: { [key in string]: number | null } }'
    expect(drift(wire, 'export interface ShareInfo { ids: Record<string, number | null> }')).toEqual([])
    expect(drift(wire, 'export interface ShareInfo { ids: Record<string, string | null> }')).toEqual([
      "ShareInfo.ids[key]: Rust has `number`, the frontend's type doesn't",
      "ShareInfo.ids[key]: the frontend's type has `string`, Rust doesn't",
    ])
    expect(drift(wire, 'export interface ShareInfo { ids: Record<number, number | null> }')).toHaveLength(2)
  })

  it('a field inside one member of a tagged union', () => {
    expect(
      drift(
        "export type ListingStatus = { status: 'ready' } | { status: 'error'; message: string }",
        "export type ListingStatus = { status: 'ready' } | { status: 'error' }",
      ),
    ).toEqual(["ListingStatus `status: 'error'`.message: Rust has this field, the frontend's type doesn't"])
  })

  it('a null Rust may send that the frontend says never comes, and not the other way round', () => {
    const nullable = 'export type ShareInfo = { port: number | null }'
    expect(drift(nullable, 'export interface ShareInfo { port: number }')).toHaveLength(1)
    expect(drift(nullable, 'export interface ShareInfo { port?: number }')).toEqual([])
    expect(drift('export type ShareInfo = { port: number }', 'export interface ShareInfo { port?: number }')).toEqual(
      [],
    )
  })

  it('a type Rust no longer exports', () => {
    expect(drift('', 'export interface ShareInfo { name: string }')[0]).toContain('Rust exports no `ShareInfo`')
  })
})
