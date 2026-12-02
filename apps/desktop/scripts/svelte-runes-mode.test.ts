import { describe, expect, it } from 'vitest'
import { compile } from 'svelte/compiler'
import { refuseLegacyOptOut, runesForOwnSource } from './svelte-runes-mode.ts'

const ownSourceDir = '/repo/apps/desktop/src/'
const runes = runesForOwnSource(ownSourceDir)
const refuse = refuseLegacyOptOut(ownSourceDir)

/** A component with no rune in it: Svelte would infer legacy mode for it on its own. */
const runeLessComponent = '<p>Hello</p>'

/** Svelte's compiled output imports this flag module only for a legacy component. */
function compilesAsLegacy(filename: string, source: string): boolean {
  return compile(source, { filename, runes, generate: 'client' }).js.code.includes('svelte/internal/flags/legacy')
}

describe('runesForOwnSource', () => {
  it('forces runes mode on our own components', () => {
    expect(runes({ filename: '/repo/apps/desktop/src/lib/ui/Toast.svelte' })).toBe(true)
  })

  it('leaves third-party and virtual components to Svelte inference', () => {
    expect(runes({ filename: '/repo/node_modules/@ark-ui/svelte/dist/Thing.svelte' })).toBeUndefined()
    expect(runes({ filename: '/repo/apps/desktop/src/node_modules/x/Thing.svelte' })).toBeUndefined()
    expect(runes({ filename: '~icons/lucide/x.svelte' })).toBeUndefined()
    expect(runes({ filename: '/repo/apps/desktop/src-tauri/Thing.svelte' })).toBeUndefined()
  })

  it('accepts a Windows path', () => {
    const windowsRunes = runesForOwnSource('C:\\repo\\apps\\desktop\\src')
    expect(windowsRunes({ filename: 'C:\\repo\\apps\\desktop\\src\\lib\\A.svelte' })).toBe(true)
  })

  it('compiles a rune-less component of ours in runes mode, and a library one as legacy', () => {
    expect(compilesAsLegacy('/repo/apps/desktop/src/lib/A.svelte', runeLessComponent)).toBe(false)
    expect(compilesAsLegacy('/repo/node_modules/lib/A.svelte', runeLessComponent)).toBe(true)
  })
})

describe('refuseLegacyOptOut', () => {
  it('fails the compile of our component that opts out of runes mode', () => {
    const file = '/repo/apps/desktop/src/lib/A.svelte'
    const code = '<svelte:options runes={ false } />\n<p>Hi</p>'
    expect(() => {
      refuse({ filename: file, code })
    }).toThrow(/runes=\{false\}/)
    const withOtherOptions = '<svelte:options namespace="svg" runes={false}/>'
    expect(() => {
      refuse({ filename: file, code: withOtherOptions })
    }).toThrow()
  })

  it.each([
    ['runes mode', '/repo/apps/desktop/src/lib/A.svelte', '<svelte:options runes />'],
    ['explicit runes mode', '/repo/apps/desktop/src/lib/A.svelte', '<svelte:options runes={true} />'],
    ['no options', '/repo/apps/desktop/src/lib/A.svelte', '<p>No options</p>'],
    ['a library opt-out', '/repo/node_modules/lib/A.svelte', '<svelte:options runes={false} />'],
  ])('lets %s through', (_label, filename, code) => {
    expect(() => {
      refuse({ filename, code })
    }).not.toThrow()
  })
})
