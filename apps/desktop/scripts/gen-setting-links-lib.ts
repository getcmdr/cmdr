/**
 * Builds the setting names the website's `/go/settings/` page shows: for every setting with a row in
 * the Settings window, its English label and the section it's in.
 *
 * The registry is parsed rather than imported, for the reason `gen-analytics-defaults-lib.ts` gives,
 * and through the same helpers. An entry the parser can't read stops the run, so a setting never
 * goes missing from the page unnoticed.
 */

import { IntlMessageFormat } from 'intl-messageformat'
import ts from 'typescript'
import { property, registryFiles, type SourceTree } from './gen-analytics-defaults-lib.ts'

/** The base English catalog: labels and section titles. */
export const EN_SETTINGS_CATALOG = 'apps/desktop/src/lib/intl/messages/en/settings.json'

/** What a link's ID may look like: the contract in `apps/website/src/lib/setting-links.ts`. */
const LINKABLE_ID = /^[A-Za-z0-9._-]{1,128}$/

/** Capabilities only debug and E2E builds have, so no shipped app shows their rows (`src-tauri/src/mcp/`). */
const DEV_BUILD_CAPABILITIES = new Set(['mcpHttpDoor'])

/** A label, or a label plus the wording of the OSes that name it differently. */
export type SettingLabel = string | { label: string; windows?: string; linux?: string }

/** Each page of the Settings window by its path in the sidebar ("Indexing > Drive indexing"), with its settings. */
export type SettingLinks = Record<string, Record<string, SettingLabel>>

interface ParsedSetting {
  id: string
  path: string[]
  labelKey: string
}

type Catalog = Record<string, unknown>

/** The string literal's text, or null for any other expression. */
function literal(node: ts.Expression | null): string | null {
  return node !== null && ts.isStringLiteralLike(node) ? node.text : null
}

function literalList(node: ts.Expression | null): string[] | null {
  if (node === null || !ts.isArrayLiteralExpression(node) || node.elements.length === 0) return null
  const texts = node.elements.map(literal)
  return texts.every((text) => text !== null) ? texts : null
}

/** False for internal state, and for a row only a debug or E2E build shows. */
function hasRow(entry: ts.ObjectLiteralExpression): boolean {
  if (property(entry, 'hidden')?.kind === ts.SyntaxKind.TrueKeyword) return false
  return !DEV_BUILD_CAPABILITIES.has(literal(property(entry, 'needsCapability')) ?? '')
}

/** Every registry entry in one file with a row: an object literal with both an `id` and a `default`. */
function parseSettings(source: string, file: string): ParsedSetting[] {
  const settings: ParsedSetting[] = []
  const visit = (node: ts.Node): void => {
    if (ts.isObjectLiteralExpression(node) && property(node, 'default') !== null) {
      const id = literal(property(node, 'id'))
      if (id !== null && hasRow(node)) {
        const path = literalList(property(node, 'section'))
        const labelKey = literal(property(node, 'labelKey'))
        if (path === null || labelKey === null) {
          throw new Error(`${file}: can't read the section or labelKey of "${id}". Both have to be plain literals.`)
        }
        settings.push({ id, path, labelKey })
      }
    }
    ts.forEachChild(node, visit)
  }
  visit(ts.createSourceFile(file, source, ts.ScriptTarget.Latest, true))
  return settings
}

/** The message as `platform` reads it, or null when the catalog has no such key. */
function messageOn(catalog: Catalog, key: string, platform: string): string | null {
  const message = catalog[key]
  return typeof message === 'string' ? String(new IntlMessageFormat(message, 'en').format({ platform })) : null
}

function labelOf(catalog: Catalog, setting: ParsedSetting): SettingLabel {
  const label = messageOn(catalog, setting.labelKey, 'macos')
  const windows = messageOn(catalog, setting.labelKey, 'windows')
  const linux = messageOn(catalog, setting.labelKey, 'linux')
  if (label === null || windows === null || linux === null) {
    throw new Error(`"${setting.id}" has no English label: ${EN_SETTINGS_CATALOG} lacks "${setting.labelKey}".`)
  }
  if (windows === label && linux === label) return label
  return { label, ...(windows !== label && { windows }), ...(linux !== label && { linux }) }
}

/** Every setting with a row, grouped by section, in registry order. */
export function buildSettingLinks(tree: SourceTree): SettingLinks {
  const catalog = JSON.parse(tree.read(EN_SETTINGS_CATALOG) ?? '{}') as Catalog
  // The registry's section names are ids. They're the English titles too, which this holds them to.
  const titles = new Set(
    Object.keys(catalog)
      .filter((key) => key.startsWith('settings.section.'))
      .map((key) => messageOn(catalog, key, 'macos')),
  )
  const links: SettingLinks = {}

  for (const setting of registryFiles(tree).flatMap((file) => parseSettings(tree.read(file) ?? '', file))) {
    if (!LINKABLE_ID.test(setting.id)) throw new Error(`A link can't carry the setting id "${setting.id}".`)
    const untitled = setting.path.find((name) => !titles.has(name))
    if (untitled !== undefined) {
      throw new Error(`"${setting.id}" is in section "${untitled}", which no settings.section.* title matches.`)
    }
    const section = (links[setting.path.join(' > ')] ??= {})
    section[setting.id] = labelOf(catalog, setting)
  }
  return links
}
