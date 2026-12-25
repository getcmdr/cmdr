/**
 * Keeps the developer's own network and accounts out of the translator screenshots' tracked files.
 *
 * The macOS capture runs on a real Mac, whose mounted shares and cloud drives show in the volume
 * chooser, and OCR copies what it reads into `screenshots/ocr-text.json`, in a public repo. Two halves:
 *
 *  - `redactLine` replaces them before a freshly read line is kept (`refreshOcrText`).
 *  - `findPrivateText` finds what still got through, for `couple-screenshots.ts --check`.
 *
 * Addresses are recognized by shape. A name has no shape, so `privateNamesOnThisMachine` asks the
 * machine what it has mounted. A name OCR misreads, or a local external disk's, isn't caught.
 */

import { spawnSync } from 'node:child_process'
import { existsSync, readFileSync, readdirSync } from 'node:fs'
import { homedir, userInfo } from 'node:os'
import { join } from 'node:path'
import { SUPPLEMENT_PLATFORMS } from './capture-platforms.ts'

/** Text the app would show for something of the developer's, and what the tracked file says instead. */
export interface PrivateName {
  /** Global, so every occurrence goes. */
  shown: RegExp
  placeholder: string
}

interface PrivateShape {
  what: string
  pattern: RegExp
  /** Matches that are the app's own samples. Every `placeholder` is one, so redacting twice changes nothing. */
  sample: RegExp
  placeholder: string
}

const PRIVATE_IP = [
  // Two octets are enough here: OCR often reads only the start of a cut-off address.
  String.raw`192\.168\.\d{1,3}(?:\.\d{1,3})?`,
  String.raw`10(?:\.\d{1,3}){3}`,
  String.raw`172\.(?:1[6-9]|2\d|3[01])(?:\.\d{1,3}){2}`,
  String.raw`169\.254(?:\.\d{1,3}){2}`,
  // Carrier-grade NAT, which Tailscale hands out.
  String.raw`100\.(?:6[4-9]|[7-9]\d|1[01]\d|12[0-7])(?:\.\d{1,3}){2}`,
  // IPv6 link-local and unique local.
  String.raw`f(?:e[89ab]|[cd][\da-f])[\da-f]:[\da-f:]+`,
].join('|')

const SHAPES: readonly PrivateShape[] = [
  {
    what: 'an email address',
    pattern: /[\w.+-]+@[\w.-]+\.[a-z]{2,}(?![\w-])/gi,
    sample: /[@.](?:example(?:\.com|\.org|\.net)?|testnas\.local|getcmdr\.com)$/i,
    placeholder: 'test_user_1@example.com',
  },
  {
    what: 'a private network address',
    pattern: new RegExp(String.raw`(?<![\w.:])(?:${PRIVATE_IP})(?![\d])`, 'gi'),
    sample: /^192\.168\.50(?:\.|$)/,
    placeholder: '192.168.50.10',
  },
  {
    what: "an account's temp folder",
    pattern: /\/var\/folders\/\w{2}\/\w{8,}/g,
    sample: /\/zz\/test_user_1$/,
    placeholder: '/var/folders/zz/test_user_1',
  },
]

/** The word before " on <private address>": a share's name, which goes with its address. */
const SHARE_ON_ADDRESS = new RegExp(String.raw`[^\s"]+(?= on (?:${PRIVATE_IP})(?!\d))(?! on 192\.168\.50\.)`, 'gi')

function escapeRegExp(text: string): string {
  return text.replaceAll(/[.*+?^${}()|[\]\\]/g, String.raw`\$&`)
}

/** `line` with the given names and every private-looking address replaced by samples. Pure. */
export function redactLine(line: string, names: readonly PrivateName[] = []): string {
  let out = line
  for (const { shown, placeholder } of names) {
    out = out.replaceAll(shown, placeholder)
  }
  out = out.replaceAll(SHARE_ON_ADDRESS, 'testshare')
  for (const { pattern, sample, placeholder } of SHAPES) {
    out = out.replaceAll(pattern, (match) => (sample.test(match) ? match : placeholder))
  }
  return out
}

/** Where `text` holds a private-looking address. Never returns the value: CI logs are public too. Pure. */
export function findPrivateText(text: string): { line: number; what: string }[] {
  return text
    .split('\n')
    .flatMap((content, index) =>
      SHAPES.filter(({ pattern, sample }) => [...content.matchAll(pattern)].some(([match]) => !sample.test(match))).map(
        ({ what }) => ({ line: index + 1, what }),
      ),
    )
}

/** The tracked files under `screenshots/`, the macOS set's and each supplement's. */
const TRACKED_FILES = ['capture-report.json', 'capture-skipped.json', 'coverage-report.md', 'ocr-text.json']

/** `findPrivateText` over every tracked file in `screenshotsDir`. */
export function findPrivateTextInFiles(screenshotsDir: string): { file: string; line: number; what: string }[] {
  return ['', ...SUPPLEMENT_PLATFORMS.map(({ id }) => id)]
    .flatMap((folder) => TRACKED_FILES.map((name) => join(folder, name)))
    .filter((file) => existsSync(join(screenshotsDir, file)))
    .flatMap((file) =>
      findPrivateText(readFileSync(join(screenshotsDir, file), 'utf8')).map((found) => ({ file, ...found })),
    )
}

/**
 * The "share on server" rows for the SMB mounts in `mount`'s output. Any server counts: the app says
 * an address in one place and the name it discovered in another, and `mount` knows only one of them. Pure.
 */
export function namesFromMounts(mountOutput: string): PrivateName[] {
  const shares = mountOutput
    .split('\n')
    .map((line) => /^\/\/[^/]+\/([^/]+?)(?:\/.*)? on \/.*\(smbfs\b/.exec(line)?.[1])
    .filter((share) => share !== undefined)
  return [...new Set(shares)].map((share) => ({
    shown: new RegExp(String.raw`(?<!\w)${escapeRegExp(decodeURIComponent(share))} on [\w.-]*\w(?::\d+)?`, 'g'),
    placeholder: 'testshare on testnas',
  }))
}

/** The "(account)" each `~/Library/CloudStorage` folder puts behind its provider's name. Pure. */
export function namesFromCloudFolders(folders: readonly string[]): PrivateName[] {
  return folders.flatMap((folder) => {
    const account = /^[^-]+-(.+)$/.exec(folder)?.[1]
    if (account === undefined) return []
    return [
      {
        shown: new RegExp(escapeRegExp(`(${account})`), 'g'),
        placeholder: account.includes('@') ? '(test_user_1@example.com)' : '(test_user_1)',
      },
    ]
  })
}

/** What this machine's own shares, cloud accounts, and home folder would read as in a picture. */
export function privateNamesOnThisMachine(): PrivateName[] {
  const mounts = spawnSync('mount', { encoding: 'utf8' })
  const cloudStorage = join(homedir(), 'Library', 'CloudStorage')
  return [
    ...namesFromMounts(mounts.error === undefined ? mounts.stdout : ''),
    ...namesFromCloudFolders(existsSync(cloudStorage) ? readdirSync(cloudStorage) : []),
    {
      shown: new RegExp(String.raw`/Users/${escapeRegExp(userInfo().username)}(?!\w)`, 'g'),
      placeholder: '/Users/test_user_1',
    },
  ]
}
