/**
 * The value unions the settings choose among, which `SettingsValues` in `types.ts` maps the
 * setting ids to. Import them from `types.ts`, which re-exports this file.
 *
 * ❗ `SettingsValues` itself stays in `types.ts`: the error report's triage-settings test embeds
 * that file to check its ids (`src-tauri/src/error_reporter/triage_settings.rs`).
 */

export type UiDensity = 'compact' | 'comfortable' | 'spacious'
export type FileSizeFormat = 'binary' | 'si'
/** How file sizes are displayed: `dynamic` picks the friendliest unit per file; the others force a fixed unit; `bytes` shows raw byte triads. */
export type FileSizeUnit = 'dynamic' | 'bytes' | 'kB' | 'MB' | 'GB'
export type DateTimeFormat = 'system' | 'iso' | 'short' | 'custom'
export type ThemeMode = 'light' | 'dark' | 'system'
/**
 * The user's answer to the Full Disk Access step: `allow` if they clicked "Open System
 * Settings" (presumably granted), `deny` if they declined, `unanswered` while the question
 * is still open.
 *
 * ❗ `unanswered` does NOT mean "we haven't asked". The wizard opens on the FDA step at
 * every launch while it holds, so someone can meet the question daily for a week and still
 * be here. It was called `notAskedYet`, and that name cost real triage time.
 *
 * Rust reads the persisted value at startup (`settings/loader.rs`), so the three tokens are
 * a wire contract, not just a frontend enum. Schema migration 6 renames the old token on
 * disk; the Rust side keeps a serde alias for it, since it reads the file first.
 */
export type FullDiskAccessChoice = 'allow' | 'deny' | 'unanswered'
export type ExtensionChangePolicy = 'yes' | 'no' | 'ask'
/** What ⌘V does in a pane when the clipboard holds no file URLs but has pasteable content (text, image, PDF). */
export type PasteClipboardAsFileMode = 'doNothing' | 'createFile' | 'createFileAndRename'
/**
 * Whether copy, move, and compress leave OS junk files out
 * (#314): the default the dialog's toggle starts from, or `ask` to start it off with a
 * "Don't ask again" link. The backend matches the names (`cmdr_fs::os_junk_files`).
 */
export type OsJunkFilesPolicy = 'include' | 'skip' | 'ask'

/** What happens to the originals a move left because their device gives no dates. */
export type UndatedOriginalsPolicy = 'keep' | 'delete' | 'ask'
/**
 * The policy the copy/move dialog's "files already exist" radios start on: the
 * dialog's own five choices, spelled as the wire `ConflictResolution` values
 * (`stop` = ask later). `rename` stays out: the dialog doesn't offer it upfront.
 */
export type DefaultConflictPolicy = 'stop' | 'skip' | 'overwrite' | 'overwrite_smaller' | 'overwrite_older'
export type DirectorySortMode = 'likeFiles' | 'alwaysByName'
/** What typing a letter in a pane does: jump the cursor, or narrow the list (quick filter). */
export type TypeToJumpMode = 'jump' | 'filter'
/**
 * What a listing's comparator is told (the Rust `DirectorySortMode`): the "Sort folders"
 * choice while "Show folders first" is on, else `mixedWithFiles`. `getDirectorySortMode()` folds
 * the two settings into it; it's never stored.
 */
export type ListingDirectorySortMode = DirectorySortMode | 'mixedWithFiles'
export type SizeDisplayMode = 'smart' | 'logical' | 'physical'
export type BriefColumnWidthMode = 'paneWidth' | 'limited'
export type AppColor = 'system' | 'cmdr-gold'
export type SizeColorsPalette = 'none' | 'app' | 'rainbow'
export type DateColorsPalette = 'none' | 'app' | 'wilting'
export type VolumeTintColor =
  | 'none'
  | 'red'
  | 'orange'
  | 'amber'
  | 'lime'
  | 'green'
  | 'teal'
  | 'cyan'
  | 'blue'
  | 'indigo'
  | 'purple'
  | 'pink'
  | 'brown'
/** Ordered list of selectable tints (excludes 'none'), as shown in the picker. */
export const VOLUME_TINT_COLORS: readonly Exclude<VolumeTintColor, 'none'>[] = [
  'red',
  'orange',
  'amber',
  'lime',
  'green',
  'teal',
  'cyan',
  'blue',
  'indigo',
  'purple',
  'pink',
  'brown',
] as const
/**
 * Which folders image indexing may cover: only the ones the user chose, or those plus every
 * folder above the importance threshold. Mirrors the backend `media_index::gate::IndexScope`
 * tokens.
 */
export type MediaIndexScope = 'chosen' | 'importance'

export type DownloadsNotificationsMode = 'in-app' | 'macos' | 'both' | 'neither'
export type LowDiskSpaceNotificationsMode = 'in-app' | 'macos' | 'off'

export type AiProvider = 'off' | 'cloud' | 'local'
/**
 * The local llama-server context window. Starts at 32,768: below that, one Ask Cmdr turn
 * cannot fit its own prefix plus a paged tool result
 * (`cmdr_agent::chat::budget::MIN_LOCAL_CONTEXT_TOKENS`). A smaller stored size from an earlier
 * build no longer validates, so it reads as the 32,768 default.
 */
export type AiLocalContextSize = '32768' | '65536' | '131072' | '262144'

/**
 * How much of an Ask Cmdr thread one message may carry. `'auto'` follows the model's known
 * window; a preset overrides it and is honoured as given (the section warns when it is
 * larger than the window Cmdr believes the model has).
 */
export type AskCmdrToolGroupsOnAnswer = 'collapse' | 'keep'

/** What Synchronize folders does with a delete on a side that has no trash: delete for good, or
 *  move it into `.cmdr-sync/deleted/<date time>/` on that side. */
export type SyncNoTrashTarget = 'deletePermanently' | 'keepInDatedFolder'
export type AskCmdrChatMemorySize = 'auto' | '16000' | '32000' | '60000' | '128000' | '200000'

/** Where one Ask Cmdr answer the user started pauses on its estimated spend and asks to keep going: an
 * amount in dollars, or `'never'`. */
export type AskCmdrSpendPause = '0.5' | '1' | '2' | '5' | '10' | 'never'

/**
 * UI language: `'system'` follows the OS locale (the default); any other value
 * is a BCP-47 locale tag with a loaded catalog (e.g. `'en'`, `'en-XA'`). The
 * valid non-`'system'` values are derived at runtime from the loaded catalogs
 * (`availableLocales()`), so they aren't a fixed union here. `string & {}` keeps
 * the `'system'` literal visible in autocomplete without it being swallowed by
 * the open `string` (which `'system' | string` would be, flagged as redundant).
 */
export type LanguageSetting = 'system' | (string & {})
