/**
 * The Change attributes dialog's state, pure: every control's starting state over the selection,
 * what the person touched, the octal and symbolic readouts, and the change it all adds up to.
 *
 * Each control is tri-state (`on` / `off` / `mixed` over the selection) and remembers whether
 * the person TOUCHED it. Only touched controls change anything, so two files whose modes differ
 * keep their difference in every bit nobody clicked. The frontend never computes a file's result:
 * it sends the per-bit change, and Rust applies it to each item (`AttributeChange::target`).
 * Rules and why: `DETAILS.md` here.
 */

import type {
  AttributeChangeRequest,
  AttributeDos,
  AttributeFlag,
  AttributesInsideChoice,
  AttributesOverview,
  BitSummary,
} from '#lib/ipc/bindings.js'

export type { AttributeChangeRequest }

/** A control's state over the selection. */
export type Tri = BitSummary

/** What the person did to a control: nothing yet, or set it on or off for every item. */
type Touch = 'untouched' | 'on' | 'off'

interface Control {
  readonly start: Tri
  readonly touch: Touch
}

/** macOS's two flags a person sets. */
export type FlagName = AttributeFlag
/** The four DOS attributes. */
export type DosName = AttributeDos

/** Which control. A mode bit is its value (`0o400` is the owner's Read). */
export type ControlKey =
  | { kind: 'mode'; bit: number }
  | { kind: 'flag'; name: FlagName }
  | { kind: 'dos'; name: DosName }

/** What a change also reaches inside the selected folders. */
export type InsideChoice = AttributesInsideChoice

/** The nine `rwx` bits, owner first, in grid order (row: who, column: Read, Write, Execute). */
export const PERMISSION_ROWS = [
  [0o400, 0o200, 0o100],
  [0o040, 0o020, 0o010],
  [0o004, 0o002, 0o001],
] as const
/** Setuid, setgid, and sticky. */
export const SPECIAL_BITS = [0o4000, 0o2000, 0o1000] as const
const ALL_MODE_BITS = [...SPECIAL_BITS, ...PERMISSION_ROWS.flat()]
const OWNER_READ = 0o400
const OWNER_EXECUTE = 0o100

/** The dialog's whole state. Immutable: every edit answers a new form. */
export interface AttributesForm {
  readonly mode: ReadonlyMap<number, Control>
  readonly flags: Readonly<Record<FlagName, Control>>
  readonly dos: Readonly<Record<DosName, Control>>
  /** What the octal field shows while the person types into it; `null` shows the boxes' value. */
  readonly octalDraft: string | null
  /** `chmod X`: Execute lands on folders, and on files that already have it. */
  readonly smartExecute: boolean
  /** Also change what's inside the selected folders, and which items there. */
  readonly inside: InsideChoice | null
}

const untouched = (start: Tri): Control => ({ start, touch: 'untouched' })

/** A fresh form over the selection the overview describes: nothing touched. */
export function formFromOverview(overview: AttributesOverview): AttributesForm {
  const a = overview.attributes
  const mode = new Map<number, Control>()
  for (const bit of ALL_MODE_BITS) {
    mode.set(bit, untouched(a.modeMixed & bit ? 'mixed' : a.modeOn & bit ? 'on' : 'off'))
  }
  return {
    mode,
    flags: { locked: untouched(a.locked), hidden: untouched(a.hidden) },
    dos: {
      readOnly: untouched(a.dosReadOnly ?? 'off'),
      hidden: untouched(a.dosHidden),
      system: untouched(a.dosSystem),
      archive: untouched(a.dosArchive),
    },
    octalDraft: null,
    smartExecute: false,
    inside: null,
  }
}

function control(form: AttributesForm, key: ControlKey): Control {
  switch (key.kind) {
    case 'mode':
      return form.mode.get(key.bit) ?? untouched('off')
    case 'flag':
      return form.flags[key.name]
    case 'dos':
      return form.dos[key.name]
  }
}

/** What a control shows: its touch, or the selection's state when untouched. */
export function shown(form: AttributesForm, key: ControlKey): Tri {
  const c = control(form, key)
  return c.touch === 'untouched' ? c.start : c.touch
}

