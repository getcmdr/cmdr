/**
 * The `type-drift` comparison: hand-written frontend types against the wire types Rust exports.
 *
 * The Rust side is read off `src/lib/ipc/bindings.ts`, which tauri-specta writes from the types
 * themselves (`bindings-fresh` keeps it true), ❌ never off Rust source files: a list of those goes
 * stale at the next file split, and a type that moved out stops being compared without a word.
 *
 * Every exported type of a hand-written file is compared with the wire type of the same name. One
 * with no wire type has to be in `FRONTEND_TYPES` or `RENAMED`, so a rename in Rust fails here, or in
 * `UNEXPORTED` when Rust sends it where the bindings can't reach. An alias of a wire type imported from
 * the bindings has nothing written by hand, so it can't drift; prefer that to a second copy of the fields.
 *
 * What counts as drift: a field, a value, or a union member that only one side has; a different
 * type; and a wire `null` or optional the frontend's type says is always there. The other way round
 * is fine: a frontend type may allow a field to be absent, for the rows it makes itself.
 */

import { readdirSync } from 'node:fs'
import path from 'node:path'

import ts from 'typescript'

/** The generated wire types, relative to `apps/desktop`. */
export const WIRE_FILE = 'src/lib/ipc/bindings.ts'
const BINDINGS_MODULE = '#lib/ipc/bindings.js'

/** The explorer's hand-written barrel and the two vocabularies it re-exports from their owners. */
const VOCABULARY_FILES = [
  'src/lib/file-explorer/types.ts',
  'src/lib/file-explorer/network/types.ts',
  'src/lib/file-operations/write-operation-types.ts',
]

/** The command and event wrappers: every module here is compared, a new one from the day it's added. */
const WRAPPERS_DIR = 'src/lib/tauri-commands'

/** Every file whose exported types are compared, relative to `desktopDir`. */
export function frontendFiles(desktopDir: string): string[] {
  const wrappers = readdirSync(path.join(desktopDir, WRAPPERS_DIR))
    .filter((name) => name.endsWith('.ts') && !name.endsWith('.test.ts'))
    .sort()
  return [...VOCABULARY_FILES, ...wrappers.map((name) => `${WRAPPERS_DIR}/${name}`)]
}

/** Frontend type → the wire type it mirrors under another name. */
export const RENAMED: Readonly<Record<string, string>> = {
  VolumeInfo: 'LocationInfo',
  VolumeBackendCapabilities: 'VolumeCapabilities',
  VolumeListing: 'VolumeList',
  VolumesChangedPayload: 'VolumesChanged',
}

const MANIFEST_REASON = "the error report's manifest holds free-form setting values and fields left out when empty"

/** Types the frontend made up for itself: nothing in Rust to compare them with. */
const FRONTEND_TYPES = new Set([
  'DialogOperation',
  'FriendlyError',
  'QueuedConfirmKey',
  'SelectPayload',
  'TransferOperationType',
  'UsbSpeedDisplay',
  'VisibleRangePayload',
  // What a wrapper hands its caller: a handle, a callback, options, or an argument it takes apart.
  'AboutRequestHandle',
  'CompareInput',
  'ContextMenuDrawer',
  'FolderSuggestionsStream',
  'MutationWaitOptions',
  // A command's typed answer and its typed refusal in one value, each half a wire type.
  'AskCmdrSendOutcome',
  'AskCmdrToolResult',
  'AttributesReadFailure',
  'AttributesSummaryAnswer',
  'MultiRenameResult',
  'ScanPreviewStart',
  'SuggestedOpLiveFactsAnswer',
  'SyncResult',
  'TransferTreeAnswer',
  // A wire type with fields the wrapper changes on the way in, the rest taken from the wire type itself.
  'AppPathDragDropEvent',
  'SavedSftpServer',
  'SavedWebdavServer',
  'ShareParent',
])

/**
 * Types Rust does send, by a command the bindings leave out, so there's nothing to compare them with. ❗ They CAN
 * drift unseen: each needs the reason it can't be exported, and leaves once it can (`src/lib/ipc/DETAILS.md` §
 * "Excluded commands").
 */
