<script lang="ts">
    import { onMount, onDestroy } from 'svelte'
    import SettingRow from '../components/SettingRow.svelte'
    import SettingSelect from '../components/SettingSelect.svelte'
    import SettingSwitch from '../components/SettingSwitch.svelte'
    import { pushConfigToBackend } from '../ai-config'
    import Button from '#lib/ui/Button.svelte'
    import DeleteAiModelDialog from './DeleteAiModelDialog.svelte'
    import SectionCard from '#lib/ui/SectionCard.svelte'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import { getSetting, onSpecificSettingChange } from '#lib/settings/index.js'
    import { getAiRuntimeStatus,
    stopAiServer,
    startAiServer,
    startAiDownload,
    cancelAiDownload,
    uninstallAi,
    getSystemMemoryInfo,
    onAiServerReady,
    onAiServerDown,
    onAiExtracting,
    onAiDownloadProgress,
    onAiVerifying,
    onAiInstalling,
    onAiInstallComplete,
    onAiStarting,
    type AiRuntimeStatus,
    type AiDownloadProgress,
    type SystemMemoryInfo } from '#lib/tauri-commands/index.js'
    import { computeGaugeSegments } from './ram-gauge-utils'
    import { serverRowView } from './local-server-row'
    import { getAppLogger } from '#lib/logging/logger.js'
    import { localAiErrorLogLevel, toLocalAiError } from '#lib/ai/local-ai-error.js'
    import { colorizeSize } from '#lib/file-explorer/selection/selection-info-utils.js'
    import { t, tString } from '#lib/intl/messages.svelte.js'
    import { formatByteSize, formatByteSizeTiered } from '#lib/units/index.js'

    interface Props {
        searchQuery: string
        shouldShow: (id: string) => boolean
        status: AiRuntimeStatus | null
    }

    const { searchQuery, shouldShow, status: initialStatus }: Props = $props()

    const logger = getAppLogger('ai-settings-local')

    // Dynamic state from backend
    let status = $state<AiRuntimeStatus | null>(initialStatus)
    // The backend sends the model size as bytes; it's worded here so it follows the UI language and the
    // binary/SI setting like every other size.
    const modelSizeText = $derived(status ? formatByteSize(status.modelSizeBytes) : null)
    const downloadSizeText = $derived(status ? formatByteSize(status.downloadSizeBytes) : null)
    let showDeleteConfirm = $state(false)
    let isDeleting = $state(false)
    let downloadProgress = $state<AiDownloadProgress | null>(null)
    let isRestarting = $state(false)

    // Multi-step install tracking
    type InstallStep = 'extracting' | 'downloading' | 'verifying' | 'starting' | null
    let installStep = $state<InstallStep>(null)
    let downloadCancelledByUser = $state(false)

    // Track context size for memory estimate
    let pendingContextSize = $state(Number(getSetting('ai.localContextSize')))

    // The context size the server is actually running with (set from backend status on mount,
    // updated after successful Apply)
    let activeContextSize = $state(Number(getSetting('ai.localContextSize')))

    // System memory info for the RAM gauge
    let systemMemory = $state<SystemMemoryInfo | null>(null)
    let memoryPollInterval: ReturnType<typeof setInterval> | null = null

    // Event listeners cleanup
    const unlistenFns: Array<() => void> = []

    onMount(async () => {
        // If server is running, activeContextSize is what the server started with.
        // The backend doesn't expose the running context size directly, so we use the
        // current setting as the best approximation on mount.
        if (status?.serverRunning) {
            activeContextSize = pendingContextSize
        }

        // Subscribe to context size changes. A loaded model needs the Apply restart; one that
        // isn't loaded takes the new size on its next load, so it goes to the backend right away.
        const unsubCtx = onSpecificSettingChange('ai.localContextSize', (newValue) => {
            pendingContextSize = Number(newValue)
            if (!modelLoaded) {
                activeContextSize = pendingContextSize
                void pushConfigToBackend()
            }
        })
        unlistenFns.push(unsubCtx)

        // Listen for backend events
        const unlistenReady = await onAiServerReady(() => {
            isRestarting = false
            activeContextSize = pendingContextSize
            void refreshStatus()
        })
        unlistenFns.push(unlistenReady)

        const unlistenExtracting = await onAiExtracting(() => {
            installStep = 'extracting'
        })
        unlistenFns.push(unlistenExtracting)

        const unlistenProgress = await onAiDownloadProgress((payload) => {
            downloadProgress = payload
            if (installStep !== 'downloading') {
                installStep = 'downloading'
            }
        })
        unlistenFns.push(unlistenProgress)

        const unlistenVerifying = await onAiVerifying(() => {
            installStep = 'verifying'
        })
        unlistenFns.push(unlistenVerifying)

        const unlistenInstalling = await onAiInstalling(() => {
            installStep = 'starting'
        })
        unlistenFns.push(unlistenInstalling)

        const unlistenInstallComplete = await onAiInstallComplete(() => {
            installStep = null
            downloadProgress = null
            void refreshStatus()
        })
        unlistenFns.push(unlistenInstallComplete)

        const unlistenStarting = await onAiStarting(() => {
            void refreshStatus()
        })
        unlistenFns.push(unlistenStarting)

        // An idle unload, a Stop, or a start that didn't work.
        const unlistenDown = await onAiServerDown(() => {
            void refreshStatus()
        })
        unlistenFns.push(unlistenDown)

        // Poll system memory every 5 seconds. The status rides along, for the "unloads in" countdown;
        // every state change also arrives as an event above.
        await pollSystemMemory()
        memoryPollInterval = setInterval(() => {
            void pollSystemMemory()
            if (serverState === 'running') void refreshStatus()
        }, 5000)
    })

    onDestroy(() => {
        for (const fn of unlistenFns) {
            fn()
        }
        if (memoryPollInterval) {
            clearInterval(memoryPollInterval)
        }
    })

    async function pollSystemMemory(): Promise<void> {
        try {
            systemMemory = await getSystemMemoryInfo()
        } catch (e) {
            logger.error("Couldn't get system memory info: {error}", { error: e })
        }
    }

    async function refreshStatus(): Promise<void> {
        try {
            status = await getAiRuntimeStatus()
        } catch (e) {
            logger.error("Couldn't refresh AI status: {error}", { error: e })
        }
    }

    /**
     * Logs a `start_ai_server` / `start_ai_download` rejection at its level: the organization's
     * refusal and a cancel at info (an error log can send an automatic report), the rest at error.
     */
    function logLocalAiError(message: string, rejection: unknown): void {
        const error = toLocalAiError(rejection)
        logger[localAiErrorLogLevel(error)](message, { error })
    }

    async function performContextRestart(): Promise<void> {
        isRestarting = true
        try {
            await stopAiServer()
            const ctxSize = Number(getSetting('ai.localContextSize'))
            await startAiServer(ctxSize)
        } catch (e) {
            logLocalAiError("Couldn't restart AI server: {error}", e)
        }
        // From here the backend's own state tells the story ("Loading the model…", then running or
        // couldn't start), so a load that doesn't work never leaves "Restarting…" behind.
        isRestarting = false
        await refreshStatus()
    }

    async function handleApplyContextSize(): Promise<void> {
        await performContextRestart()
    }

    async function handleStartServer(): Promise<void> {
        try {
            const ctxSize = Number(getSetting('ai.localContextSize'))
            await startAiServer(ctxSize)
            activeContextSize = ctxSize
            await refreshStatus()
        } catch (e) {
            logLocalAiError("Couldn't start AI server: {error}", e)
        }
    }

    async function handleStopServer(): Promise<void> {
        try {
            await stopAiServer()
            await refreshStatus()
        } catch (e) {
            logger.error("Couldn't stop AI server: {error}", { error: e })
        }
    }

    async function handleDownloadModel(): Promise<void> {
        downloadCancelledByUser = false
        installStep = 'extracting'
        downloadProgress = { bytesDownloaded: 0, totalBytes: 0, speed: 0, etaSeconds: 0 }
        try {
            await startAiDownload()
        } catch (e) {
            // eslint-disable-next-line @typescript-eslint/no-unnecessary-condition -- set by handleCancelDownload() during the await
            if (downloadCancelledByUser) {
                logger.info('AI download cancelled by user')
            } else {
                // A cancel from a policy change, or the organization's refusal, logs at info too.
                logLocalAiError("Couldn't start AI download: {error}", e)
            }
            downloadProgress = null
            installStep = null
        }
        await refreshStatus()
    }

    async function handleCancelDownload(): Promise<void> {
        downloadCancelledByUser = true
        try {
            await cancelAiDownload()
        } catch (e) {
            logger.error("Couldn't cancel AI download: {error}", { error: e })
        }
        installStep = null
        downloadProgress = null
        await refreshStatus()
    }

    async function handleDeleteModel(): Promise<void> {
        isDeleting = true
        try {
            await uninstallAi()
        } catch (e) {
            logger.error("Couldn't delete AI model: {error}", { error: e })
        }
        isDeleting = false
        showDeleteConfirm = false
        await refreshStatus()
    }

    // Derived state. The backend decides the Server row's state (`ai/on_demand.rs`).
    const modelInstalled = $derived(status?.modelInstalled ?? false)
    const serverState = $derived(status?.serverState ?? 'stopped')
    const serverRunning = $derived(serverState === 'running')
    const serverStarting = $derived(serverState === 'loading')
    // In memory right now (or on its way), which is what the RAM gauge counts.
    const modelLoaded = $derived(serverRunning || serverStarting)

    // Memory estimate
    const kvBytesPerToken = $derived(status?.kvBytesPerToken ?? 106496)
    const baseOverheadBytes = $derived(status?.baseOverheadBytes ?? 3500000000)

    // Current AI memory (what the server is actually using now)
    const currentAiMemoryBytes = $derived(modelLoaded ? kvBytesPerToken * activeContextSize + baseOverheadBytes : 0)

    // Projected AI memory (what the pending context size would use once loaded)
    const projectedAiMemoryBytes = $derived(kvBytesPerToken * pendingContextSize + baseOverheadBytes)
    const projectedMemoryFormatted = $derived(formatMemoryEstimate(projectedAiMemoryBytes))

    // Whether the Apply button should be visible
    const showApplyButton = $derived(pendingContextSize !== activeContextSize && serverRunning && !isRestarting)

    // RAM gauge segments (percentages of total RAM)
    // While the model isn't loaded, its whole size shows as the faded "would add" segment.
    const gaugeSegments = $derived(
        systemMemory ? computeGaugeSegments(systemMemory, currentAiMemoryBytes, projectedAiMemoryBytes) : null,
    )

    // Warning state based on projected usage (what loading the model at the pending size costs)
    const warningLevel = $derived.by((): 'none' | 'caution' | 'danger' => {
        if (!gaugeSegments) return 'none'
        if (gaugeSegments.totalProjectedUsageRatio > 0.9) return 'danger'
        if (gaugeSegments.totalProjectedUsageRatio > 0.7) return 'caution'
        return 'none'
    })

    const warningTooltip = $derived.by(() => {
        if (warningLevel === 'danger') return tString('ai.local.warningDanger')
        if (warningLevel === 'caution') return tString('ai.local.warningCaution')
        return ''
    })

    // The Server row: copy and its one button, from the backend's state (`local-server-row.ts`).
    const serverRow = $derived(
        serverRowView({
            state: serverState,
            unloadsInSecs: status?.unloadsInSecs ?? null,
            pid: status?.pid ?? null,
            port: status?.port ?? null,
            isRestarting,
        }),
    )

    const startLabelKey = {
        load: 'ai.local.loadNow',
        retry: 'ai.local.tryAgain',
        start: 'ai.local.startServer',
    } as const

    // Download progress
    const downloadPercent = $derived(
        downloadProgress && downloadProgress.totalBytes > 0
            ? Math.round((downloadProgress.bytesDownloaded / downloadProgress.totalBytes) * 100)
            : 0,
    )
    const downloadProgressText = $derived.by(() => {
        if (!downloadProgress) return ''
        if (downloadProgress.totalBytes === 0) return tString('ai.local.startingDownload')
        const downloaded = colorizeSize(formatByteSizeTiered(downloadProgress.bytesDownloaded))
        const total = colorizeSize(formatByteSizeTiered(downloadProgress.totalBytes))
        const speed = colorizeSize(formatByteSizeTiered(downloadProgress.speed))
        const eta = formatEta(downloadProgress.etaSeconds)
        const parts = [`${String(downloadPercent)}%`, `${downloaded} / ${total}`, `${speed}/s`]
        if (eta) parts.push(eta)
        return parts.join(' \u00b7 ')
    })

    // Install step display
    const installStepLabel = $derived.by(() => {
        switch (installStep) {
            case 'extracting':
                return tString('ai.local.installStepExtracting')
            case 'downloading':
                return tString('ai.local.installStepDownloading')
            case 'verifying':
                return tString('ai.local.installStepVerifying')
            case 'starting':
                return tString('ai.local.installStepStarting')
            default:
                return ''
        }
    })

    // Whether actions should be disabled (during starting/restarting). Stop stays usable while
    // loading: everything cancelable.
    const actionsDisabled = $derived(serverStarting || isRestarting)

    function formatEta(seconds: number): string {
        if (seconds <= 0) return ''
        if (seconds < 60) return tString('ai.local.etaSeconds', { value: String(Math.ceil(seconds)) })
        if (seconds < 3600) return tString('ai.local.etaMinutes', { value: String(Math.ceil(seconds / 60)) })
        return tString('ai.local.etaHours', { value: String(Math.round(seconds / 3600)) })
    }

    /** RAM readouts pin the unit to GB so the gauge's segments stay comparable;
     *  the base still follows the user's binary/SI setting. */
    function formatMemoryGb(bytes: number): string {
        return formatByteSize(bytes, 'GB')
    }

    /** The projected-usage line reads as an estimate, hence the tilde. */
    function formatMemoryEstimate(bytes: number): string {
        return `~${formatMemoryGb(bytes)}`
    }
