# CLIP semantic search — details

The depth behind `CLAUDE.md` (plan M3). Read this before any non-trivial work here: editing, planning, reorganizing, or
advising. The enrichment + query plumbing rides the existing subsystem unchanged; only this directory is CLIP-specific.

## The model (evidence-anchored)

- **OpenAI CLIP ViT-B/32**, HF `openai/clip-vit-base-patch32`, **MIT-licensed** weights (a commercial product can ship
  them; Apple's MobileCLIP is research-only and can't — `docs/notes/clip-coreml-rust-spike.md`). Embedding dim 512,
  image 224×224, text context 77.
- **Two Core ML `.mlpackage` towers** pinned in `pins.rs` (`CLIP_TOWERS`): the **image tower is 8-bit k-means
  palettized** (M5b, 2026-07-23), the **text tower stays fp**. Image ~83 MB (cosine min 0.9988 / mean 0.9995 vs torch
  fp32 over a 50-image fixture), text ~184 MB (cosine 1.0000), combined ~267 MB (down from ~392 MB non-palettized). The
  text tower stays fp because its 8-bit Core ML inference is all-NaN; 6-bit on the image tower falls below the 0.99 gate
  (min 0.957), so 8-bit is the floor.
- **Conversion is an out-of-tree dev script** (`apps/desktop/scripts/convert-clip-model/`), NEVER run by CI/pnpm: a
  throwaway `uv` venv (Python 3.11–3.12; coremltools/torch have no cp314 wheels), pinned `requirements.txt`. It bakes
  CLIP's per-channel `(x-mean)/std` normalization INTO the image model and prints each zip's SHA-256 + size + the
  David-upload handoff. `reference-tokenization.json` + `reference-vectors.json` are checked in (they back the Rust
  tests).
- **Both towers feed an `MLMultiArray`** (the exact path the spike proved), NOT a Core ML `ImageType` — a deliberate
  deviation that drops the CVPixelBuffer/MLImageConstraint FFI surface. So the image tower takes a float `[1,3,224,224]`
  CHW `[0,1]` tensor; the Rust side resizes + center-crops the decoded CGImage to 224 and divides by 255
  (`clip_pixels_from_cgimage` in `../backend/vision`), and the model bakes the normalization.
