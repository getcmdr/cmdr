/**
 * The stored `behavior.textEditorApp` value that means "the macOS plain-text
 * default" (`open -t`). Mirrors `SYSTEM_DEFAULT_CHOICE` in
 * `crates/cmdr-file-tools/src/text_editor/`.
 *
 * ❗ A leaf with zero imports, so `settings/sections/` can name it without an
 * import cycle through `#lib/settings`.
 */
export const SYSTEM_DEFAULT_EDITOR_CHOICE = 'system'
