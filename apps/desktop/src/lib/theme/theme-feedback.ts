/**
 * The author's feedback loop in the main window: one toast that says "your last save has a
 * problem on line 12", updated in place on every save, cleared on a clean one and on switching
 * away; and "Reload theme". The detail lives on the status line in Settings > Appearance; the
 * toast is the nudge an author sees with Settings closed.
 *
 * Only the main window runs it (`initThemeFeedback`): every window hears `cmdr-theme-changed`,
 * and one toast per window would stack.
 */

import type { ActiveTheme } from '#lib/ipc/bindings.js'
import { openThemesFolder, reloadTheme } from '#lib/tauri-commands/index.js'
import { addToast, dismissToast } from '#lib/ui/toast/index.js'
import { nextStepToast } from '#lib/ui/toast/next-step-toast.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { getSetting } from '#lib/settings/index.js'
import { openSettingsWindow, settingAnchorId } from '#lib/settings/settings-window.js'
import { openFileInEditor } from '#lib/text-editor/open-file-in-editor.js'
import { joinPath } from '#lib/path/grammar.js'
import { currentTheme, onThemeAdopted } from './theme'
import { fileIsGone, selectedFileName, toastProblems } from './theme-problems'
import ThemeProblemToast from './ThemeProblemToast.svelte'

const log = getAppLogger('theme')

/** The ONE toast id for the whole loop: every save's problems, a reload's answer, and the clear. */
export const THEME_TOAST_ID = 'theme-feedback'

/** Wider than the 360 default: a problem names a key, a value, and a suggestion. */
const TOAST_WIDTH_PX = 420

/** Whether the problem toast is up, so a clean answer knows there's something to clear. */
let raised = false

/** Says what this answer means for the toast: raise or update it, or clear it. */
function follow(theme: ActiveTheme): void {
  const problems = toastProblems(theme)
  const fileName = selectedFileName(theme.selection)
  if (problems.length === 0 || fileName === null) {
    if (raised) dismissToast(THEME_TOAST_ID)
    raised = false
    return
  }
  addToast(ThemeProblemToast, {
    id: THEME_TOAST_ID,
    level: 'warn',
    dismissal: 'persistent',
    widthPx: TOAST_WIDTH_PX,
    props: {
      fileName,
      problems,
      onOpenFile: fileIsGone(theme) ? undefined : () => void openSelectedThemeFile(fileName),
      onShowAll: () => void openThemeSettings(),
    },
    onDismiss: () => {
      raised = false
    },
  })
  raised = true
}

/** Opens the selected theme file in the user's text editor (their choice wins, `openFileInEditor`). */
export async function openSelectedThemeFile(fileName: string): Promise<void> {
  const folder = await openThemesFolder()
  if (folder.status === 'error') {
    log.warn("Couldn't find the themes folder to open {fileName}: {error}", { fileName, error: folder.error.type })
    return
  }
  await openFileInEditor(joinPath(folder.data, fileName))
}

/** Opens Settings at the theme picker, whose status line lists every problem. */
export async function openThemeSettings(): Promise<void> {
  try {
    await openSettingsWindow('theme-toast', ['Appearance', 'Colors and formats'], settingAnchorId('theme.active'))
  } catch (error) {
    log.warn("Couldn't open Settings from the theme toast: {error}", { error })
  }
}

/**
 * "Reload theme": re-reads the selected file now. With no file theme selected it says so; a
 * clean reload says that, in the same toast slot; problems raise the usual toast (the answer's
 * event would too, and whichever lands second updates the first in place).
 */
export async function reloadSelectedTheme(): Promise<void> {
  const selection = currentTheme()?.selection ?? getSetting('theme.active')
  if (selectedFileName(selection) === null) {
    addToast(tString('commands.handler.themeReloadNoFile'), { ...nextStepToast(THEME_TOAST_ID), level: 'info' })
    raised = false
    return
  }
  const theme = await reloadTheme()
  if (toastProblems(theme).length > 0) {
    follow(theme)
    return
  }
  addToast(tString('commands.handler.themeReloaded'), { id: THEME_TOAST_ID, level: 'success' })
  raised = false
}

/** Starts the loop in the main window. Returns the teardown. */
export function initThemeFeedback(): () => void {
  const current = currentTheme()
  if (current) follow(current)
  return onThemeAdopted(follow)
}
