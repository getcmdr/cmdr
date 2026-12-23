<script lang="ts">
    /**
     * The once-ever notice after the first Enter with several files selected, while Enter opens
     * only the one under the cursor (`selection-open.ts` raises it and spends its flag): what
     * happened, and the setting that opens them all.
     */
    import { dismissToast } from '#lib/ui/toast/index.js'
    import Button from '#lib/ui/Button.svelte'
    import ToastActions from '#lib/ui/toast/ToastActions.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { openSettingsToEnterOpensSelection } from './enter-opens-selection-link'

    interface Props {
        toastId: string
    }

    const { toastId }: Props = $props()

    function handleDismiss(): void {
        dismissToast(toastId)
    }

    async function handleOpenSettings(): Promise<void> {
        dismissToast(toastId)
        await openSettingsToEnterOpensSelection()
    }
</script>

<div class="content">
    <span class="message">{tString('fileExplorer.openSelection.hint')}</span>
    <ToastActions>
        <Button size="mini" variant="secondary" onclick={handleDismiss}>{tString('fileExplorer.edit.dismiss')}</Button>
        <Button size="mini" variant="primary" onclick={() => void handleOpenSettings()}
            >{tString('fileExplorer.edit.openSettings')}</Button
        >
    </ToastActions>
</div>

<style>
    .message {
        color: var(--color-text-primary);
    }
</style>
