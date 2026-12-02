# Per-language translation style guides

Each shipped locale gets a folder at `docs/i18n/<tag>/`, where `<tag>` is the locale's BCP-47 tag (the same tag as its
`apps/desktop/src/lib/intl/messages/<tag>/` catalog dir, e.g. `de`, `es-419`, `en-GB`). A full translation's folder
holds `style.md` (opening with a `## Digest`), `terms.json` (its term rulings), `decisions.md` (the distilled rulings
behind them), `mechanics.json` (its typography: quote marks, spacing, hedges to avoid), and `review-queue.md` (flags for
a future native reviewer). The concepts those rulings are keyed by live once, for every language, in `concepts.json`.
Schema and tools (`pnpm i18n:brief`, the termbase and mechanics checks): `termbase.md`.

Shared by every language: `translator-instructions.md` (the standing instructions) and `translation-principles.md`
(voice, names vs prose, no hedged grammar, native typography, escalation), both embedded in every brief, and
`source-queue.md`, where translators log English-side problems for the lead to resolve.

A style guide is the per-language half of the translation context. The other half is per-string and lives in the catalog
(each key's `@key.description`, `placeholders`, and screenshot). The split matters:

- **Per-string context** (in the catalog `@key` metadata): what THIS string means, where it appears, its constraints.
  Never repeated per language.
- **Per-language style** (here): tone, formality, terminology, brand handling, plural notes. Written once per language,
  applied to every string. Never repeated per string.

A translator (human or agent) reads the per-string `@key` context AND this language's style guide together, through a
batch brief that also carries the term rulings in play. The full translation process and the agent prompt that consumes
both live in [`../guides/i18n-translation.md`](../guides/i18n-translation.md).

## Selection roster

Which languages Cmdr plans to localize vs set aside for now: `language-selection-decisions.md`.

Formal vs informal address per language, with OS and retail evidence: `formal-informal-decisions.md`.

Which script each digraphic language ships in: `script-decisions.md`.

Cross-language process learnings discovered while translating (the pipeline, catalog mechanics, pile traps), shared
across batches: `translation-learnings.md`.

## Current language guides

One per shipped language (BCP-47 base tag), plus one per SCRIPT variant that ships its own catalog: a different script
is a full translation, never an overlay, so it needs its own terminology and its own guide (`zh-Hant` alongside `zh`).
Each may carry a "Decisions to confirm with David" section and a "Decision points" section; its sourced term rulings
live in the sibling `terms.json`.

A regional overlay (`en-GB`, `en-AU`, `es-419`, `pt-PT`) gets one too, but a different kind: it forks only the keys that
differ from its base, so its guide is about WHAT FORKS AND WHY, not tone or formality. It records the rulings behind
each fork, the forks it considered and deliberately skipped, and the evidence for both, so nobody re-litigates them.
`en-GB/style.md` is the worked example; `en-AU/style.md` shows how a second overlay points at a sibling instead of
restating it.

- [`cs`](cs/style.md)
- [`de`](de/style.md)
- [`en`](en/style.md)
- [`en-AU`](en-AU/style.md)
- [`en-GB`](en-GB/style.md)
- [`es`](es/style.md)
- [`es-419`](es-419/style.md)
- [`fr`](fr/style.md)
- [`hu`](hu/style.md)
- [`nl`](nl/style.md)
- [`pt`](pt/style.md)
- [`ru`](ru/style.md)
- [`sv`](sv/style.md)
- [`uk`](uk/style.md)
- [`vi`](vi/style.md)
- [`zh`](zh/style.md)
- [`zh-Hant`](zh-Hant/style.md)

## Starting a new language

Copy the whole `_template/` folder to `<tag>/` (`style.md`, an empty `terms.json`, a `mechanics.json` stub, and the
`decisions.md` and `review-queue.md` stubs), add `<tag>` to the list above, and fill in
[`style.md`](_template/style.md), digest included, and `mechanics.json` before the first translation pass (checking
`formal-informal-decisions.md` and `script-decisions.md` for pre-decided register and script calls). These files are
working notes, not catalog data: they are never loaded by the app and never affect the build. Unshipped tags once had
pre-ship research guides (register, script, and glossary calls, sourced from macOS and Microsoft); before writing a new
guide, recover its predecessor with `git show ba7f52fda2:docs/i18n/<tag>/style.md`.
