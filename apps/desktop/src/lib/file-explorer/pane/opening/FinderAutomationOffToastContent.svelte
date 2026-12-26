<script lang="ts">
    /**
     * Get info's answer when the user has told macOS not to let Cmdr control Finder:
     * what to switch, and a button that opens the pane it lives in.
     *
     * Without this, every later Get info press did nothing at all, since macOS drops
     * the ask without a word (`crates/cmdr-file-tools/src/get_info.rs`).
     */
    import Button from '#lib/ui/Button.svelte'
    import ToastActions from '#lib/ui/toast/ToastActions.svelte'
    import { openAutomationSettings } from '#lib/tauri-commands/index.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { systemStrings } from '#lib/system-strings.svelte.js'
</script>

<div class="content">
    <span class="message"
        >{tString('commands.handler.getInfo.automationOff', {
            systemSettings: systemStrings.systemSettings,
            privacyAndSecurity: systemStrings.privacyAndSecurity,
            automation: systemStrings.automation,
        })}</span
    >
    <ToastActions>
        <Button variant="primary" size="mini" onclick={() => void openAutomationSettings()}>
            {tString('commands.handler.getInfo.openAutomationSettings', { automation: systemStrings.automation })}
        </Button>
    </ToastActions>
</div>
