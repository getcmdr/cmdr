#!/usr/bin/env node
/**
 * Generates `crates/cmdr-explorer-command/src/labels.gen.rs`: the "Open in Cmdr" item's text per
 * language for Explorer's right-click menu, from the message catalogs. Pure logic lives in
 * `gen-explorer-labels-lib.ts` (unit-tested); this CLI does the filesystem I/O.
 *
 * Run via `pnpm intl:explorer-labels` from the desktop app dir. Never hand-edit the output: the app's
 * `src-tauri/src/intl/explorer_labels_test.rs` fails when it and the catalogs disagree. A Rust test
 * rather than a freshness check, since it also holds the DLL's language pick to the app's.
 */

import { writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { emitExplorerLabels, explorerLabels } from './gen-explorer-labels-lib.ts'
import { listLocales, loadCatalog } from './i18n-catalog-lib.ts'

const outFile = join(import.meta.dirname, '..', '..', '..', 'crates', 'cmdr-explorer-command', 'src', 'labels.gen.rs')

const labels = explorerLabels(Object.fromEntries(listLocales().map((locale) => [locale, loadCatalog(locale).messages])))
writeFileSync(outFile, emitExplorerLabels(labels))
console.log(`Wrote the Explorer menu item's text in ${String(labels.labels.length)} languages to labels.gen.rs`)