/** A control set to show `next`: untouched again when that's how it started. */
function settled(c: Control, next: Tri): Control {
  if (next === c.start || next === 'mixed') return untouched(c.start)
  return { start: c.start, touch: next }
}

function withControl(form: AttributesForm, key: ControlKey, next: Control): AttributesForm {
  switch (key.kind) {
    case 'mode': {
      const mode = new Map(form.mode)
      mode.set(key.bit, next)
      return { ...form, mode }
    }
    case 'flag':
      return { ...form, flags: { ...form.flags, [key.name]: next } }
    case 'dos':
      return { ...form, dos: { ...form.dos, [key.name]: next } }
  }
}

/**
 * A click (or Space) on a control. A box that started mixed goes mixed → on → off → mixed; one
 * that started on or off flips between the two. Back at its start, it's untouched again. Ends any
 * octal typing: the field shows the boxes again.
 */
export function cycle(form: AttributesForm, key: ControlKey): AttributesForm {
  const c = control(form, key)
  const now = shown(form, key)
  const next: Tri =
    c.start === 'mixed' ? (now === 'mixed' ? 'on' : now === 'on' ? 'off' : 'mixed') : now === 'on' ? 'off' : 'on'
  return { ...withControl(form, key, settled(c, next)), octalDraft: null }
}

const FULL_OCTAL = /^[0-7]{3,4}$/

/**
 * Text typed into the octal field. Three or four octal digits set every bit they cover (three:
 * the nine `rwx` bits, specials as they are; four: all twelve), and nothing they cover is mixed
 * after. Anything else (a partial `7`, an `8`, a `?` left in) isn't a full mode yet: the boxes
 * keep their last state, and the field keeps what was typed.
 */
export function typeOctal(form: AttributesForm, text: string): AttributesForm {
  const typed = text.trim()
  if (!FULL_OCTAL.test(typed)) return { ...form, octalDraft: text }
  const value = parseInt(typed, 8)
  const bits = typed.length === 4 ? ALL_MODE_BITS : PERMISSION_ROWS.flat()
  const mode = new Map(form.mode)
  for (const bit of bits) {
    const c = mode.get(bit) ?? untouched('off')
    const wanted: Tri = value & bit ? 'on' : 'off'
    mode.set(bit, wanted === c.start ? untouched(c.start) : { start: c.start, touch: wanted })
  }
  return { ...form, mode, octalDraft: text }
}

/** The octal field leaves focus: it shows the boxes' value again, whatever was left typed. */
export function settleOctal(form: AttributesForm): AttributesForm {
  return form.octalDraft === null ? form : { ...form, octalDraft: null }
}

/** One octal digit over `bits` (high to low): `?` when any of them is mixed, as in the symbolic line. */
function digit(form: AttributesForm, bits: readonly number[]): string {
  let value = 0
  for (const bit of bits) {
    const state = shown(form, { kind: 'mode', bit })
    if (state === 'mixed') return '?'
    if (state === 'on') value |= bit
  }
  const lowest = Math.min(...bits)
  return String(value / lowest)
}

/**
 * The boxes' mode in octal: `755`, `4755` when a special bit is on or mixed, a `?` in each digit
 * with a mixed bit (`7?5`). Not `–`: in a monospace field a run of them joins into one bar
 * that hides how many digits there are.
 */
export function octalOf(form: AttributesForm): string {
  const rows = PERMISSION_ROWS.map((row) => digit(form, row)).join('')
  const special = digit(form, SPECIAL_BITS)
  return special === '0' ? rows : special + rows
}

/** What the octal field shows: what's being typed, else the boxes' value. */
export function octalText(form: AttributesForm): string {
  return form.octalDraft ?? octalOf(form)
}

/** Whether the field holds something that isn't a full mode (shown as not yet applied). */
export function octalIsPartial(form: AttributesForm): boolean {
  return form.octalDraft !== null && !FULL_OCTAL.test(form.octalDraft.trim())
}

/**
 * The boxes' mode as `ls -l` spells it (`rwxr-xr-x`), with `?` for a mixed bit. The execute slot
 * carries setuid, setgid, and sticky the way `ls` does (`s`/`S`, `t`/`T`). Not `–`: a hyphen
 * already means "off" here.
 */
