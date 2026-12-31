import { describe, expect, it } from 'vitest'
import type { AttributesOverview, AttributesSummary } from '#lib/ipc/bindings.js'
import {
  changeOf,
  cycle,
  formFromOverview,
  hasSpecials,
  isEmptyChange,
  locksOwnerOut,
  octalIsPartial,
  parseChangeRequest,
  octalText,
  settleOctal,
  shown,
  symbolicOf,
  typeOctal,
  withInside,
  withPrefill,
  withSmartExecute,
  type AttributeChangeRequest,
  type AttributesForm,
  type ControlKey,
  octalOfMode,
  symbolicOfMode,
} from './attributes-form'

function overview(attributes: Partial<AttributesSummary> = {}): AttributesOverview {
  return {
    attributes: {
      unavailable: null,
      files: 2,
      folders: 0,
      links: 0,
      unreadable: 0,
      leftOut: 0,
      leftOutReason: null,
      canChangeMode: true,
      canChangeLocked: true,
      canChangeHidden: true,
      canChangeDos: false,
      modeOn: 0o644,
      modeMixed: 0,
      locked: 'off',
      hidden: 'off',
      dosReadOnly: null,
      dosHidden: 'off',
      dosSystem: 'off',
      dosArchive: 'off',
      anyHasAcl: false,
      anySystemLocked: false,
      homeFolder: null,
      ...attributes,
    },
    owner: { kind: 'one', name: 'test_user_1' },
    group: { kind: 'one', name: 'staff' },
    onlyName: null,
  }
}

const mode = (bit: number): ControlKey => ({ kind: 'mode', bit })
const press = (form: AttributesForm, key: ControlKey, times = 1): AttributesForm => {
  let next = form
  for (let i = 0; i < times; i++) next = cycle(next, key)
  return next
}

describe('a form over a mixed selection', () => {
  // 644 and 600: group and others' Read differ.
  const mixed = overview({ modeOn: 0o600, modeMixed: 0o044 })

  it('starts each box at the selection’s state', () => {
    const form = formFromOverview(mixed)
    expect(shown(form, mode(0o400))).toBe('on')
    expect(shown(form, mode(0o040))).toBe('mixed')
    expect(shown(form, mode(0o001))).toBe('off')
  })

  it('shows a mixed digit and a mixed bit as ? in the readouts', () => {
    const form = formFromOverview(mixed)
    expect(octalText(form)).toBe('6??')
    expect(symbolicOf(form)).toBe('rw-?--?--')
  })

  it('sends nothing for untouched boxes, so both files keep their difference', () => {
    const form = formFromOverview(mixed)
    expect(isEmptyChange(changeOf(form, mixed))).toBe(true)
    const writeOff = press(form, mode(0o200))
    expect(changeOf(writeOff, mixed)).toMatchObject({ modeOn: 0, modeOff: 0o200 })
  })
})

describe('cycling a box', () => {
  it('goes mixed → on → off → mixed for a box that started mixed', () => {
    const start = formFromOverview(overview({ modeOn: 0o600, modeMixed: 0o040 }))
    const key = mode(0o040)
    expect(shown(press(start, key, 1), key)).toBe('on')
    expect(shown(press(start, key, 2), key)).toBe('off')
    expect(shown(press(start, key, 3), key)).toBe('mixed')
    expect(isEmptyChange(changeOf(press(start, key, 3), overview()))).toBe(true)
  })

  it('flips on ↔ off for a box that started on, untouched again when back', () => {
    const start = formFromOverview(overview())
    const key = mode(0o400)
    expect(shown(press(start, key), key)).toBe('off')
    expect(changeOf(press(start, key), overview()).modeOff).toBe(0o400)
    expect(shown(press(start, key, 2), key)).toBe('on')
    expect(isEmptyChange(changeOf(press(start, key, 2), overview()))).toBe(true)
  })

  it('ends octal typing: the field shows the boxes again', () => {
    const typing = typeOctal(formFromOverview(overview()), '7')
    expect(octalText(typing)).toBe('7')
    expect(octalText(press(typing, mode(0o001)))).toBe('645')
  })
})

