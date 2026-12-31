<script lang="ts">
    import { onMount } from 'svelte'
    import type { WriteOperationError, TransferOperationType, FriendlyError } from '#lib/file-explorer/types.js'
    import type { ProgressAtStop } from '#lib/tauri-commands/index.js'
    import { getUserFriendlyMessage, getTechnicalDetails } from './transfer-error-messages'
    import { titleForReport } from './report-title'
    import StoppedTally from '../partly-done/StoppedTally.svelte'
    import { hasRest, tallyLines } from '../partly-done/partly-done-wording'
    import { createStayedRetry } from '../partly-done/stayed-retry.svelte'
    import { showStartedRetry } from '../partly-done/started-retries'
    import { canStartAgain, keptList, keptTally, keptWithoutRetry, type StoppedOperation } from '../partly-done/stopped-operation'
    import { getErrorDisplayMeta, finishesBothPlaces, isCuredOutside, isMissingRight, offersRetry } from './transfer-error-display-meta'
    import { connectingMayHelp, isSwitchedOff } from './share-link-error-messages'
    import FallbackErrorContent from './FallbackErrorContent.svelte'
    import { leftRestOfCut } from './cut-rest.svelte'
    import { getForegroundFailureId } from '../foreground-operation.svelte'
    import AskFinderOffer from '../delete/AskFinderOffer.svelte'
    import { offersAskFinder } from '../delete/ask-finder'
    import ModalDialog from '#lib/ui/ModalDialog.svelte'
    import Button from '#lib/ui/Button.svelte'
    import Icon from '#lib/ui/Icon.svelte'
    import TextArea from '#lib/ui/TextArea.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { showInFileManagerOrExplain } from '#lib/file-explorer/file-manager-reveal.js'
    import ReportOffer from '#lib/error-reporter/ReportOffer.svelte'
    import { operationFailureKinds, type ReportIncident } from '#lib/error-reporter/report-incident.js'
    import { answerDecisionKey, DECISION_KEYS_ARM_MS, ERROR_KEYS, type DecisionChoice } from '../decision-keys'

    interface Props {
        operationType: TransferOperationType
        error: WriteOperationError
        /** How far the operation got when it stopped, from the `write-error`
         *  event. The copy for a drive that left says so; every other variant
         *  ignores it. */
        progressAtStop?: ProgressAtStop | null
        onClose: () => void
        onRetry?: () => void
        /** The stopped operation, for its numbers, the files behind them, and "Copy the rest". `null` for
         *  one that never started. */
        stopped?: StoppedOperation | null
        /** Starts the same copy again with the free-space check skipped. Offered
         *  only for a copy refused for space, whose figure is an upper bound. */
        onCopyAnyway?: () => void
        /** Trashes the items a cloud drive refused through Finder. Offered only for a
         *  refusal that names such items (`../delete/ask-finder.ts`). */
        onAskFinder?: () => void
        /** Starts the same operation again, knowing that folders here may be links to other
         *  folders. Offered only where nobody can tell, ❌ never where the person's own switch is
         *  why (`folders_may_be_links`). */
        onGoOnAnyway?: () => void
        /** Turns the share's direct connection on, connects, and asks the same question again. */
        onConnectDirectly?: () => void
    }

    const { operationType, error, progressAtStop = null, onClose, onRetry, stopped = null, onCopyAnyway, onAskFinder, onGoOnAnyway, onConnectDirectly }: Props = $props()

    /** "Ask Finder to delete": prominent, in the body, under what the OS said (cmdr-reports#164). */
    const showAskFinder = $derived(
        onAskFinder !== undefined && error.type === 'trash_refused' && offersAskFinder(error.finderMayTrash),
    )


    let showDetails = $state(false)

    /** Title, explanation, and suggestion all come from the typed error. */
    const titleText = $derived(getUserFriendlyMessage(error, operationType, progressAtStop).title)

    /** Category (tint + icon) and Retry visibility derive from the typed error. */
    const displayMeta = $derived(getErrorDisplayMeta(error))
    const category = $derived<FriendlyError['category']>(displayMeta.category)

    const numbers = $derived(progressAtStop?.tally ?? keptTally(stopped?.operationId ?? null))
    const names = $derived({ source: stopped?.sourceName ?? '', destination: stopped?.destinationName ?? '' })
    const gotAnywhere = $derived(stopped !== null && tallyLines(numbers, operationType === 'move', names) !== null)
    /** The kept row's own Retry: ❗ unlike a start from here, it never replaces what the stopped job moved. */
    const rest = createStayedRetry({
        operationId: () => stopped?.operationId ?? null,
        operationType: () => operationType,
        onStarted: (operationId) => {
            const { sourcePath = null, destinationPath = null } = stopped ?? {}
            const names = { source: stopped?.sourceName, destination: stopped?.destinationName }
            const type = operationType
            const extracts = stopped?.extracts
            // ❗ Close first: Show refuses while a dialog is up. And read every prop before it: they're gone
            // the moment the dialog closes.
            onClose()
            showStartedRetry({ operationId, operationType: type, sourcePath, destinationPath, names, reverses: null, zipEdit: null, extracts })
        },
    })
    /** "Copy the rest" covers the files it never got to, which "Retry" wouldn't suggest. Not where the
     *  queue's row says it can't start again, or is starting it for the queue window right now. */
    const takesTheRest = $derived(rest.starting || !keptWithoutRetry(stopped?.operationId ?? null))

    /** After a missing right, once the queue's row is here: ❗ its word on an agent's job, or a drive that came back
     *  as another, is the backend's. */
    const offersOnceAllowed = $derived(
        isMissingRight(error) &&
            // Its second start does the whole again, in a folder of its own.
            stopped?.extracts !== true &&
            hasRest(numbers, operationType === 'move') &&
            (rest.starting || canStartAgain(stopped?.operationId ?? null)),
    )

    /** Retry button visibility: the rule a failed queue row shares (`offersRetry`). ❗ Once the job had got
     *  anywhere it's the rest or nothing: `onRetry` starts the whole again, without knowing what was moved. */
    const showRetry = $derived(
        !gotAnywhere
            ? onRetry !== undefined && offersRetry(error)
            : (takesTheRest && (offersRetry(error) || isCuredOutside(error))) || offersOnceAllowed,
    )

    /** What became of each file, once the job had got anywhere (`partly-done-wording.ts`). */
    const tally = $derived(
        gotAnywhere
            ? tallyLines(numbers, operationType === 'move', names, {
                  finishesBoth: showRetry && finishesBothPlaces(error),
                  list: keptList(stopped?.operationId ?? null),
              })
            : null,
    )

    function retry(): void {
        if (tally !== null) void rest.press()
        else onRetry?.()
    }

    const restLabel = $derived(
        tString(operationType === 'move' ? 'fileOperations.partlyDone.moveRest' : 'fileOperations.partlyDone.copyRest'),
    )
    const retryLabel = $derived.by(() => {
        if (rest.starting) return tString('fileOperations.transferProgress.titleStarting')
        // An extract starts over in a new folder, so there's no rest of it.
        const startsOver = tally === null || stopped?.extracts === true
        return startsOver ? tString('fileOperations.errorDialog.retry') : restLabel
    })

    /** The failed move was a pasted cut, and the clipboard holds what it didn't move. ❗ Not beside "Move the rest",
     *  which does the same. */
    const saysPasteAgain = $derived(!(showRetry && tally !== null) && leftRestOfCut(getForegroundFailureId()))

    /** "Copy anyway": a space shortfall is the person's call (`SpaceShortfall` in the backend). */
    const showCopyAnyway = $derived(
        onCopyAnyway !== undefined && operationType === 'copy' && error.type === 'insufficient_space',
    )

    /** The item the file manager can do something about where Cmdr can't: another user's folder, a
     *  read-only one of the person's own, or the locked item that stopped a delete. */
    const showPath = $derived(
        error.type === 'folders_not_writable' || (error.type === 'file_locked' && operationType === 'delete')
            ? error.path
            : error.type === 'trash_refused'
              ? (error.showPath ?? null)
              : null,
    )

    /** What keeps the share off its direct connection, when a link there is the problem. */
    const linkDoubt = $derived(
        error.type === 'folders_may_be_links' || error.type === 'link_on_mount' ? error.why : null,
    )
    /** Only where nobody can tell: a link that's known never goes on. */
    const showGoOnAnyway = $derived(
        onGoOnAnyway !== undefined &&
            error.type === 'folders_may_be_links' &&
            linkDoubt !== null &&
            !isSwitchedOff(linkDoubt),
    )
    const showConnectDirectly = $derived(
        onConnectDirectly !== undefined && linkDoubt !== null && connectingMayHelp(linkDoubt),
    )
    const connectLabel = $derived(
        linkDoubt !== null && isSwitchedOff(linkDoubt)
            ? tString('fileOperations.errorDialog.turnOnDirectConnection')
            : tString('fileOperations.errorDialog.connectDirectly'),
    )
    /** The question itself is what these two answer, so Close is its Cancel. */
    const closeLabel = $derived(
        showGoOnAnyway || showConnectDirectly
            ? tString('fileOperations.button.cancel')
            : tString('fileOperations.errorDialog.close'),
    )

    /** The numbers' sentences need a bit more room. */
    const width = $derived(tally === null ? '420px' : '512px')

    /** Container styling per category. */
    const containerStyle = $derived(
        category === 'serious'
            ? `width: ${width}; max-width: 90vw; background: var(--color-error-bg); border-color: var(--color-error-border)`
            : category === 'transient'
              ? `width: ${width}; max-width: 90vw; background: var(--color-warning-bg-solid); border-color: var(--color-border-strong)`
              : `width: ${width}; max-width: 90vw; background: var(--color-bg-secondary); border-color: var(--color-border-strong)`,
    )

    const technicalDetails = $derived(getTechnicalDetails(error))

    /** What "Send error report…" reports: the operation, the typed error kind, and the title
     *  this dialog shows, without an item's name. The report dialog opens on top; this one stays for Retry. */
    const reportIncident = $derived<ReportIncident>({
        kind: 'operationFailed',
        from: 'transferError',
        operation: operationType,
        ...operationFailureKinds(error),
        title: titleForReport(error, operationType),
    })

    /** Every choice but Close is offered only with its handler, so `run` never meets a missing one. */
    const keyChoices = $derived<DecisionChoice[]>([
        { key: ERROR_KEYS.retry, enabled: showRetry && !rest.starting, run: retry },
        { key: ERROR_KEYS.copyAnyway, enabled: showCopyAnyway, run: () => onCopyAnyway?.() },
        { key: ERROR_KEYS.goOnAnyway, enabled: showGoOnAnyway, run: () => onGoOnAnyway?.() },
        { key: ERROR_KEYS.connectDirectly, enabled: showConnectDirectly, run: () => onConnectDirectly?.() },
        { key: ERROR_KEYS.close, enabled: true, run: onClose },
    ])

    /** Keys answer only once the dialog has been up `DECISION_KEYS_ARM_MS`: it
     *  opens when an operation stops, which can be mid-keystroke. */
    let keysArmed = $state(false)
    onMount(() => {
        const timer = setTimeout(() => {
            keysArmed = true
        }, DECISION_KEYS_ARM_MS)
        return () => {
            clearTimeout(timer)
        }
    })

    /** A bare letter answers (`decision-keys.ts`); Enter means Close, the safe way out. */
    function handleKeydown(event: KeyboardEvent) {
        if (!keysArmed) return
        answerDecisionKey(event, keyChoices, ERROR_KEYS.close)
    }

    function toggleDetails() {
        showDetails = !showDetails
    }
