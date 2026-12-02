/**
 * Compiles every one of our own `.svelte` components in runes mode, so none can run in legacy mode.
 *
 * Why: in Svelte 5 a component with no rune in it (`$props`, `$state`, ...) compiles as a LEGACY
 * component, and loading even one flips Svelte's global legacy flag, which changes effect
 * scheduling for the whole app. See `src/DETAILS.md` § "Runes mode everywhere".
 *
 * Two halves, both wired into `svelteOptions` in `vite.config.js` (so the app build, `pnpm dev`, and
 * the Vitest suite all get them):
 *
 * - `runesForOwnSource` is Svelte's `compilerOptions.runes` (it takes a function of the filename):
 *   `true` under `src/`, `undefined` (Svelte's per-file inference) everywhere else, so third-party
 *   components in `node_modules` and `unplugin-icons`' virtual `~icons/*` ones compile as their
 *   authors intended.
 * - `refuseLegacyOptOut` is vite-plugin-svelte's `dynamicCompileOptions` hook. A component's own
 *   `<svelte:options runes={false} />` beats the compiler option, so this fails the compile of any
 *   of ours that carries one.
 */

/** Forward slashes, so the prefix check also holds on Windows. */
function toPosix(path: string): string {
  return path.replaceAll('\\', '/')
}

/** Whether `filename` is one of our components under `ownSourceDir`, outside any `node_modules`. */
function isOwnSource(filename: string, ownSourceDir: string): boolean {
  const file = toPosix(filename)
  const dir = toPosix(ownSourceDir).replace(/\/?$/, '/')
  return file.startsWith(dir) && !file.includes('/node_modules/')
}

/** Builds `compilerOptions.runes`: forced on for `ownSourceDir`, inferred elsewhere. */
export function runesForOwnSource(ownSourceDir: string): (options: { filename: string }) => boolean | undefined {
  return ({ filename }) => (isOwnSource(filename, ownSourceDir) ? true : undefined)
}

/** `<svelte:options ... runes={false} ... />`, the one way a component opts back into legacy mode. */
const legacyOptOut = /<svelte:options\b[^>]*\brunes\s*=\s*\{\s*false\s*\}/

/** Builds the `dynamicCompileOptions` hook that refuses a legacy opt-out in `ownSourceDir`. */
export function refuseLegacyOptOut(ownSourceDir: string): (data: { filename: string; code: string }) => void {
  return ({ filename, code }) => {
    if (isOwnSource(filename, ownSourceDir) && legacyOptOut.test(code)) {
      throw new Error(
        `${filename} opts out of runes mode with \`<svelte:options runes={false} />\`. ` +
          'Every Cmdr component compiles in runes mode: one legacy component flips Svelte into legacy ' +
          'effect scheduling for the whole app. Port it to runes instead (src/DETAILS.md § "Runes mode everywhere").',
      )
    }
  }
}