describe('typing an octal mode', () => {
  it('sets every rwx bit from three digits, nothing mixed after', () => {
    const mixed = overview({ modeOn: 0o600, modeMixed: 0o044 })
    const form = typeOctal(formFromOverview(mixed), '755')
    expect(symbolicOf(form)).toBe('rwxr-xr-x')
    expect(changeOf(form, mixed)).toMatchObject({ modeOn: 0o155, modeOff: 0 })
  })

  it('leaves the specials as they are with three digits, and sets them with four', () => {
    const setgid = overview({ modeOn: 0o2755 })
    const three = typeOctal(formFromOverview(setgid), '700')
    expect(changeOf(three, setgid)).toMatchObject({ modeOn: 0, modeOff: 0o055 })
    const four = typeOctal(formFromOverview(setgid), '4700')
    expect(changeOf(four, setgid)).toMatchObject({ modeOn: 0o4000, modeOff: 0o2055 })
    expect(octalText(settleOctal(four))).toBe('4700')
  })

  it('treats a partial or invalid entry as not a mode yet: the boxes keep their state', () => {
    const start = formFromOverview(overview())
    for (const text of ['7', '75', '758', '7?5', '75555', 'abc', '']) {
      const typed = typeOctal(start, text)
      expect(octalText(typed)).toBe(text)
      expect(octalIsPartial(typed)).toBe(true)
      expect(isEmptyChange(changeOf(typed, overview()))).toBe(true)
    }
  })

  it('keeps an earlier box change when the typed text isn’t a full mode', () => {
    const clicked = press(formFromOverview(overview()), mode(0o001))
    expect(changeOf(typeOctal(clicked, '6'), overview()).modeOn).toBe(0o001)
  })

  it('shows the boxes again once the field lets go', () => {
    const typed = typeOctal(formFromOverview(overview()), '75')
    expect(octalText(settleOctal(typed))).toBe('644')
  })

  it('accepts digits around spaces', () => {
    expect(changeOf(typeOctal(formFromOverview(overview()), ' 600 '), overview()).modeOff).toBe(0o044)
  })
})

describe('the special bits', () => {
  it('show in the octal and symbolic readouts the way ls spells them', () => {
    expect(octalText(formFromOverview(overview({ modeOn: 0o4755 })))).toBe('4755')
    expect(symbolicOf(formFromOverview(overview({ modeOn: 0o4755 })))).toBe('rwsr-xr-x')
    expect(symbolicOf(formFromOverview(overview({ modeOn: 0o2644 })))).toBe('rw-r-Sr--')
    expect(symbolicOf(formFromOverview(overview({ modeOn: 0o1777 })))).toBe('rwxrwxrwt')
    expect(symbolicOf(formFromOverview(overview({ modeOn: 0o1776 })))).toBe('rwxrwxrwT')
  })

  it('open the Special row when any is on or mixed', () => {
    expect(hasSpecials(formFromOverview(overview()))).toBe(false)
    expect(hasSpecials(formFromOverview(overview({ modeOn: 0o644, modeMixed: 0o2000 })))).toBe(true)
  })
})

describe('the DOS attributes', () => {
  const dos = (attributes: Partial<AttributesSummary>) =>
    overview({
      canChangeMode: false,
      canChangeLocked: false,
      canChangeHidden: false,
      canChangeDos: true,
      ...attributes,
    })

  it('send Read-only only when files are selected', () => {
    const foldersOnly = dos({ files: 0, folders: 2, dosReadOnly: null })
    const form = press(formFromOverview(foldersOnly), { kind: 'dos', name: 'readOnly' })
    expect(changeOf(form, foldersOnly).dosOn).toEqual([])
    const withFiles = dos({ files: 1, folders: 1, dosReadOnly: 'off' })
    const set = press(formFromOverview(withFiles), { kind: 'dos', name: 'readOnly' })
    expect(changeOf(set, withFiles).dosOn).toEqual(['readOnly'])
  })

  it('send no mode bits on a share that keeps none', () => {
    const share = dos({})
    const form = press(formFromOverview(share), mode(0o400))
    expect(changeOf(form, share).modeOff).toBe(0)
  })
})

describe('the macOS flags', () => {
  it('send only the flags the selection offers', () => {
    const posixOnly = overview({ canChangeLocked: false, canChangeHidden: false })
    const form = press(formFromOverview(posixOnly), { kind: 'flag', name: 'hidden' })
    expect(changeOf(form, posixOnly).flagsOn).toEqual([])
    const both = press(formFromOverview(overview()), { kind: 'flag', name: 'locked' })
    expect(changeOf(both, overview()).flagsOn).toEqual(['locked'])
  })
})

describe('inside and smart execute', () => {
  it('reach inside only when folders are selected', () => {
    const files = overview()
    expect(changeOf(withInside(formFromOverview(files), 'both'), files).inside).toBeNull()
    const folders = overview({ folders: 1 })
    expect(changeOf(withInside(formFromOverview(folders), 'files'), folders).inside).toBe('files')
  })

  it('send smart execute only where the mode can change', () => {
    const form = withSmartExecute(formFromOverview(overview()), true)
    expect(changeOf(form, overview()).smartExecute).toBe(true)
    const share = overview({ canChangeMode: false })
    expect(changeOf(form, share).smartExecute).toBe(false)
  })
})