</script>

<ModalDialog
    titleId="error-dialog-title"
    onkeydown={handleKeydown}
    role="alertdialog"
    dialogId="transfer-error"
    onclose={onClose}
    ariaDescribedby="error-dialog-message"
    {containerStyle}
    resizable="horizontal"
    opensOnItsOwn
    letterKeysAnswer
>
    {#snippet title()}
        <span class="error-title-content">
            <span
                class="error-icon"
                class:icon-error={category === 'serious'}
                class:icon-warning={category === 'transient'}
                class:icon-info={category === 'needs_action'}
                aria-hidden="true"
            >
                {#if category === 'serious'}
                    <Icon name="circle-alert" size={22} />
                {:else if category === 'transient'}
                    <Icon name="triangle-alert" size={22} />
                {:else}
                    <Icon name="info" size={22} />
                {/if}
            </span>
            {titleText}
        </span>
    {/snippet}

    <FallbackErrorContent {error} {operationType} {progressAtStop} tally={numbers} restButton={offersOnceAllowed ? restLabel : null} />

    {#if saysPasteAgain}
        <p class="paste-for-rest type-hint">{tString('fileOperations.transferProgress.pasteForRest')}</p>
    {/if}

    {#if showAskFinder && onAskFinder}
        <AskFinderOffer onAsk={onAskFinder} />
    {/if}

    {#if tally !== null}
        <StoppedTally lines={tally} operationId={stopped?.operationId ?? null} />
    {/if}
    {#if rest.refusal !== null}<p class="rest-refusal type-small" role="alert">{rest.refusal}</p>{/if}

    <!-- Technical details (collapsible) -->
    <div class="details-section">
        <button class="details-toggle type-hint" onclick={toggleDetails} aria-expanded={showDetails}>
            <span class="toggle-icon" class:expanded={showDetails}>
                <Icon name="chevron-right" size={12} />
            </span>
            {tString('fileOperations.errorDialog.technicalDetails')}
        </button>
        {#if showDetails}
            <div class="details-content">
                <TextArea
                    value={technicalDetails}
                    readonly
                    mono
                    resizable={false}
                    radius="md"
                    rows={technicalDetails.split('\n').length}
                    ariaLabel={tString('fileOperations.errorDialog.technicalDetailsAria')}
                />
            </div>
        {/if}
    </div>

    {#snippet footer()}
        <ReportOffer incident={reportIncident} />
        {#if showRetry}
            <Button variant="secondary" onclick={retry} ariaDisabled={rest.starting} aria-keyshortcuts={ERROR_KEYS.retry} keyHint={ERROR_KEYS.retry}
                >{retryLabel}</Button
            >
        {/if}
        {#if onCopyAnyway && showCopyAnyway}
            <Button variant="secondary" onclick={onCopyAnyway} aria-keyshortcuts={ERROR_KEYS.copyAnyway} keyHint={ERROR_KEYS.copyAnyway}
                >{tString('fileOperations.errorDialog.copyAnyway')}</Button
            >
        {/if}
        {#if onGoOnAnyway && showGoOnAnyway}
            <Button variant="secondary" onclick={onGoOnAnyway} aria-keyshortcuts={ERROR_KEYS.goOnAnyway} keyHint={ERROR_KEYS.goOnAnyway}
                >{tString('fileOperations.errorDialog.goOnAnyway')}</Button
            >
        {/if}
        {#if showPath !== null}
            <Button variant="secondary" onclick={() => void showInFileManagerOrExplain(showPath)}
                >{tString('commands.fileShowInFileManager.label')}</Button
            >
        {/if}
        {#if onConnectDirectly && showConnectDirectly}
            <Button variant="secondary" onclick={onConnectDirectly} aria-keyshortcuts={ERROR_KEYS.connectDirectly} keyHint={ERROR_KEYS.connectDirectly}
                >{connectLabel}</Button
            >
        {/if}
        <!-- One primary action: with "Ask Finder to delete" up, that's it, and Close steps back (Enter still closes). -->
        <Button
            variant={showAskFinder ? 'secondary' : 'primary'}
            onclick={onClose}
            aria-keyshortcuts="{ERROR_KEYS.close} Enter"
            keyHint={ERROR_KEYS.close}
            >{closeLabel}</Button
        >
    {/snippet}
</ModalDialog>

<style>
    .paste-for-rest {
        margin: 0 0 var(--spacing-lg);
    }

    .error-title-content {
        display: flex;
        align-items: center;
        justify-content: flex-start;
        gap: var(--spacing-md);
    }

    .error-icon {
        flex-shrink: 0;
        width: 24px;
        height: 24px;
        display: flex;
        align-items: center;
        justify-content: center;
    }

    .error-icon.icon-error {
        color: var(--color-error);
    }

    .error-icon.icon-warning {
        color: var(--color-warning);
    }

    .error-icon.icon-info {
        color: var(--color-text-secondary);
    }

    .rest-refusal {
        margin: 0 0 var(--spacing-md);
        color: var(--color-warning-text);
    }

    .details-section {
        padding: var(--spacing-md) 0 var(--spacing-lg);
        border-top: 1px solid var(--color-border-strong);
        margin-top: var(--spacing-xs);
    }

    .details-toggle {
        display: flex;
        align-items: center;
        gap: var(--spacing-sm);
        padding: var(--spacing-xs) 0;
        background: none;
        border: none;
        transition: color var(--transition-base);
    }

    .details-toggle:hover {
        color: var(--color-text-secondary);
    }

    .toggle-icon {
        display: flex;
        align-items: center;
        justify-content: center;
    }

    @media (prefers-reduced-motion: no-preference) {
        .toggle-icon {
            transition: transform var(--transition-base);
        }
    }

    .toggle-icon.expanded {
        transform: rotate(90deg);
    }

    .details-content {
        margin-top: var(--spacing-sm);
    }

</style>