export function symbolicOf(form: AttributesForm): string {
  return symbolicFrom((b) => shown(form, { kind: 'mode', bit: b }))
}

/** One item's mode as `ls -l` spells it (`rw-r--r--`), the special bits in the execute slots. */
export function symbolicOfMode(mode: number): string {
  return symbolicFrom((b) => ((mode & b) !== 0 ? 'on' : 'off'))
}

/** One item's mode in octal: `644`, or `4755` when a special bit is on. */
export function octalOfMode(mode: number): string {
  const bits = mode & 0o7777
  return bits > 0o777 ? bits.toString(8) : bits.toString(8).padStart(3, '0')
}

function symbolicFrom(bit: (b: number) => Tri): string {
  const plain = (b: number, letter: string): string => {
    const s = bit(b)
    return s === 'mixed' ? '?' : s === 'on' ? letter : '-'
  }
  const execute = (x: number, special: number, on: string, offWithSpecial: string): string => {
    const xs = bit(x)
    const ss = bit(special)
    if (xs === 'mixed' || ss === 'mixed') return '?'
    if (ss === 'on') return xs === 'on' ? on : offWithSpecial
    return xs === 'on' ? 'x' : '-'
  }
  const [owner, group, others] = PERMISSION_ROWS
  const [setuid, setgid, sticky] = SPECIAL_BITS
  return [
    plain(owner[0], 'r'),
    plain(owner[1], 'w'),
    execute(owner[2], setuid, 's', 'S'),
    plain(group[0], 'r'),
    plain(group[1], 'w'),
    execute(group[2], setgid, 's', 'S'),
    plain(others[0], 'r'),
    plain(others[1], 'w'),
    execute(others[2], sticky, 't', 'T'),
  ].join('')
}

/** Whether a special bit is on, mixed, or touched: the "Special" row then starts open. */
export function hasSpecials(form: AttributesForm): boolean {
  return SPECIAL_BITS.some((bit) => shown(form, { kind: 'mode', bit }) !== 'off')
}

/** Smart execute on or off. */
export function withSmartExecute(form: AttributesForm, smartExecute: boolean): AttributesForm {
  return { ...form, smartExecute }
}

/**
 * The form with a requested change already set, as if the person had clicked each named control
 * (the `initiate_change_attributes` tool's prefill): every bit it turns on or off is touched that way, and
 * one already showing that state everywhere stays untouched, as a click back to it would. Smart
 * execute and "inside" take the request's values. What the selection doesn't offer is dropped
 * later by `changeOf`, the same as a click.
 */
export function withPrefill(form: AttributesForm, request: AttributeChangeRequest): AttributesForm {
  let next = form
  const touch = (key: ControlKey, to: 'on' | 'off') => {
    next = withControl(next, key, settled(control(next, key), to))
  }
  for (const bit of ALL_MODE_BITS) {
    if (request.modeOn & bit) touch({ kind: 'mode', bit }, 'on')
    else if (request.modeOff & bit) touch({ kind: 'mode', bit }, 'off')
  }
  for (const name of request.flagsOn) touch({ kind: 'flag', name }, 'on')
  for (const name of request.flagsOff) touch({ kind: 'flag', name }, 'off')
  for (const name of request.dosOn) touch({ kind: 'dos', name }, 'on')
  for (const name of request.dosOff) touch({ kind: 'dos', name }, 'off')
  return { ...next, smartExecute: request.smartExecute, inside: request.inside }
}

const FLAG_NAMES: readonly FlagName[] = ['locked', 'hidden']
const DOS_NAMES: readonly DosName[] = ['readOnly', 'hidden', 'system', 'archive']
const INSIDE_CHOICES: readonly InsideChoice[] = ['files', 'folders', 'both']

/**
 * A change request off an event payload (the `initiate_change_attributes` tool's prefill), or `undefined`
 * when it isn't one: the dialog then opens untouched, ❌ never on half a change.
 */
