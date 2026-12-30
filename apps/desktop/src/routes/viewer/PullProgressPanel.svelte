<script lang="ts">
    /**
     * The viewer's mid-screen "fetching this file" state, shown in place of content while
     * an open has pulled its file into a preview temp for more than a second, or while a
     * cloud provider downloads a cloud-only file the open waits on.
     * Presentational: `createViewerPull` decides when it shows and what it draws.
     */
    import Button from '#lib/ui/Button.svelte'
    import ProgressBar from '#lib/ui/ProgressBar.svelte'
    import Spinner from '#lib/ui/Spinner.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { formatByteSize } from '#lib/units/index.js'
    import type { CloudDownload } from '#lib/ipc/bindings.js'

    interface Props {
        fileName: string
        bytesDone: number
        bytesTotal: number | null
        /** `null` when the size is unknown: a spinner and a running count instead of a bar. */
        fraction: number | null
        /** No new bytes for a while, so the bar stops shimmering. */
        stalled: boolean
        /**
         * Set while a cloud provider downloads the file, or the archive it sits in: it reports
         * no bytes, so a spinner, what downloads from whom, and its size.
         */
        cloud?: CloudDownload | null
        /** The bytes are those of the disk image around the file, while it's being checked. */
        checking?: boolean
        onCancel: () => void
    }

    const { fileName, bytesDone, bytesTotal, fraction, stalled, cloud = null, checking = false, onCancel }: Props = $props()

    const title = $derived.by(() => {
        if (checking) return tString('fileOperations.transferProgress.stageCheckingDiskImage')
        if (cloud === null) return tString('viewer.pull.title', { fileName })
        return cloud.provider === null
            ? tString('viewer.pull.cloudTitleUnknownProvider', { fileName: cloud.fileName })
            : tString('viewer.pull.cloudTitle', { fileName: cloud.fileName, provider: cloud.provider })
    })
</script>

<div class="pull-panel">
    <p class="pull-title">{title}</p>
    {#if cloud !== null}
        <Spinner size="md" />
        <p class="pull-cloud-detail type-caption">
            {tString('viewer.pull.cloudDetail', { size: formatByteSize(cloud.bytes) })}
        </p>
    {:else if fraction !== null && bytesTotal !== null}
        <div class="pull-bar">
            <ProgressBar value={fraction} ariaLabel={title} animated={!stalled} />
        </div>
        <p class="pull-bytes type-caption">
            {tString('viewer.pull.progress', {
                doneText: formatByteSize(bytesDone),
                totalText: formatByteSize(bytesTotal),
            })}
        </p>
    {:else}
        <Spinner size="md" />
        <p class="pull-bytes type-caption">
            {tString('viewer.pull.progressUnknownTotal', { doneText: formatByteSize(bytesDone) })}
        </p>
    {/if}
    <Button variant="secondary" onclick={onCancel}>{tString('viewer.error.cancel')}</Button>
</div>

<style>
    .pull-panel {
        display: flex;
        flex: 1;
        flex-direction: column;
        align-items: center;
        justify-content: center;
        gap: var(--spacing-md);
        padding: var(--spacing-xl);
        text-align: center;
    }

    .pull-title {
        max-width: 100%;
        margin: 0;
        font-size: var(--font-size-md); /* allowed-typography: viewer window: no surface default */
        overflow-wrap: anywhere;
    }

    .pull-bar {
        display: flex;
        width: min(320px, 80%);
    }

    .pull-bytes {
        margin: 0;
        font-variant-numeric: tabular-nums;
    }

    .pull-cloud-detail {
        max-width: 100%;
        margin: 0;
        color: var(--color-text-secondary);
    }
</style>
