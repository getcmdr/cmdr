/**
 * Handlers for the app-level dialog and window openers: the command palette,
 * search, "Go to path", settings, about, license key, error report, feedback,
 * "What's new", updates, onboarding re-entry, the `cmdr` command's install
 * toggle, and the about-window website/upgrade/close actions.
 *
 * The selection-dialog openers (`selection.selectFiles` / `selection.deselectFiles`)
 * live in `selection-handlers`, not here.
 */
import { openDebugLog } from '#lib/logging/open-debug-log.js'
import { openExternalUrl, quitApp } from '#lib/tauri-commands/index.js'
import { openSettingsWindow } from '#lib/settings/settings-window.js'
import { openShortcutsWindow } from '#lib/shortcuts/shortcuts-window.js'
import { openQueueWindow } from '#lib/file-operations/queue/queue-window.js'
import { openErrorReportDialog } from '#lib/error-reporter/error-report-flow.svelte.js'
import { openFeedbackDialog } from '#lib/feedback/feedback-flow.svelte.js'
import { startSettingsExport, startSettingsImport } from '#lib/settings-file/settings-file-flow.svelte.js'
import { openAcknowledgements } from '#lib/licensing/acknowledgements-trigger.svelte.js'
import { openWhatsNew } from '#lib/whats-new/whats-new-trigger.svelte.js'
import { openOperationLog } from '#lib/operation-log/operation-log-trigger.svelte.js'
import { openSuggestedOps } from '#lib/suggested-ops/suggested-ops-trigger.svelte.js'
import { showRemoteEditList } from '#lib/remote-edit/remote-edit-host.js'
import { openActivityWindow } from '#lib/activity/activity-window.js'
import { openNewChat, openOrFocusRail } from '#lib/ask-cmdr/ask-cmdr-trigger.svelte.js'
import { applySearchPrefill } from '#lib/search/search-state.svelte.js'
import { armAutoPromote } from '#lib/search/snapshot-promotion.js'
import { quickFindText } from '#lib/search/search-tags.js'
import { runMenuTriggeredCheck } from '#lib/updates/updater.svelte.js'
import { toggleCliCommand } from '#lib/cli-command/toggle-cli-command.js'
import { isTextInputFocused } from '#lib/utils/text-input-focus.js'
import { detached } from './detached'
import type { CommandHandlerRecord } from './types'

export const appDialogHandlers = {
  'app.commandPalette': ({ ctx }) => {
    ctx.dialogs.showCommandPalette(true)
  },

  'search.open': ({ ctx }) => {
    ctx.dialogs.showSearchDialog(true)
  },

  /**
   * Quick find (⌘⇧F): carry what was typed in the pane (filter or jump) into a
   * filename search of the current folder and everything under it, as one quoted
   * phrase so a space finds what it found in the pane, and let the first live batch
   * promote itself into the pane. An empty scope keeps the
   * default (the focused pane's current folder, resolved per run), so no
   * machine-specific path reaches a saved recent search; nothing typed is the
   * same flow with nothing typed yet, and rests on the dialog's empty state.
   */
  'search.quickFind': ({ ctx, explorerRef }) => {
    const query = quickFindText(explorerRef?.takeTypedPattern() ?? '')
    applySearchPrefill({ query, mode: 'filename', scope: '', isDirectory: null, autoRun: true })
    // Nothing typed starts no run, so nothing would claim the arm: the search the person
    // types next is theirs, and stays in the dialog.
    if (query !== '') armAutoPromote()
    ctx.dialogs.showSearchDialog(true)
  },

  'nav.goToPath': ({ ctx }) => {
    ctx.dialogs.showGoToPathDialog(true)
  },

  'app.settings': () => {
    // `openSettingsWindow` reports `settings_opened` itself, for every surface at once.
    detached(openSettingsWindow('command'))
  },

  'app.about': ({ ctx }) => {
    ctx.dialogs.showAboutWindow(true)
  },

  'app.licenseKey': ({ ctx }) => {
    ctx.dialogs.showLicenseKeyDialog(true)
  },

  'help.openShortcuts': () => {
    detached(openShortcutsWindow())
  },

  'help.accessibility': async () => {
    await openExternalUrl('https://getcmdr.com/trust/accessibility-guide')
  },

  'queue.show': () => {
    detached(openQueueWindow())
  },

  'help.viewDebugLog': () => {
    detached(openDebugLog())
  },

  'help.sendErrorReport': () => {
    openErrorReportDialog({ from: 'helpMenu' })
  },

  'app.exportSettings': () => {
    detached(startSettingsExport())
  },

  'app.importSettings': () => {
    detached(startSettingsImport())
  },

  'feedback.send': () => {
    openFeedbackDialog()
  },

  'app.acknowledgements': () => {
    openAcknowledgements()
  },

  'help.whatsNew': () => {
    detached(openWhatsNew())
  },

  'log.operationLog': () => {
    detached(openOperationLog())
  },

  // ⌘Z / Ctrl+Z: a focused field's text undo, else the operation log on the newest operation that can
  // still be rolled back, ❌ never a file undo by itself.
  // The dispatch core lets it past an open dialog only from a text field (`IN_TEXT_INPUTS_ONLY`).
  'edit.undo': () => {
    if (isTextInputFocused()) {
      // oxlint-disable-next-line typescript/no-deprecated -- the one way a page hands Undo to the focused field, as Edit > Undo's native `undo:` would
      document.execCommand('undo')
      return
    }
    detached(openOperationLog({ startAt: 'newestRollbackable' }))
  },

  'suggestedOps.show': () => {
    detached(openSuggestedOps())
  },

  'activity.show': () => {
    detached(openActivityWindow())
  },

  'remoteEdits.show': () => {
    showRemoteEditList()
  },

  'askCmdr.toggle': () => {
    openOrFocusRail()
  },

  'askCmdr.newChat': () => {
    openNewChat()
  },

  // Reached only where no app menu owns Quit (Windows and Linux); on macOS AppKit's item runs it.
  // Detached: the backend may hold the quit and ask, and on the way out the call never settles.
  'app.quit': () => {
    detached(quitApp())
  },

  'app.checkForUpdates': () => {
    detached(runMenuTriggeredCheck())
  },

  'cmdr.openOnboarding': async ({ ctx }) => {
    await ctx.dialogs.openOnboarding()
  },

  'app.toggleCliCommand': () => {
    // Detached: an install can sit on macOS's password dialog for as long as the user takes.
    detached(toggleCliCommand())
  },

  'about.openWebsite': async () => {
    await openExternalUrl('https://getcmdr.com')
  },

  'about.openUpgrade': async () => {
    await openExternalUrl('https://getcmdr.com/upgrade')
  },

  'about.close': ({ ctx }) => {
    ctx.dialogs.showAboutWindow(false)
  },
} satisfies Partial<CommandHandlerRecord>