export function parseChangeRequest(raw: unknown): AttributeChangeRequest | undefined {
  if (typeof raw !== 'object' || raw === null) return undefined
  const r = raw as Record<string, unknown>
  const names = <T extends string>(value: unknown, known: readonly T[]): T[] | undefined =>
    Array.isArray(value) && value.every((v) => known.includes(v as T)) ? (value as T[]) : undefined
  const modeOn = r.modeOn
  const modeOff = r.modeOff
  const flagsOn = names(r.flagsOn, FLAG_NAMES)
  const flagsOff = names(r.flagsOff, FLAG_NAMES)
  const dosOn = names(r.dosOn, DOS_NAMES)
  const dosOff = names(r.dosOff, DOS_NAMES)
  const inside = r.inside === null ? null : INSIDE_CHOICES.find((c) => c === r.inside)
  if (
    typeof modeOn !== 'number' ||
    typeof modeOff !== 'number' ||
    !flagsOn ||
    !flagsOff ||
    !dosOn ||
    !dosOff ||
    inside === undefined ||
    typeof r.smartExecute !== 'boolean'
  ) {
    return undefined
  }
  return { modeOn, modeOff, flagsOn, flagsOff, dosOn, dosOff, smartExecute: r.smartExecute, inside }
}

/** "Also change what's inside" on (with which items) or off. */
export function withInside(form: AttributesForm, inside: InsideChoice | null): AttributesForm {
  return { ...form, inside }
}

/**
 * The change the touched controls add up to, limited to what the selection offers (a DOS-only
 * share sends no mode bits). Smart execute and "inside" ride along as they are.
 */
export function changeOf(form: AttributesForm, overview: AttributesOverview): AttributeChangeRequest {
  const a = overview.attributes
  const flagOffered: Record<FlagName, boolean> = { locked: a.canChangeLocked, hidden: a.canChangeHidden }
  // Read-only lands on files only: with none selected, it has nothing to say.
  const dosOffered = (name: DosName) => a.canChangeDos && (name !== 'readOnly' || a.dosReadOnly !== null)
  const flags = touchedNames(form.flags, FLAG_NAMES, (name) => flagOffered[name])
  const dos = touchedNames(form.dos, DOS_NAMES, dosOffered)
  const mode = a.canChangeMode ? touchedModeBits(form) : { on: 0, off: 0 }
  return {
    modeOn: mode.on,
    modeOff: mode.off,
    flagsOn: flags.on,
    flagsOff: flags.off,
    dosOn: dos.on,
    dosOff: dos.off,
    smartExecute: a.canChangeMode && form.smartExecute,
    inside: a.folders > 0 ? form.inside : null,
  }
}

/** The mode bits the person set on and off. */
function touchedModeBits(form: AttributesForm): { on: number; off: number } {
  let on = 0
  let off = 0
  for (const [bit, c] of form.mode) {
    if (c.touch === 'on') on |= bit
    if (c.touch === 'off') off |= bit
  }
  return { on, off }
}

/** The named controls the person set on and off, among those the selection offers, in `order`. */
function touchedNames<T extends string>(
  controls: Readonly<Record<T, Control>>,
  order: readonly T[],
  offered: (name: T) => boolean,
): { on: T[]; off: T[] } {
  const on: T[] = []
  const off: T[] = []
  for (const name of order) {
    const touch = controls[name].touch
    if (!offered(name) || touch === 'untouched') continue
    ;(touch === 'on' ? on : off).push(name)
  }
  return { on, off }
}

/** Whether the change touches nothing at all (Change stays off). */
export function isEmptyChange(change: AttributeChangeRequest): boolean {
  return (
    change.modeOn === 0 &&
    change.modeOff === 0 &&
    change.flagsOn.length === 0 &&
    change.flagsOff.length === 0 &&
    change.dosOn.length === 0 &&
    change.dosOff.length === 0
  )
}

/**
 * The `chmod -R 644` trap: the change takes Read or Execute away from the owner, and folders
 * take it (a selected folder always does). A folder without them locks its owner out of what's
 * inside. Undo fixes it, but the person shouldn't need it.
 */
export function locksOwnerOut(change: AttributeChangeRequest, overview: AttributesOverview): boolean {
  if (overview.attributes.folders === 0) return false
  return (change.modeOff & (OWNER_READ | OWNER_EXECUTE)) !== 0
}