describe('the lock-out caution', () => {
  it('flags taking Read or Execute from the owner when folders change', () => {
    const folders = overview({ files: 1, folders: 1, modeOn: 0o755 })
    const typed644 = typeOctal(formFromOverview(folders), '644')
    expect(locksOwnerOut(changeOf(typed644, folders), folders)).toBe(true)
    const readOff = press(formFromOverview(folders), mode(0o400))
    expect(locksOwnerOut(changeOf(readOff, folders), folders)).toBe(true)
  })

  it('stays quiet for files alone, or a change that keeps the owner’s access', () => {
    const files = overview({ modeOn: 0o755 })
    expect(locksOwnerOut(changeOf(typeOctal(formFromOverview(files), '644'), files), files)).toBe(false)
    const folders = overview({ folders: 1, modeOn: 0o755 })
    expect(locksOwnerOut(changeOf(typeOctal(formFromOverview(folders), '700'), folders), folders)).toBe(false)
  })
})

describe('a prefilled form (the initiate_change_attributes tool)', () => {
  const request = (part: Partial<AttributeChangeRequest>): AttributeChangeRequest => ({
    modeOn: 0,
    modeOff: 0,
    flagsOn: [],
    flagsOff: [],
    dosOn: [],
    dosOff: [],
    smartExecute: false,
    inside: null,
    ...part,
  })
  // 644 and 600: group and others' Read differ.
  const mixed = overview({ modeOn: 0o600, modeMixed: 0o044, folders: 1 })

  it('touches exactly the requested bits, so every other bit keeps each item’s own value', () => {
    const form = withPrefill(formFromOverview(mixed), request({ modeOn: 0o100, modeOff: 0o040 }))
    expect(shown(form, mode(0o100))).toBe('on')
    expect(shown(form, mode(0o040))).toBe('off')
    expect(shown(form, mode(0o004))).toBe('mixed')
    const change = changeOf(form, mixed)
    expect(change.modeOn).toBe(0o100)
    expect(change.modeOff).toBe(0o040)
  })

  it('leaves a bit untouched when every item already shows the requested state', () => {
    const form = withPrefill(formFromOverview(mixed), request({ modeOn: 0o400, modeOff: 0o001 }))
    expect(isEmptyChange(changeOf(form, mixed))).toBe(true)
  })

  it('carries flags, smart execute, and inside, and drops what the selection doesn’t offer', () => {
    const form = withPrefill(
      formFromOverview(mixed),
      request({ flagsOn: ['locked'], dosOn: ['system'], smartExecute: true, inside: 'both' }),
    )
    const change = changeOf(form, mixed)
    expect(change.flagsOn).toEqual(['locked'])
    expect(change.dosOn).toEqual([])
    expect(change.smartExecute).toBe(true)
    expect(change.inside).toBe('both')
  })

  it('shows the requested mode in the readouts', () => {
    const form = withPrefill(formFromOverview(mixed), request({ modeOn: 0o750, modeOff: 0o027 }))
    expect(octalText(form)).toBe('750')
  })
})

describe('a change request off an event payload', () => {
  const wire = {
    modeOn: 0o100,
    modeOff: 0o020,
    flagsOn: ['locked'],
    flagsOff: [],
    dosOn: [],
    dosOff: ['archive'],
    smartExecute: false,
    inside: 'folders',
  }

  it('reads the wire shape the tool sends', () => {
    expect(parseChangeRequest(wire)).toEqual(wire)
    expect(parseChangeRequest({ ...wire, inside: null })?.inside).toBeNull()
  })

  it('refuses anything else whole, so the dialog never opens on half a change', () => {
    for (const bad of [
      null,
      'u+x',
      { ...wire, modeOn: '100' },
      { ...wire, flagsOn: ['immutable'] },
      { ...wire, inside: 'everything' },
      { ...wire, smartExecute: undefined },
    ]) {
      expect(parseChangeRequest(bad)).toBeUndefined()
    }
  })
})

describe('one item’s mode as text (the "Tell me about this" Permissions line)', () => {
  it.each([
    [0o644, 'rw-r--r--', '644'],
    [0o755, 'rwxr-xr-x', '755'],
    [0o4755, 'rwsr-xr-x', '4755'],
    [0o2640, 'rw-r-S---', '2640'],
    [0o1777, 'rwxrwxrwt', '1777'],
    [0o1776, 'rwxrwxrwT', '1776'],
    [0o000, '---------', '000'],
  ])('reads %o as %s, %s', (mode, symbolic, octal) => {
    expect(symbolicOfMode(mode)).toBe(symbolic)
    expect(octalOfMode(mode)).toBe(octal)
  })
})