const UNEXPORTED: Readonly<Record<string, string>> = {
  ActiveSettingsSnapshot: MANIFEST_REASON,
  AutoSentReport: MANIFEST_REASON,
  BundleManifest: MANIFEST_REASON,
  PreviewPayload: MANIFEST_REASON,
}

/** `Type.field`s the frontend fills in itself, so Rust never sends them. */
const FRONTEND_FIELDS = new Set<string>([
  // Copied off `DirStats` by the index refresh.
  'FileEntry.recursiveSizePending',
  // Set when a search result is adapted into a row.
  'FileEntry.parentPath',
])

type TypeDeclaration = ts.InterfaceDeclaration | ts.TypeAliasDeclaration
type Types = Map<string, TypeDeclaration>

interface Comparison {
  wire: Types
  frontend: Types
  drift: string[]
}

/** What a field holds: its type with `null`, `undefined`, and `?` taken off, and whether it had any. */
interface Shape {
  members: ts.TypeNode[]
  mayBeAbsent: boolean
}

function declaredTypes(text: string): Types {
  const types: Types = new Map()
  const { statements } = ts.createSourceFile('types.ts', text, ts.ScriptTarget.Latest, true)
  const exportedLater = exportLists(statements)
  for (const statement of statements) {
    if (!ts.isInterfaceDeclaration(statement) && !ts.isTypeAliasDeclaration(statement)) continue
    const name = statement.name.text
    if (statement.modifiers?.some((modifier) => modifier.kind === ts.SyntaxKind.ExportKeyword)) {
      types.set(name, statement)
    }
    for (const exportedAs of exportedLater.get(name) ?? []) types.set(exportedAs, statement)
  }
  return types
}

/** The file's own names its `export { … }` lists hand out, each with the names it goes by outside. */
function exportLists(statements: ts.NodeArray<ts.Statement>): Map<string, string[]> {
  const lists = new Map<string, string[]>()
  for (const statement of statements) {
    if (!ts.isExportDeclaration(statement) || statement.moduleSpecifier) continue
    if (!statement.exportClause || !ts.isNamedExports(statement.exportClause)) continue
    for (const { name, propertyName } of statement.exportClause.elements) {
      const local = (propertyName ?? name).text
      lists.set(local, [...(lists.get(local) ?? []), name.text])
    }
  }
  return lists
}

/** Compares each hand-written source with the wire types. Returns the names compared and every drift found. */
export function findTypeDrift(wireText: string, frontendTexts: string[]): { compared: string[]; drift: string[] } {
  const wire = declaredTypes(wireText)
  const declared = frontendTexts.flatMap((text) => [...declaredTypes(text)])
  const comparison: Comparison = { wire, frontend: new Map(declared), drift: [] }
  const compared: string[] = []

  // ❗ Over every declaration, not the map: two files can declare one name.
  for (const [name, declaration] of declared) {
    if (FRONTEND_TYPES.has(name) || name in UNEXPORTED || isWireAlias(declaration, wire)) continue
    const wireName = RENAMED[name] ?? name
    const wireDeclaration = wire.get(wireName)
    if (!wireDeclaration) {
      comparison.drift.push(
        `${name}: Rust exports no \`${wireName}\`. Renamed or gone? If the frontend owns this type, add it to \`FRONTEND_TYPES\`.`,
      )
      continue
    }
    compared.push(name)
    compareDeclarations(comparison, name, wireDeclaration, declaration)
  }
  return { compared, drift: comparison.drift }
}

/** `export type X = Y`, or `Y['field']`, where `Y` is a wire type the file imports from the bindings. */
function isWireAlias(declaration: TypeDeclaration, wire: Types): boolean {
  if (!ts.isTypeAliasDeclaration(declaration)) return false
  let target = declaration.type
  while (ts.isIndexedAccessTypeNode(target)) target = target.objectType
  const local = referenceName(target)
  const imported = local === null ? undefined : wireImports(declaration.getSourceFile()).get(local)
  return imported !== undefined && wire.has(imported)
}

