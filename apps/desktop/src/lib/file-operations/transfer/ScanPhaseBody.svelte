<script lang="ts">
    import Size from '#lib/ui/Size.svelte'
    import Spinner from '#lib/ui/Spinner.svelte'
    import ScanRateLine from '../ScanRateLine.svelte'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import { formatNumber } from '#lib/file-explorer/selection/selection-info-utils.js'
    import { useShortenMiddle } from '#lib/utils/shorten-middle-action.js'
    import { t, tString } from '#lib/intl/messages.svelte.js'
    import { type TransferWaitLine, waitingForVolumeKey } from './transfer-stall'

    interface Props {
        /** `comfortable` is the progress dialog's centred block; `compact` is
         *  the queue row's single line. Two densities, one layout — the same
         *  split `TransferProgressReadout` makes, and for the same reason: a
         *  scanning operation must look the same wherever it's watched. Compact
         *  drops the "From:" line and the current dir/file boxes, which the row
         *  already says or has no height for. */
        density?: 'comfortable' | 'compact'
        sourceFolderPath: string
        scanFilesFound: number
        scanDirsFound: number
        scanBytesFound: number
        scanFilesPerSec: number | null
        scanBytesPerSec: number | null
        scanCurrentDir: string | null
        currentFile: string | null
        /** The walk is parked on a pause. The spinner is a claim that it's
         *  moving, so it goes away; the tallies stay, because they're what it
         *  found before it stopped. */
        paused?: boolean
        /** The same wait line the progress readout shows (`waitLineFor`). Only
         *  a volume that went away has anything to say during a scan: an
         *  operation can wait for one before its first step (a Retry while the
         *  NAS is still down), and that wait happens while it still counts. */
        waitLine?: TransferWaitLine | null
        /** How many files the walk will find, when that's KNOWN (`scanFileTotal`):
         *  the bar and the time left show only then, ❌ never against a guess. */
        fileTotal?: number | null
        /** The walk counts ITEMS and no bytes (a Change attributes run: every file and folder it
         *  will change). The tally then says one number, "12 items", ❌ never "0 B / 12 files / 3
         *  folders", where the folders would count twice. */
        countsItems?: boolean
        /** "Checking the files: 120,000 of 600,000" (`checkingFilesText`). The row says it in
         *  place of its tallies; the dialog says it in its banner, above this. */
        checking?: string | null
    }

    const {
        density = 'comfortable',
        sourceFolderPath,
        scanFilesFound,
        scanDirsFound,
        scanBytesFound,
        scanFilesPerSec,
        scanBytesPerSec,
        scanCurrentDir,
        currentFile,
        paused = false,
        waitLine = null,
        fileTotal = null,
        countsItems = false,
        checking = null,
    }: Props = $props()

    const isCompact = $derived(density === 'compact')


    /** The volume the operation waits on to come back, when it does. The
     *  spinner goes with it, like a pause's: nothing is being counted. */
    const reconnectingTo = $derived(waitLine?.kind === 'reconnecting' ? waitLine : null)
</script>

