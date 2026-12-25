/**
 * Reads a `/go/settings/…` address: which setting it names, and the app link that opens Cmdr there.
 * The contract is https://github.com/getcmdr/cmdr/issues/2420: the last path segment is the setting's
 * ID and alone decides, and everything before it is decoration for human eyes.
 *
 * The address is untrusted. Only an ID that passes `validId` goes into the app link, and nothing from
 * the address is ever shown: the names on the page come from `setting-links.generated.json`, which
 * `apps/desktop/scripts/gen-setting-links.ts` writes from the app's settings registry.
 *
 * Pure, so `e2e/setting-links.spec.ts` tests it without a page.
 */
import { detectVisitorOs, type Os, type VisitorNavigator } from './download-platforms'

/** A setting's English label, or the label plus the wording of the OSes that name it differently. */
export type SettingLabel = string | { label: string; windows?: string; linux?: string }

/** Each page of the Settings window ("Indexing > Drive indexing"), with its settings by ID. */
export type SettingLinks = Record<string, Record<string, SettingLabel>>

export type SettingLink =
  /** The address names no setting: Settings itself. */
  | { kind: 'settings'; appLink: string }
  | { kind: 'known'; appLink: string; section: string; label: string }
  /** A malformed ID, or a well-formed one this build of the site doesn't have. The app may still know the latter. */
  | { kind: 'unknown'; appLink: string }

const pagePath = '/go/settings'
const appSettings = 'cmdr://settings'

/** What the app accepts as an ID. Tested on the raw segment, so a percent-encoded one never passes. */
const validId = /^[A-Za-z0-9._-]{1,128}$/

function labelOn(label: SettingLabel, os: Os | null): string {
  if (typeof label === 'string') return label
  return (os === 'windows' || os === 'linux' ? label[os] : undefined) ?? label.label
}

/**
 * Whether the page may try the app link by itself. Not on a phone or tablet, where Cmdr doesn't run, and not in
 * Safari, which answers a scheme no app claims with an "address is invalid" alert: there, the button does it.
 */
export function triesAppByItself(nav: VisitorNavigator): boolean {
  const ua = nav.userAgent ?? ''
  const safari = /Version\/[\d.]+.* Safari\//.test(ua) && !/Chrom(e|ium)\//.test(ua)
  return detectVisitorOs(nav) !== null && !safari
}

export function readSettingLink(pathname: string, links: SettingLinks, os: Os | null): SettingLink {
  const id = pathname.slice(pagePath.length).split('/').filter(Boolean).at(-1)
  if (id === undefined) return { kind: 'settings', appLink: appSettings }
  if (!validId.test(id)) return { kind: 'unknown', appLink: appSettings }

  const appLink = `${appSettings}/${id}`
  for (const [section, settings] of Object.entries(links)) {
    if (Object.hasOwn(settings, id)) return { kind: 'known', appLink, section, label: labelOn(settings[id], os) }
  }
  return { kind: 'unknown', appLink }
}