/** What a file imports from the bindings, by its local name. */
function wireImports(file: ts.SourceFile): Map<string, string> {
  const imports = new Map<string, string>()
  for (const statement of file.statements) {
    if (!ts.isImportDeclaration(statement) || !ts.isStringLiteral(statement.moduleSpecifier)) continue
    if (statement.moduleSpecifier.text !== BINDINGS_MODULE) continue
    const named = statement.importClause?.namedBindings
    if (!named || !ts.isNamedImports(named)) continue
    for (const { name, propertyName } of named.elements) imports.set(name.text, (propertyName ?? name).text)
  }
  return imports
}

function compareDeclarations(comparison: Comparison, at: string, wire: TypeDeclaration, frontend: TypeDeclaration) {
  if (ts.isInterfaceDeclaration(frontend) && frontend.heritageClauses) {
    comparison.drift.push(`${at}: write out the fields it inherits, so they're compared too`)
    return
  }
  const wireFields = fieldsOf(wire)
  const frontendFields = fieldsOf(frontend)
  if (wireFields && frontendFields) {
    compareFields(comparison, at, wireFields, frontendFields)
  } else if (ts.isTypeAliasDeclaration(wire) && ts.isTypeAliasDeclaration(frontend)) {
    compareTypes(comparison, at, shapeOf(wire.type), shapeOf(frontend.type))
  } else {
    comparison.drift.push(`${at}: one side has fields and the other doesn't`)
  }
}

type Fields = Map<string, Shape>

/** The fields of an interface or of a lone object type, or null for anything else. */
function fieldsOf(node: TypeDeclaration | ts.TypeNode): Fields | null {
  if (ts.isTypeAliasDeclaration(node)) return fieldsOf(node.type)
  if (!ts.isInterfaceDeclaration(node) && !ts.isTypeLiteralNode(node)) return null
  const fields: Fields = new Map()
  for (const member of node.members) {
    if (!ts.isPropertySignature(member) || !member.type) continue
    const shape = shapeOf(member.type)
    fields.set(fieldName(member.name), {
      ...shape,
      mayBeAbsent: shape.mayBeAbsent || member.questionToken !== undefined,
    })
  }
  return fields
}

function fieldName(name: ts.PropertyName): string {
  return ts.isIdentifier(name) || ts.isStringLiteral(name) ? name.text : name.getText()
}

function shapeOf(type: ts.TypeNode): Shape {
  const members = unionMembers(type)
  const present = members.filter((member) => !isNothing(member))
  return { members: present, mayBeAbsent: present.length < members.length }
}

function unionMembers(type: ts.TypeNode): ts.TypeNode[] {
  if (ts.isParenthesizedTypeNode(type)) return unionMembers(type.type)
  return ts.isUnionTypeNode(type) ? type.types.flatMap(unionMembers) : [type]
}

function isNothing(type: ts.TypeNode): boolean {
  if (type.kind === ts.SyntaxKind.UndefinedKeyword) return true
  return ts.isLiteralTypeNode(type) && type.literal.kind === ts.SyntaxKind.NullKeyword
}

function compareFields(comparison: Comparison, at: string, wire: Fields, frontend: Fields) {
  for (const [name, wireShape] of wire) {
    const frontendShape = frontend.get(name)
    if (!frontendShape) {
      comparison.drift.push(`${at}.${name}: Rust has this field, the frontend's type doesn't`)
      continue
    }
    if (wireShape.mayBeAbsent && !frontendShape.mayBeAbsent) {
      comparison.drift.push(
        `${at}.${name}: Rust may leave it out or send \`null\`, the frontend's type says it's always there`,
      )
    }
    compareTypes(comparison, `${at}.${name}`, wireShape, frontendShape)
  }
  for (const name of frontend.keys()) {
    if (wire.has(name) || FRONTEND_FIELDS.has(`${at}.${name}`)) continue
    comparison.drift.push(`${at}.${name}: the frontend's type has this field, Rust doesn't`)
  }
}