<!-- Source path -->
{#if !isCompact}
    <div class="source-path type-hint">
        <span class="source-path-label">{tString('fileOperations.scanPhase.fromLabel')}</span>
        <span class="source-path-value" use:useShortenMiddle={{ text: sourceFolderPath, preferBreakAt: '/' }}></span>
    </div>
{/if}

<!-- Running tallies -->
<div class="scan-wait-stats type-small" class:compact={isCompact}>
    {#if isCompact && checking !== null}
        <span class="scan-checking">{checking}</span>
    {:else if countsItems}
        <div class="scan-stat">
            <span class="scan-value">{formatNumber(scanFilesFound)}</span>
            <span class="scan-label">{t('fileOperations.scanPhase.scanItem', { count: scanFilesFound })}</span>
        </div>
    {:else}
    <div class="scan-stat">
        <span class="scan-value"><Size bytes={scanBytesFound} /></span>
    </div>
    <span class="scan-divider">/</span>
    <div class="scan-stat">
        <span class="scan-value">{formatNumber(scanFilesFound)}</span>
        <span class="scan-label">{t('fileOperations.scanPhase.scanFile', { count: scanFilesFound })}</span>
    </div>
    <span class="scan-divider">/</span>
    <div class="scan-stat">
        <span class="scan-value">{formatNumber(scanDirsFound)}</span>
        <span class="scan-label">{t('fileOperations.scanPhase.scanDir', { count: scanDirsFound })}</span>
    </div>
    {/if}
    {#if !paused && reconnectingTo === null}
        <span
            class="scan-status"
            role="img"
            aria-label={tString('fileOperations.shared.scanningTooltip')}
            use:tooltip={{ text: tString('fileOperations.shared.scanningTooltip') }}
        >
            <Spinner size="sm" />
        </span>
    {/if}
</div>

{#if reconnectingTo !== null}
    <div class="scan-waiting type-small-note" role="status">
        {tString(waitingForVolumeKey(reconnectingTo.openByHand), { volume: reconnectingTo.volumeName })}
    </div>
{/if}

<ScanRateLine
    filesFound={scanFilesFound}
    filesPerSecond={scanFilesPerSec}
    bytesPerSecond={scanBytesPerSec}
    {fileTotal}
    moving={!paused && reconnectingTo === null}
    compact={isCompact}
/>

<!-- Current directory + filename -->
{#if scanCurrentDir && !isCompact}
    <div class="scan-current-dir type-fine-print" use:useShortenMiddle={{ text: scanCurrentDir, preferBreakAt: '/' }}></div>
{/if}
{#if currentFile && !isCompact}
    <div class="current-file type-hint" use:useShortenMiddle={{ text: currentFile, preferBreakAt: '/' }}></div>
{/if}

<style>
    .source-path {
        display: flex;
        align-items: baseline;
        justify-content: center;
        gap: var(--spacing-xs);
        overflow: hidden;
    }

    .source-path-label {
        flex-shrink: 0;
    }

    .source-path-value {
        flex: 1;
        min-width: 0;
        overflow: hidden;
        white-space: nowrap;
    }

    .scan-wait-stats {
        display: flex;
        align-items: center;
        justify-content: center;
        gap: var(--spacing-sm);
    }

    /* The row has one line to spend, so the tallies sit left of the spinner
       rather than centred under a heading that isn't there. */
    .scan-wait-stats.compact {
        justify-content: flex-start;
        gap: var(--spacing-xs);
        font-size: var(--font-size-xs); /* allowed-typography: compact tally line, xs primary: no named style */
    }

    .scan-status {
        display: inline-flex;
        align-items: center;
    }

    /* Says what the count is waiting on; the readout's stalled line uses the
       same, slightly stronger, tone. */
    .scan-waiting {
        text-align: center;
    }

    .scan-current-dir {
        padding: var(--spacing-xs) var(--spacing-md);
        overflow: hidden;
        white-space: nowrap;
        background: var(--color-bg-tertiary);
        border-radius: var(--radius-sm);
    }

    .scan-stat {
        display: flex;
        align-items: baseline;
        gap: var(--spacing-xs);
    }

    .scan-value {
        font-variant-numeric: tabular-nums;
        font-weight: var(--font-weight-medium);
    }

    .scan-checking {
        font-variant-numeric: tabular-nums;
    }

    .scan-label {
        color: var(--color-text-tertiary);
    }

    .scan-divider {
        color: var(--color-text-tertiary);
    }

    /* Current file styles - shared with parent but scoped here for the snippet portion */
    .current-file {
        padding: var(--spacing-sm) var(--spacing-xl);
        overflow: hidden;
        white-space: nowrap;
        background: var(--color-bg-tertiary);
        margin: 0 var(--spacing-lg);
        border-radius: var(--radius-sm);
    }
</style>