</script>

<!-- Status card -->
<div class="status-card">
    {#if installStep !== null}
        <div class="install-step-label type-caption">{installStepLabel}</div>
        {#if installStep === 'downloading'}
            <div class="progress-bar-container">
                <div class="progress-bar-fill" style="width: {String(downloadPercent)}%"></div>
            </div>
            <!-- eslint-disable-next-line svelte/no-at-html-tags -- Markup built from formatByteSize + tier classes; no user input. -->
            <span class="progress-text type-small-note">{@html downloadProgressText}</span>
        {/if}
    {:else if modelInstalled}
        <div class="status-row">
            <span class="status-label type-caption">{tString('ai.local.modelLabel')}</span>
            <span class="status-value"
                >{status?.modelName ?? tString('ai.local.modelUnknown')} ({modelSizeText ??
                    tString('ai.local.modelSizeUnknown')})</span
            >
        </div>
        <div class="status-row">
            <span class="status-label type-caption">{tString('ai.local.serverLabel')}</span>
            <span
                class="status-value"
                class:status-running={serverRunning && !isRestarting}
                class:status-stopped={!modelLoaded && !isRestarting}
            >
                {serverRow.text} {#if serverRow.detail}<span class="status-detail">&middot; {serverRow.detail}</span>{/if}
            </span>
        </div>
    {:else if status && downloadSizeText}
        <!-- Waits for the status: the model's name and size come from the backend, never a guessed default. -->
        <p class="not-installed-text type-caption">
            {t('ai.local.notInstalled', { modelName: status.modelName, modelSize: downloadSizeText })}
        </p>
    {/if}
</div>

<!-- Context window (only when installed). Card-framed to match the rest of
     Settings; the status card, RAM gauge actions, and modal below stay outside
     a card (already visually distinct full-bleed blocks). -->
{#if modelInstalled && (shouldShow('ai.localContextSize') || shouldShow('ai.localUnloadWhenIdle'))}
    <SectionCard>
        {#if shouldShow('ai.localUnloadWhenIdle')}
            <SettingRow
                id="ai.localUnloadWhenIdle"
                label={tString('settings.ai.localUnloadWhenIdle.label')}
                description={tString('settings.ai.localUnloadWhenIdle.description')}
                {searchQuery}
            >
                <SettingSwitch id="ai.localUnloadWhenIdle" />
            </SettingRow>
        {/if}
        {#if shouldShow('ai.localContextSize')}
        <SettingRow
            id="ai.localContextSize"
            label={tString('settings.ai.localContextSize.label')}
            description={tString('settings.ai.localContextSize.description')}
            {searchQuery}
        >
            <div class="context-size-controls">
                <SettingSelect id="ai.localContextSize" />
                {#if showApplyButton}
                    <div class="apply-wrapper">
                        {#if warningLevel === 'caution'}
                            <span
                                class="warning-icon warning-caution"
                                use:tooltip={warningTooltip}
                                aria-label={tString('ai.local.memoryWarningAria')}
                            >
                                &#x26A0;
                            </span>
                        {:else if warningLevel === 'danger'}
                            <span
                                class="warning-icon warning-danger"
                                use:tooltip={warningTooltip}
                                aria-label={tString('ai.local.memoryWarningAria')}
                            >
                                &#x26A0;
                            </span>
                        {/if}
                        <Button
                            variant="primary"
                            size="mini"
                            disabled={actionsDisabled}
                            onclick={() => void handleApplyContextSize()}
                        >
                            {tString('ai.local.applyContextSize')}
                        </Button>
                    </div>
                {/if}
            </div>
        </SettingRow>
        {/if}

        <!-- RAM gauge -->
        {#if systemMemory && systemMemory.totalBytes > 0 && gaugeSegments}
            <div class="ram-gauge-container" aria-label={tString('ai.local.ramGaugeAria')}>
                <div class="ram-gauge-bar">
                    <div class="ram-segment ram-system" style="width: {gaugeSegments.systemPercent.toFixed(2)}%"></div>
                    <div
                        class="ram-segment ram-other-apps"
                        style="width: {gaugeSegments.otherAppsPercent.toFixed(2)}%"
                    ></div>
                    <div
                        class="ram-segment ram-current-ai"
                        style="width: {gaugeSegments.retainedAiPercent.toFixed(2)}%"
                    ></div>
                    {#if gaugeSegments.addedPercent > 0}
                        <div
                            class="ram-segment ram-projected"
                            style="width: {gaugeSegments.addedPercent.toFixed(2)}%"
                        ></div>
                    {/if}
                    {#if gaugeSegments.freedPercent > 0}
                        <div
                            class="ram-segment ram-freed"
                            style="width: {gaugeSegments.freedPercent.toFixed(2)}%"
                        ></div>
                    {/if}
                </div>
                <div class="ram-legend">
                    <span class="ram-legend-item type-fine-print"
                        ><span class="ram-legend-swatch ram-system"></span>{t('ai.local.ramLegendSystem', {
                            size: formatMemoryGb(gaugeSegments.systemBytes),
                        })}</span
                    >
                    <span class="ram-legend-item type-fine-print"
                        ><span class="ram-legend-swatch ram-other-apps"></span>{t('ai.local.ramLegendApps', {
                            size: formatMemoryGb(gaugeSegments.otherAppsBytes),
                        })}</span
                    >
                    {#if modelLoaded}
                        <span class="ram-legend-item type-fine-print"
                            ><span class="ram-legend-swatch ram-current-ai"></span>{t('ai.local.ramLegendCmdrAi', {
                                size: projectedMemoryFormatted,
                            })}</span
                        >
                    {:else}
                        <!-- Not in memory: the faded segment is what it takes once it loads. -->
                        <span class="ram-legend-item type-fine-print"
                            ><span class="ram-legend-swatch ram-projected"></span>{t(
                                'ai.local.ramLegendCmdrAiWhenLoaded',
                                { size: projectedMemoryFormatted },
                            )}</span
                        >
                    {/if}
                    {#if modelLoaded && gaugeSegments.addedPercent > 0}
                        <span class="ram-legend-item type-fine-print"
                            ><span class="ram-legend-swatch ram-projected"></span>{tString(
                                'ai.local.ramLegendProjected',
                            )}</span
                        >
                    {/if}
                    {#if gaugeSegments.freedPercent > 0}
                        <span class="ram-legend-item type-fine-print"
                            ><span class="ram-legend-swatch ram-freed"></span>{tString('ai.local.ramLegendFreed')}</span
                        >
                    {/if}
                    <span class="ram-legend-item type-fine-print"
                        ><span class="ram-legend-swatch ram-free-space"></span>{t('ai.local.ramLegendFree', {
                            size: formatMemoryGb(gaugeSegments.freeBytes),
                        })}</span
                    >
                </div>
            </div>
        {/if}
    </SectionCard>
{/if}

<!-- Actions. No row while verifying or starting (can't cancel after the download completes): an
     empty one would still take its gap. -->
{#if installStep !== 'verifying' && installStep !== 'starting'}
    <div class="actions">
        {#if installStep !== null}
            <Button variant="secondary" onclick={() => void handleCancelDownload()}>{tString('ai.local.cancel')}</Button>
        {:else if modelInstalled}
            <!-- One Stop model: Stop keeps it off (no request loads it) until Start. ai/DETAILS.md. -->
            {#if serverRow.action === 'stop'}
                <Button variant="secondary" disabled={isRestarting} onclick={() => void handleStopServer()}
                    >{tString('ai.local.stopServer')}</Button
                >
            {:else if serverRow.action !== null}
                <Button variant="secondary" disabled={actionsDisabled} onclick={() => void handleStartServer()}
                    >{tString(startLabelKey[serverRow.action])}</Button
                >
            {/if}
            <Button variant="danger" disabled={actionsDisabled} onclick={() => (showDeleteConfirm = true)}
                >{tString('ai.local.deleteModel')}</Button
            >
        {:else}
            <Button variant="secondary" onclick={() => void handleDownloadModel()}
                >{tString('ai.local.downloadModel')}</Button
            >
        {/if}
    </div>
{/if}

<!-- Delete model confirmation dialog -->
{#if showDeleteConfirm && modelSizeText}
    <DeleteAiModelDialog
        modelSizeFormatted={modelSizeText}
        {isDeleting}
        onConfirm={() => void handleDeleteModel()}
        onCancel={() => (showDeleteConfirm = false)}
    />
{/if}

<style>
    /* Status card */
    .status-card {
        background: var(--color-bg-tertiary);
        border-radius: var(--radius-lg);
        padding: var(--spacing-xs) var(--spacing-lg);
        margin-bottom: var(--spacing-xl);
    }

    .status-row {
        display: flex;
        justify-content: space-between;
        align-items: center;
        gap: var(--spacing-xl);
        padding: var(--spacing-sm) 0;
    }

    .status-row:not(:last-child) {
        border-bottom: 1px solid var(--color-border-subtle);
    }

    .status-label {
        flex-shrink: 0;
    }

    .status-value {
        font-size: var(--font-size-sm); /* allowed-typography: 12px medium primary; small-heading is semibold, so no named style fits */
        font-weight: var(--font-weight-medium); /* allowed-typography: 12px medium primary; small-heading is semibold, so no named style fits */
        text-align: right;
    }

    .status-detail {
        color: var(--color-text-secondary);
        font-weight: var(--font-weight-regular);
    }

    .status-running {
        color: var(--color-allow);
    }

    .status-stopped {
        color: var(--color-text-tertiary);
    }

    .not-installed-text {
        margin: var(--spacing-xs) 0;
    }

    /* Install step */
    .install-step-label {
        padding: var(--spacing-sm) 0 var(--spacing-xs);
    }

    /* Progress bar */
    .progress-bar-container {
        width: 100%;
        height: 4px;
        background: var(--color-bg-tertiary);
        border-radius: var(--radius-xs);
        overflow: hidden;
        margin: var(--spacing-xs) 0;
    }

    .progress-bar-fill {
        height: 100%;
        background: var(--color-accent);
        border-radius: var(--radius-xs);
        transition: width var(--transition-slow);
    }

    .progress-text {
        font-variant-numeric: tabular-nums;
    }

    /* Context size controls with Apply button */
    .context-size-controls {
        display: flex;
        align-items: center;
        gap: var(--spacing-sm);
    }

    .apply-wrapper {
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
    }

    .warning-icon {
        line-height: var(--font-line-height-flat);
        cursor: default;
    }

    .warning-caution {
        color: var(--color-warning);
    }

    .warning-danger {
        color: var(--color-error);
    }

    /* RAM gauge */
    .ram-gauge-container {
        margin: var(--spacing-xs) 0 0;
    }

    .ram-gauge-bar {
        display: flex;
        width: 100%;
        height: 5px;
        border-radius: var(--radius-sm);
        overflow: hidden;
        background: var(--color-bg-secondary);
    }

    .ram-segment {
        height: 100%;
        flex-shrink: 0;
        min-width: 0;
    }

    .ram-system {
        background: var(--color-border);
    }

    .ram-other-apps {
        background: var(--color-text-tertiary);
    }

    .ram-current-ai {
        background: var(--color-accent);
    }

    .ram-projected {
        background: var(--color-accent);
        opacity: 0.5;
    }

    .ram-freed {
        background: var(--color-allow);
        opacity: 0.5;
    }

    .ram-legend {
        display: flex;
        flex-wrap: wrap;
        gap: var(--spacing-sm) var(--spacing-md);
        margin-top: var(--spacing-xs);
    }

    .ram-legend-item {
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
    }

    .ram-legend-swatch {
        display: inline-block;
        width: 8px;
        height: 8px;
        border-radius: var(--radius-xs);
    }

    .ram-free-space {
        background: var(--color-bg-secondary);
        border: 1px solid var(--color-border-subtle);
    }

    /* Actions */
    .actions {
        display: flex;
        gap: var(--spacing-md);
        margin-bottom: var(--spacing-xl);
    }

    /* Neither block is a `SectionCard`, but both sit between some: they keep its gap
       (`--spacing-xl`), and drop it at the page's end as it does. */
    .status-card:last-child,
    .actions:last-child {
        margin-bottom: 0;
    }
</style>