function compareTypes(comparison: Comparison, at: string, wire: Shape, frontend: Shape) {
  // The same name on both sides is compared under that name, or is one imported type.
  if (sameReference(wire, frontend)) return
  const wireMembers = membersByKey(wire, comparison.wire)
  const frontendMembers = membersByKey(frontend, comparison.frontend)

  for (const [key, member] of wireMembers) {
    const other = frontendMembers.get(key)
    if (!other) {
      comparison.drift.push(`${at}: Rust has ${key}, the frontend's type doesn't`)
      continue
    }
    const wireFields = fieldsOf(member)
    const frontendFields = fieldsOf(other)
    if (wireFields && frontendFields) {
      compareFields(comparison, key === OBJECT ? at : `${at} ${key}`, wireFields, frontendFields)
    } else if (ts.isArrayTypeNode(member) && ts.isArrayTypeNode(other)) {
      compareTypes(comparison, `${at}[]`, shapeOf(member.elementType), shapeOf(other.elementType))
    } else {
      const [wireValue, frontendValue] = [mapOf(member)?.value, mapOf(other)?.value]
      if (wireValue && frontendValue) {
        compareTypes(comparison, `${at}[key]`, shapeOf(wireValue), shapeOf(frontendValue))
      }
    }
  }
  for (const key of frontendMembers.keys()) {
    if (!wireMembers.has(key)) comparison.drift.push(`${at}: the frontend's type has ${key}, Rust doesn't`)
  }
}

function sameReference(wire: Shape, frontend: Shape): boolean {
  const [wireName, frontendName] = [wire, frontend].map(({ members }) =>
    members.length === 1 ? referenceName(members[0]) : null,
  )
  if (!wireName || !frontendName) return false
  return (RENAMED[frontendName] ?? frontendName) === wireName
}

function referenceName(type: ts.TypeNode): string | null {
  return ts.isTypeReferenceNode(type) && !type.typeArguments ? type.typeName.getText() : null
}

const OBJECT = 'an object'

/** A union's members by what tells them apart, with its own side's aliases opened up. */
function membersByKey({ members }: Shape, types: Types): Map<string, ts.TypeNode> {
  const byKey = new Map<string, ts.TypeNode>()
  for (const member of members) {
    const alias = types.get(referenceName(member) ?? '')
    if (alias && ts.isTypeAliasDeclaration(alias)) {
      for (const [key, inner] of membersByKey(shapeOf(alias.type), types)) byKey.set(key, inner)
    } else {
      const type = withoutReadonly(member)
      byKey.set(memberKey(type), type)
    }
  }
  return byKey
}

function withoutReadonly(type: ts.TypeNode): ts.TypeNode {
  return ts.isTypeOperatorNode(type) && type.operator === ts.SyntaxKind.ReadonlyKeyword ? type.type : type
}

/** A map's two types, in either spelling: the bindings' `{ [key in K]: V }` or `Record<K, V>`. */
function mapOf(type: ts.TypeNode): { key: ts.TypeNode; value: ts.TypeNode } | null {
  if (ts.isMappedTypeNode(type)) {
    const key = type.typeParameter.constraint
    return key && type.type ? { key, value: type.type } : null
  }
  if (!ts.isTypeReferenceNode(type) || type.typeName.getText() !== 'Record') return null
  if (type.typeArguments?.length !== 2) return null
  const [key, value] = type.typeArguments
  return { key, value }
}

function memberKey(type: ts.TypeNode): string {
  if (ts.isArrayTypeNode(type)) return 'a list'
  const map = mapOf(type)
  if (map) return `a map by \`${map.key.getText()}\``
  if (!ts.isTypeLiteralNode(type)) return `\`${type.getText()}\``
  for (const member of type.members) {
    if (!ts.isPropertySignature(member) || !member.type) continue
    if (ts.isLiteralTypeNode(member.type) && ts.isStringLiteral(member.type.literal)) {
      return `\`${fieldName(member.name)}: ${member.type.getText()}\``
    }
  }
  return OBJECT
}
