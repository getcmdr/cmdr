<script lang="ts">
    /**
     * The toast raised when Quick Look refuses a file it would copy out first (inside an
     * archive, or on a phone or server) that’s over the Quick Look size limit (the backend
     * answers `tooLarge` before copying a byte). Says the file’s size and the limit, suggests
     * unpacking or copying it over, and offers the limit’s row in Settings > Advanced.
     * Raised by `showQuickLookTooLarge` (`quick-look-too-large.ts`), one at a time.
     */
    import { dismissToast } from '#lib/ui/toast/index.js'
    import Button from '#lib/ui/Button.svelte'
    import ToastActions from '#lib/ui/toast/ToastActions.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { getAppLogger } from '#lib/logging/logger.js'
    import { openSettingsWindow, settingAnchorId } from '#lib/settings/settings-window.js'

    interface Props {
        toastId: string
        /** The file's size, formatted. */
        sizeText: string
        /** The current limit, formatted. */
        limitText: string
        /** Whether the file is inside an archive (unpack it), else on a phone or server (copy it over). */
        insideArchive: boolean
    }

    const { toastId, sizeText, limitText, insideArchive }: Props = $props()

    const log = getAppLogger('fileExplorer')

    function handleDismiss(): void {
        dismissToast(toastId)
    }

    async function handleEditLimit(): Promise<void> {
        dismissToast(toastId)
        try {
            await openSettingsWindow(
                'quick-look-limit-toast',
                ['Advanced'],
                settingAnchorId('advanced.quickLookSizeLimitMb'),
            )
        } catch (err) {
            log.warn('Failed to open Settings from the Quick Look too-big toast: {err}', { err })
        }
    }
</script>

<div class="content">
    <p class="message">{tString('fileExplorer.quickLookTooLarge.message', { sizeText, limitText })}</p>
    <p class="message">
        {insideArchive
            ? tString('fileExplorer.quickLookTooLarge.hint', { limitText })
            : tString('fileExplorer.quickLookTooLarge.hintCopy', { limitText })}
    </p>
    <ToastActions>
        <Button size="mini" variant="secondary" onclick={handleDismiss}
            >{tString('fileExplorer.quickLookTooLarge.dismiss')}</Button
        >
        <Button size="mini" variant="primary" onclick={() => void handleEditLimit()}
            >{tString('fileExplorer.quickLookTooLarge.editLimit')}</Button
        >
    </ToastActions>
</div>

<style>
    .content {
        font-size: var(--font-size-sm);
    }

    .message {
        margin: 0;
        color: var(--color-text-primary);
    }
</style>
