# Message catalogs

JSON message catalogs, one file per feature area, under `en/` plus one dir per translated locale.
`apps/desktop/scripts/vite-locale-catalogs.ts` builds one module per locale dir. Runtime: `../CLAUDE.md`.

## Layout

- `en/<area>.json`: messages for one area. The key prefix maps 1:1 to the filename (`settings.fsWatch.title` →
  `settings.json`), so one feature touches one file. `common.json` holds shared strings.
- `screenshots/`: capture artifacts referenced by `@key.screenshot`; one file serves many keys. PNGs are **gitignored**
  (kept in the main clone); the reports and `ocr-text.json` are tracked, so read their diff for private names. Don't
  hand-edit those `@key` fields or commit PNGs; regenerate with `pnpm i18n:shots` (`linux/`, the texts that differ
  there: `pnpm i18n:shots:linux`). `DETAILS.md` § Screenshots.
- `en-XA/`: the generated **pseudolocale** (accented, expanded, structure-preserving) for overflow testing.
  **Gitignored, regenerable** with `pnpm i18n:pseudo`; never hand-edit or hand-justify it (it auto-emits
  `sameAsSourceJustification`). Fixture: `test/fixtures/i18n-pseudolocale/`. `docs/guides/i18n.md` § Pseudolocale.
- `<lang>-<REGION>/` (`en-GB`, `pt-PT`): an **overlay**. It holds ONLY the keys that differ from its language base;
  everything else resolves through the fallback chain. A key identical to what it overrides fails `i18n-catalogs`
  (`coverage`) (delete it), and `sameAsSourceJustification` doesn't apply. A different-SCRIPT variant (`zh-Hant`) is a
  full translation instead. Rules: `docs/guides/i18n.md` § Overlay catalogs.

## Must-knows

- **Key shape: `area.feature.leaf`**: lowerCamel segments, dot-separated, at least two, first segment a known area
  (`desktop-message-key-naming`). Add an area by adding both a catalog file AND the area there.
- **English apostrophes are `’` (U+2019)**, which ICU ignores. A straight `'` in an ICU value is doubled (`''`): ICU
  reads a lone one before `{`/`<`/`#` as an escape and swallows what follows.
- **The RAW families never meet ICU**, so their apostrophes stay SINGLE and their `{token}`s are literal replacement
  targets: `errors.*`, plus the NATIVE ones Rust draws (`menu.*`, `licensing.windowTitle.*`, `main.instanceLock.*`)
  through `menu_t`, never `t()`. `i18n-catalogs` (`icu` section, ERROR) fails a raw value carrying `''`: the menu bar
  would show two. A per-OS raw value is the same whole-value `{platform, select, …}` block, split by
  `../platform-select.ts`. An `errors.*` value may also carry `{count, plural, …}` blocks, resolved by `getMessage()`
  (`../DETAILS.md` § Raw plurals); a native one may not (Rust has no resolver). A native key's `@key` description is the
  whole translator aid (no capture sees it): which menu, what it does, VERB or NOUN. `isRawKey()` is the single source;
  `DETAILS.md`.
- **A `<tag>` name must never equal a param name in the same message.** `Trans.svelte` merges the tag snippets into the
  interpolation params, so a shared name resolves to the tag handler and the sentence renders a stringified function
  instead of the value. Name the tag for its role, the param for its content: `<processName>{process}</processName>`.
  Enforced by `i18n-source` (ERROR): the message is valid ICU and renders without throwing.
- **Embed counts as preformatted `*Text` STRING params, not ICU `{n, number}`** (formatting is single-sourced in
  `#lib/intl`). Pass the raw integer alongside ONLY to drive `plural` selection. See `transfer.json`.
- **`@key` metadata is ARB-style sibling entries** (`@transfer.trash`), holding `description` + `placeholders` +
  optional `screenshot`, and `visibility` on off-screen keys. Codegen and runtime strip `@` entries; keep the twin in
  sync on renames. **Write `description` to set a translator up for excellence** (surface, trigger, constraints,
  do-not-translate tokens, plain-language placeholder meanings; NO ICU plumbing or tone). `DETAILS.md` § `@key` metadata
  schema.
- **Never hand-edit `../keys.gen.ts`.** Run `pnpm intl:keys` after any key add/remove/rename
  (`desktop-message-keys-fresh`).
- **A new key needs a real call site, or it fails `desktop-message-keys-unused`** (ERROR). Runtime-built keys use that
  check's closed dynamic-prefix allowlist. `DETAILS.md` § Dead-key honesty.

Depth (the `@key` schema, screenshots-by-filename, the dead-key honesty caveat, parity rules): `DETAILS.md`.
