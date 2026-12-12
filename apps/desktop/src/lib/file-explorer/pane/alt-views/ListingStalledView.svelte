<script lang="ts">
    import Button from '#lib/ui/Button.svelte'
    import Spinner from '#lib/ui/Spinner.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import type { MessageKey } from '#lib/intl/keys.gen.js'
    import type { StalledOn } from '#lib/ipc/bindings.js'

    /**
     * What a pane shows while its listing is stalled: the folder's volume has gone
     * quiet mid-read (`listing-stalled`). The backend keeps waiting and retrying, so
     * the spinner stays: this is a wait with words, not an error screen. Go back is
     * the same step as Esc during a load.
     */
    interface Props {
        folderPath: string
        /** What the folder lives on, as the backend proved it from the mount: picks the wording. */
        stalledOn: StalledOn
        onRetry: () => void
        onGoBack: () => void
    }

    const { folderPath, stalledOn, onRetry, onGoBack }: Props = $props()

    // `unknown` (a phone, a FUSE or cloud mount) keeps the line that names both. A
    // cloud-only archive isn't stuck at all: its provider downloads it, so it gets its own
    // heading too (getcmdr/cmdr#1934).
    const detailKey: Record<StalledOn, MessageKey> = {
        server: 'fileExplorer.listingStalled.detailServer',
        drive: 'fileExplorer.listingStalled.detailDrive',
        unknown: 'fileExplorer.listingStalled.detail',
        cloudFile: 'fileExplorer.listingStalled.detailCloudFile',
    }
    const titleKey: MessageKey = $derived(
        stalledOn === 'cloudFile' ? 'fileExplorer.listingStalled.titleCloudFile' : 'fileExplorer.listingStalled.title',
    )
</script>

<div class="stalled" role="status" aria-live="polite">
    <div class="content">
        <Spinner size="lg" />
        <h2 class="title">{tString(titleKey)}</h2>
        <p class="folder-path">{folderPath}</p>
        <p class="detail">{tString(detailKey[stalledOn])}</p>
        <div class="actions">
            <Button variant="primary" onclick={onRetry}>{tString('fileExplorer.listingStalled.tryAgain')}</Button>
            <Button onclick={onGoBack} keyHint="Esc" aria-keyshortcuts="Escape">
                {tString('fileExplorer.listingStalled.goBack')}
            </Button>
        </div>
    </div>
</div>

<style>
    .stalled {
        font-size: var(--font-size-md); /* allowed-typography: main window: no surface default, so this reading panel sets body size itself */
        display: flex;
        align-items: center;
        justify-content: center;
        height: 100%;
        padding: var(--spacing-xl);
        line-height: var(--font-line-height-prose);
    }

    .content {
        display: flex;
        flex-direction: column;
        align-items: center;
        max-width: 450px;
        text-align: center;
    }

    .title {
        font-size: var(--font-size-xl); /* allowed-typography: a panel heading above the 14px body, no named style at this size */
        font-weight: var(--font-weight-semibold); /* allowed-typography: pairs with the heading size above */
        margin: var(--spacing-lg) 0 var(--spacing-sm) 0;
        color: var(--color-accent-text);
    }

    .folder-path {
        color: var(--color-text-secondary);
        margin: 0 0 var(--spacing-lg) 0;
        word-break: break-all;
    }

    .detail {
        margin: 0;
    }

    /* Wraps rather than overflows: a localized "Go back" plus its chip can outgrow one line. */
    .actions {
        display: flex;
        flex-wrap: wrap;
        justify-content: center;
        gap: var(--spacing-sm);
        margin-top: var(--spacing-lg);
    }
</style>