- **Models are hosted on the public Hugging Face repo `veszelovszki/cmdr-clip-vit-b32-coreml`** (uploads only with
  David's explicit approval; `hf` CLI + `secret HF_TOKEN`): the pinned `url` in `pins.rs` must serve the exact pinned
  bytes, else the checksum-verified download fails and the feature stays honestly gated off. The `resolve` URLs redirect
  to a CDN (reqwest follows) and support Range resume (verified 2026-07-16).

## Two vector spaces, two-part staleness

CLIP's space is DIFFERENT from the Vision feature print, so its embeddings live in a SEPARATE `media_clip_embedding`
table (schema v3 added it + the `media_status.clip_stamp` column — `../store/DETAILS.md`). Cosine-comparing across the
two would silently rank across incompatible spaces.

Staleness is two-part (`store::needs_enrichment` for Vision by `engine_version`; `store::needs_clip` for CLIP by
`clip_stamp`), decoupled on purpose (plan M3 Q5): installing/upgrading the CLIP model re-embeds CLIP for every image
WITHOUT re-running OCR/tags for everyone, and a Vision engine bump re-runs OCR/tags WITHOUT re-embedding CLIP.
`clip_stamp` is `clip;model={id or unpinned};img={image weights sha, 12 hex};os={major.minor.patch}` (the `img`
component names the image artifact that produced the row, so an embedding from any other artifact re-embeds; the OS
component re-embeds after an upgrade, which recompiles `.mlmodelc` and can drift ANE output); `None` when no model is
installed ⇒ CLIP is never attempted.

## One decode, two writer paths

The enrich core (`run_enrich_pool`, and the network core) computes `want_vision || want_clip` per image and calls
`backend.analyze_media(input, want_vision, clip_stamp)` — ONE decode runs the requested side(s). The macOS backend
decodes via ImageIO, runs the Vision requests when `want_vision`, and (when `want_clip`) resizes/center-crops the same
decode to 224 and hands the pixel buffer to the CLIP worker thread. Persistence is two INDEPENDENT writer messages
(`apply_media_upsert`): `upsert` writes the Vision row (identity + `engine_version` + OCR/tags/feature-print);
`upsert_clip` stamps `clip_stamp` + replaces `media_clip_embedding`, touching NO Vision column. A CLIP encode that can't
run yet (model still loading) yields `clip: None`, so the pass leaves `clip_stamp` unstamped and retries next pass — it
never fails the whole analysis on a transient CLIP miss. The `clip_stamp` reaches the passes via
`EnrichGates.clip_stamp` / `NetworkEnrichCtx.clip_stamp`, read once per pass from `clip::current_stamp(data_dir)`. The
whole-store `enrich_and_gc` wrapper is Vision-only (CLIP-agnostic, `clip_stamp: None`) and test-only now; production
reaches the scoped core directly with the installed stamp.

## The semantic-search on/off gate + delete-model

Semantic search is a real user toggle (`gate::semantic_search_enabled`, an atomic ON by default, seeded from the
FE-owned `mediaIndex.semanticSearch.enabled` at startup and live-applied by `media_index_set_semantic_search_enabled` in
`apps/desktop/src-tauri/src/commands/media_index/policy.rs`). Downloading the model is no longer the de-facto opt-in —
the toggle is.

**One atomic, both sides.** The gate is enforced at exactly two seams so read and write can't disagree:

- **Read:** `media_index_search_semantic` short-circuits to `[]` when the atomic is off (beside the master-toggle and
  empty-query checks).
- **CLIP write:** `clip::current_stamp` returns `None` when the atomic is off. Because `needs_clip(_, None)` is always
  false, EVERY pass type (full `run_pass_blocking`, network `run_network_pass_blocking`, live tick) computes
  `want_clip = false` and embeds no CLIP — without touching the per-pass `want_clip` line. Turning off mid-pass stops
  new CLIP work at the next image (the pass reads the stamp once per pass, so an in-flight pass finishes its current
  image's already-decided CLIP work; a `should_stop`-style per-image re-read isn't needed because turning off is
  non-destructive).

Enabling the toggle while a model is installed makes every image CLIP-stale again, so the command kicks the ready passes
(guarded on `is_installed`, so with no model it's a no-op — nothing to embed). Disabling kicks nothing and deletes
nothing: existing embeddings stay searchable until re-enabled or the model is deleted. Turning off ≠ erase.

**Delete model (`media_index_delete_clip_model`).** The explicit reclaim: `MediaScheduler::delete_clip_model` removes
the shared on-disk `clip-model` dir (both towers), then, for EVERY volume with a `media-{id}.db` (mounted or not —
`media_volume_ids` reads the data dir, so an unmounted NAS's embeddings are reclaimed too), prunes its
`media_clip_embedding` rows via the writer's `prune_all_clip`, `VACUUM`s, and drops the resident CLIP vector cache.
`prune_all_clip` deletes every embedding AND resets every `media_status.clip_stamp` to `''` in one transaction —
resetting the stamp is what makes a later re-download re-embed (the row goes CLIP-stale again against the reinstalled
stamp). Vision data (status/OCR/tags/feature print) is untouched, and CLIP embeddings aren't part of the `accounted`
aggregate (that counts `media_status` rows), so no aggregate delta. After the delete, `media_index_clip_model_status`
reads `installed: false`, so the UI returns to the download affordance. A volume whose writer won't start or whose
`prune_all_clip` SQLite refuses makes `delete_clip_model` answer a `PruneFailure` (after still pruning every other
volume), and the command answers `ReclaimError::NotDeleted`, so the panel shows its "couldn't delete" line instead of
claiming the embeddings are gone.

## The Core ML towers + worker thread (`macos.rs`)

Mirrors the Vision backend's threading discipline: `MLModel` is `!Send` and a synchronous ANE predict is an XPC
round-trip that can overrun a small stack, so ONE dedicated 8 MB-stack `clip-worker` thread owns every loaded tower and
SERIALIZES every predict (Apple's pooled-inference recommendation). `encode_text` (query-time) and `encode_image` (from
the Vision worker) both send a job to it and block for the reply, so no `!Send` object crosses a boundary — only the
input ids / pixel `Vec` in and the embedding `Vec<f32>` out. `.mlpackage` is compiled to `.mlmodelc` on-device at first
load (`compileModelAtURL:error:`) and the compiled bundle is cached beside the model so later launches skip the 1–2 s
compile; after a verified compile the `.mlpackage` source is reclaimed (§ Model install). Every `unsafe` block carries a
per-site `// SAFETY:` (the objc2-core-ml `MLMultiArray` fills/reads via `dataPointer`, the `MLDictionaryFeatureProvider`
build, the CoreGraphics `CGBitmapContextCreate` render). The tokenizer (`tokenizer.rs`, `instant-clip-tokenizer`)
produces the fixed `[1,77]` int32 sequence (`[BOS] content [EOS]`, EOS-padded), pinned bit-exact to the HuggingFace
reference.

### Each tower loads on demand, and reclaims its own source

`towers.rs` holds the part that has nothing to do with Core ML: a `Towers<E: TowerEngine>` with one slot per tower, each
filled by the FIRST job that needs it and then held for the process. `macos.rs` supplies the production engine
(`CoreMl`); a fake engine in `towers.rs`'s tests supplies the rest, which is what makes these rules testable with no
model on disk and no ANE.

The job already knows which tower it needs, and now the type does too: `ClipInput::Ids` only ever reaches the text tower
and `ClipInput::Pixels` only ever the image tower (`ClipInput::tower`), so nothing can route a job to the wrong half and
no separate `tower` argument can disagree with the payload.

**Decision: the M5a source reclaim is per tower, and never rides on another tower's word.** A tower's `.mlpackage` is
deleted once THAT tower has loaded and encoded a sane zero-input embedding through its own compiled model. **Why:** the
reclaim used to require both towers, which was free when both always loaded. Once loads are lazy that precondition is a
trap in both directions. Keeping it pair-wise means an enrichment-only session never reclaims anything, trading ~246 MB
of RAM for ~550 MB of permanent disk, and nothing measures disk, so it would never show up. Dropping it to "any tower
verified" would delete a source on the strength of a model that never ran. Per-tower is the only shape where the
guarantee still reads the same as before: **a source is never reclaimed on the strength of a tower that hasn't verified
sane**. It works because the artifacts are already per-tower on disk (`package_path` / `compiled_path`), the sanity
check is a per-tower NaN screen, and `is_installed` is a per-tower package-OR-compiled test that a half-reclaimed dir
still satisfies.

**The guard encode runs only while a source is still there to reclaim.** Post-reclaim (every launch after the first) a
load spends no throwaway encode, so lazy loading doesn't move that cost into a user's first typed query. A tower whose
guard encode comes back unusable keeps its source and is still served to callers: the guard decides the delete, not
whether the feature runs.

A load failure is cached per tower, so a broken install costs one failed load rather than one per job, and a text tower
that won't load leaves enrichment's image tower working.

## What holding the towers costs

**A loaded tower is held for the process lifetime.** Nothing drops it; what a session controls is which towers it loads
at all (§ "Each tower loads on demand, and reclaims its own source"). What that costs is decided by the compute units
Core ML loads them under, `COMPUTE_UNITS` in `macos.rs`.

**Decision: `CPUAndNeuralEngine`, never the GPU.** **Why:** the GPU path (`All`, `CPUAndGPU`) materializes every weight
into its own buffer, while the CPU and Neural Engine path reads the weights from the mmap'd `weight.bin` and holds only
scratch buffers. Measured on an M3 Max, macOS 27.2.1, release-profile harness, 2026-12-03
(`../../../../../docs/notes/performance/clip-compute-units-2026-12-03.md`):

- Memory with both towers held: **~10 MB** against ~280 MB under `All` in a fresh process (~70 MB after Vision has run
  in the same process, since the two share GPU state).
- Speed: a CLIP predict takes 11 ms against 5, and a warm query 8.5 ms against 2.9. An enrichment pass loses 3% (first
  pass, Vision dominates) to 13% (CLIP-only re-embed) of its images/s, and ~13 ms more CPU per image.
- That's the rule David set on #232: switch if enrichment stays within ~25% and a warm query under ~50 ms. It also
  closed #233: at ~10 MB there's nothing worth unloading after idle.

⚠️ **`CPUAndNeuralEngine` runs on the CPU for these towers**: it matched `CPUOnly` to the decimal, so the Neural Engine
takes no part. ⚠️ **Where a GPU-path bill shows up depends on the OS**: on macOS 26 / M1 Max (2026-08) it was
`MALLOC_LARGE` regions shaped like the weight matrices, 307–412 MB, with the fp32 text tower carrying ~80%
(`../../../../../docs/notes/performance/idle-malloc-large-clip-towers-2026-08-21.md`); on macOS 27 / M3 Max it's
untagged VM, and the image tower alone costs ~280 MB. So read a live app's CLIP cost by footprint, not by region
fingerprint.

**The residency harness** is `clip::macos::residency_test` (`#[ignore]`d, env-gated: it needs the real model on disk).
Its contract is the shipped assignment: both towers under `COMPUTE_UNITS` grow `phys_footprint` by under 64 MB. The
speed side is `clip::macos::compute_units_bench`; the note above has the command.

## Model install (`install.rs`, media_index Decision 9)

New code reusing only `ai::download::download_file` (the resumable HTTP GET). Distinct from the GGUF two-flag gate: Core
ML models are `.mlpackage` DIRECTORY bundles (zipped), so this adds a zip extractor (with a zip-slip guard) and, unlike
`ai/`'s size-only check, a **SHA-256 verify BEFORE unpacking**. A truncated/tampered download never reaches the
extractor, so a half-model can never load and mis-embed (data safety, `verify_checksum` red→green tests).
`identity::installed_stamp` builds the `clip_stamp`.

**Decision: the pins are their own module.** `pins.rs` holds the model id, the tower table (`ClipTowerSpec`,
`CLIP_TOWERS`), each tower's paths (`clip_model_dir`, `package_path`, `compiled_path`), and the SHA-256 hasher. **Why:**
`install.rs` and `identity.rs` both need that vocabulary, and `install.rs` also calls `identity.rs` (presence, the swap
lock, markers), so keeping the vocabulary in `install.rs` welded the two into a cycle (`module-cycles`). With `pins.rs`
underneath both, `install` → `identity` → `pins` is one direction. The stamp's OS component (`os_version`) sits behind
the `platform/` seam (`docs/guides/platform-seams.md`), one file per OS.

**The M5a package reclaim (plan M5a).** The model dir would otherwise be 1.1 GB, keeping BOTH the ~550 MB combined
downloaded `.mlpackage` sources and the compiled `.mlmodelc`. Instead, on the `clip-worker` thread's first load of a
tower, once that tower loads AND its zero-input encode is sane (512-d, all-finite, guarding against a NaN-emitting
model), its `.mlpackage` source is deleted (`reclaim_source_package`), keeping only the compiled model (~350 MB dir once
both towers have been through it, faster first load). The per-tower rule and why it has to be per-tower: § "Each tower
loads on demand, and reclaims its own source". **Tradeoff:** the `.mlmodelc` is OS-version-specific, so an OS upgrade
can invalidate it, and with the source gone we can't recompile locally. `load_tower` handles this: it prefers the cached
`.mlmodelc`; if it won't load it drops the stale compiled and, if a `.mlpackage` is still present, recompiles from it;
if NEITHER a loadable compiled model nor a source remains, it returns `NotAvailable` having deleted the stale compiled —
so `is_installed` (**`.mlpackage` OR `.mlmodelc` present per tower**) flips to `false` and the standard
`media_index_download_clip_model` flow refetches the pinned zip (same sha contract). A rare ~200 MB re-download vs ~550
MB saved on every launch, and never a crash or a silently-dead feature. The filesystem decisions (`is_installed`,
`reclaim_source_package`, `drop_compiled`) are unit tested; the FFI compile/load around them isn't (needs Core ML + the
real model).

**Decision: a tower is known by its weights, and an embedding is stamped by the tower that made it.** **Why:** an
install check that only looked for the tower directories read an older model under the same names as the pinned one, so
the app never upgraded it and stamped the older model's embeddings with the pinned model's id. The mechanics
(`identity.rs`, `install.rs`, both over the shared pins in `pins.rs`):

- **Identity**: the SHA-256 of a tower's `weight.bin`, which Core ML copies verbatim into the compiled `.mlmodelc`
  (verified on macOS 27.2.1 against both pinned towers, 2026-12-03), so `ClipTowerSpec::weights_sha256` recognizes the
  pinned model before and after the source reclaim. It's cached in a `<package_dir>.sha256` marker; an install from
  before markers hashes its weights once (~340 MB) and records whatever it finds, pinned or not.
- **An older install keeps serving.** `is_installed` is presence only, so search and enrichment carry on, and its rows
  stamp `model=unpinned;img=<its own weights>`.
- **No needless download**: `downloads` fetches only towers whose identity isn't the pinned one, so an unmarked install
  of the pinned model needs nothing.
- **Upgrades stage, then swap.** A download unpacks into `clip-model.staging/`, where its archive hash AND weights hash
  are checked; the install that completes the set (every tower pinned, live or staged) then swaps it in through
  `recover_for`: under `identity::swap_lock`, per tower, it drops the live marker, moves the live files to
  `staging/retired/`, moves the staged source in, and its marker last, then bumps `identity::GENERATION`. `Towers` reads
  identity and loads under the same lock, and drops both slots when the generation moves, so the next job loads the new
  tower. Only a complete set swaps, so the two towers never come from different models.
- **Decision: one idempotent `install::recover` settles every state a swap can stop in.** **Why:** a crash or I/O error
  between moving the live tower aside and moving the staged one in left a tower missing, so `installed` read false (the
  launch upgrade skipped) and the planner saw a pinned staged copy (the manual download planned nothing): stranded for
  good. `recover` commits a complete verified staged set, restores a missing live tower from `retired/` otherwise, bumps
  the generation whenever it touched the live set (even when a move errored halfway, so a loaded tower never outlives
  its files), fsyncs both dirs, and removes the whole staging dir once the live set is the pinned model. Every step's
  order (marker out first, marker in last) leaves a state the next `recover` finishes. It runs at launch
  (`commands/media_index/clip_model.rs`, `spawn_recover_and_upgrade`), first in every `downloads` plan, and after every
  staged install.
- **The background upgrade** runs at launch when a model is installed and `install::downloads` still lists a tower. It
  stops if semantic search is turned off or the model is deleted, and an upgrade planned over an installed model
  (`ClipDownload::replaces_live`) never swaps into a model deleted meanwhile. Turning semantic search off, or launching
  with it off, drops the staging dir (`recover` checks the gate); deleting the model (`install::remove`, which the
  scheduler's `delete_clip_model` calls) removes it too.
- **A staged archive never retries forever.** `ClipDownload::size_bytes` lets `ai::download::download_file` treat a file
  already at full size (a quit during install) as fetched with no request, and a 416 to a resume as fetched too; the
  install verifies either way. An archive that fails verification is deleted, since the download resumes by appending
  and the same bytes would fail on every launch. An I/O failure keeps it for a resume.
- **The CLIP transfer reports no progress.** `download_file` reports through its caller's callback only: the local LLM's
  install emits `ai-download-progress`, and the CLIP path passes a no-op (the settings card shows no transfer progress),
  so a background CLIP upgrade never drives the local-AI section or toast.
- **Truthful stamps across a swap.** A pass reads its stamp once, so the image encode carries that stamp
  (`VisionBackend::analyze_media`'s `clip_stamp`, `Towers::encode_image_as`) and the worker refuses (`NotAvailable`)
  unless the loaded image tower's own stamp is that one. The row stays unstamped and re-embeds next pass under the new
  stamp. Until a row re-embeds, its old vector stays searchable (the same window any model or OS change has).
- **The `img=` component re-embeds every row stamped before it, once**: those rows' producing tower is unknown, since
  the older check couldn't tell. CLIP-only, through the normal `needs_clip` path; Vision data is untouched.

## The query path

`media_index_search_semantic(volume_id, query, limit)` (IPC, registered in the `ipc.rs` manifest) runs OFF the IPC
thread (`spawn_blocking`): tokenize + warm-text-tower encode (`clip::encode_text_query`, which hops to the CLIP worker)
→ `MediaIndex::search_semantic(query_vec, limit)` brute-force top-k over a SECOND resident CLIP cache
(`vector::cache::get_or_load_clip`, keyed `(db_path, EmbeddingTable::Clip)`, invalidated per completed pass, dropped by
the memory watchdog with the feature-print cache). The read API takes the already-encoded query VECTOR, so it's a pure
vector query testable with deterministic vectors; the command owns the encode. `[]` (never an error) when indexing is
off, no model is installed, or the volume has no CLIP embeddings — so the UI voices coverage. Answers offline from
`media.db`.

**Latency:** the text tower loads on the FIRST query of the process and stays warm after it, so that one query wears the
cold Core ML load and every later one is a warm encode. Under the shipped `CPUAndNeuralEngine` (M3 Max, macOS 27.2.1,
release-profile harness, warm `.mlmodelc` cache, 2026-12-03): **~270 ms** for the first query, **~8.5 ms** warm. The
very first query after an install also pays the one-time reclaim guard encode while the tower still has its `.mlpackage`
source (2.14 s on an M1 Max under `All`, 2026-08-27); that happens once ever. The vector top-k is brute force below ~50k
stored vectors and the per-volume ANN index at or above it (`../ann/DETAILS.md` — the engine decision went to `usearch`
by a measured spike; `sqlite-vec` was disqualified as not actually ANN).

**The residency harness** behind § "What holding the towers costs" is `clip::macos::residency_test`, `#[ignore]`d and
env-gated because it needs the real ~267 MB model on disk:

```sh
CMDR_CLIP_MODEL_DIR=~/Library/Application\ Support/com.veszelovszki.cmdr/clip-model \
  cargo nextest run -p cmdr-index --run-ignored only clip::macos::residency_test --no-capture
```

`CMDR_CLIP_COMPUTE_UNITS=all|cpu-gpu|cpu|cpu-ane` re-runs the same measurement under another assignment, and
`CMDR_CLIP_TOWER=image|text` loads one tower alone to attribute the bill between them. Only the shipped configuration
(both towers, `COMPUTE_UNITS`) carries assertions; every other combination reports its numbers and returns.

## Frontend

- **`search_semantic` is the PRIMARY text→image signal** in the Search dialog's image grid
  (`src/lib/search/ImageSearchResults.svelte`): each keystroke runs semantic + OCR in parallel, semantic hits lead
  (snippet-less tiles with a "matched description" reason via `search.imageResults.matchedDescription`), then OCR
  keyword hits not already shown (dedup by path). With no model, semantic returns `[]` and the grid degrades to
  OCR-only. The three test mocks (`ImageSearchResults.{gating,a11y}.test.ts`, `SearchDialog.svelte.test.ts`) stub
  `mediaIndexSearchSemantic → []`.
- **Settings download** (`MediaIndexClipModel.svelte` in the Image search card): self-gates on Apple Silicon
  (`is_local_ai_supported`), shows install state + a "Download model (~X MB)" button (honest size from
  `media_index_clip_model_status`), and downloads/installs via `media_index_download_clip_model`, which kicks a pass so
  already-enriched images gain CLIP embeddings (like a threshold decrease). An unconfigured status (`!configured`, no
  published artifact) renders "Coming soon" instead of the download button.

## Testing

The tokenizer is pinned bit-exact to `reference-tokenization.json`, and the encode path against `reference-vectors.json`
(both checked in from the conversion script). `verify_checksum` and the install/reclaim filesystem decisions are real
red→green unit tests, as are the lazy-load and per-tower reclaim rules in `towers.rs`: a fake `TowerEngine` over a real
temp model dir pins "an enrichment-only session never loads the text tower" and "only the tower that verified loses its
source" with no model and no ANE. The delete-model path is pinned by
`writer::tests::prune_all_clip_drops_embeddings_resets_stamps_and_keeps_vision` and
`enrich_tests::delete_clip_model_removes_the_model_and_every_volumes_embeddings`. The Core ML FFI itself isn't unit
tested (it needs the real model on-device).
