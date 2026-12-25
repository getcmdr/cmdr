/**
 * Writes the setting names the website's `/go/settings/` page shows (`gen-setting-links-lib.ts`).
 *
 * Usage (from `apps/desktop/`): `pnpm settings:links`. The `setting-links-fresh` check runs it too.
 */

import { writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { workingTree } from './gen-analytics-defaults-lib.ts'
import { buildSettingLinks } from './gen-setting-links-lib.ts'

const ROOT_DIR = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..')
const OUTPUT = 'apps/website/src/lib/setting-links.generated.json'

const links = buildSettingLinks(workingTree(ROOT_DIR))
const count = Object.values(links).reduce((sum, settings) => sum + Object.keys(settings).length, 0)
if (count === 0) throw new Error('Found no settings at all, so the registry moved or changed shape.')

writeFileSync(join(ROOT_DIR, OUTPUT), `${JSON.stringify(links, null, 2)}\n`)
console.log(`Wrote ${String(count)} settings in ${String(Object.keys(links).length)} sections to ${OUTPUT}.`)
