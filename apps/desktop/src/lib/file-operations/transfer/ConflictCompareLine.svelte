<script lang="ts">
    /**
     * Whether a clash's two files hold the same bytes, and when they do, whether their
     * tags or other metadata differ, under the clash prompt's size and date rows. The
     * engine compares by itself, only where that's free
     * (`crates/cmdr-operations/DETAILS.md`), and the clash says so up front
     * (`comparing`), so the line has its room before there's a word to put in it.
     */
    import { untrack } from 'svelte'
    import Icon from '#lib/ui/Icon.svelte'
    import LinkButton from '#lib/ui/LinkButton.svelte'
    import LiveAnnouncer from '#lib/ui/LiveAnnouncer.svelte'
    import ProgressBar from '#lib/ui/ProgressBar.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import type { IconName } from '#lib/ui/icons/icon-map.js'
    import type { ConflictCompareVerdict } from '#lib/ipc/bindings.js'
    import type { WriteConflictEvent } from '#lib/tauri-commands/index.js'
    import { bindOperationSession } from '../operation-session/bind-operation-session.svelte'

    interface Props {
        conflictEvent: WriteConflictEvent
        /** Runs after each change of state: "Try again" may just have unmounted with the focus on it. */
        reclaimFocus: () => void
    }

    const { conflictEvent, reclaimFocus }: Props = $props()

    const bound = bindOperationSession(() => conflictEvent.operationId)
    /** The comparison of the clash ON SCREEN. ❗ Matched by operation too: conflict ids
     *  start over in each one, and the binding holds the last operation's session until
     *  its effect has followed the host to another's clash. */
    const status = $derived.by(() => {
        const session = bound.current
        if (session?.operationId !== conflictEvent.operationId) return null
        return session.conflictCompare?.conflictId === conflictEvent.conflictId ? session.conflictCompare : null
    })
    const verdict = $derived(status?.verdict ?? null)
    const comparing = $derived(verdict === null && (status !== null || (conflictEvent.comparing ?? false)))
    const fraction = $derived(status?.totalBytes ? Math.min(1, status.bytesCompared / status.totalBytes) : 0)
    const verdictText = $derived.by(() => {
        switch (verdict?.type) {
            case undefined:
                return null
            case 'same':
                return tString('fileOperations.transferProgress.compareSame')
            case 'sameExceptTags':
                return tString('fileOperations.transferProgress.compareSameExceptTags')
            case 'sameExceptMetadata':
                return tString('fileOperations.transferProgress.compareSameExceptMetadata')
            case 'differs':
                return tString('fileOperations.transferProgress.compareDiffers')
            case 'unreadable':
                return tString('fileOperations.transferProgress.compareUnreadable', { side: verdict.side })
        }
    })

    /** ❗ The check mark says skipping leaves nothing behind, so it's `same`'s alone. */
    const VERDICT_ICONS = {
        same: 'circle-check',
        sameExceptTags: 'info',
        sameExceptMetadata: 'info',
        differs: 'equal-not',
        unreadable: 'circle-alert',
    } as const satisfies Record<ConflictCompareVerdict['type'], IconName>

    let announcer: { announce(message: string): void } | undefined = $state()
    /** What's been said about which clash. A VALUE, so the host handing over the same
     *  clash again (it does on every registry tick) repeats nothing. */
    const verdictKey = $derived(
        verdictText && `${conflictEvent.operationId}:${String(conflictEvent.conflictId)}:${verdictText}`,
    )
    $effect(() => {
        const settled = verdictKey !== null
        untrack(() => {
            if (settled) announcer?.announce(verdictText ?? '')
            reclaimFocus()
        })
    })

    function retry(): void {
        void bound.current?.retryConflictCompare(conflictEvent.conflictId)
    }
</script>

{#if comparing || verdict !== null}
    <div class="conflict-compare" data-compare={verdict?.type ?? 'comparing'}>
        {#if verdict === null}
            <!-- The bar says the same words to a screen reader. -->
            <span aria-hidden="true">{tString('fileOperations.transferProgress.compareRunning')}</span>
            <span class="compare-bar">
                <ProgressBar
                    value={fraction}
                    size="sm"
                    ariaLabel={tString('fileOperations.transferProgress.compareRunning')}
                />
            </span>
        {:else}
            <span
                class="compare-icon"
                class:same={verdict.type === 'same'}
                class:unreadable={verdict.type === 'unreadable'}
            >
                <Icon name={VERDICT_ICONS[verdict.type]} size={14} />
            </span>
            <span class="compare-verdict">{verdictText}</span>
            {#if verdict.type === 'unreadable'}
                <LinkButton onclick={retry}>{tString('fileOperations.transferProgress.compareRetry')}</LinkButton>
            {/if}
        {/if}
    </div>
{/if}
<!-- Mounted with the prompt and empty, so its first message is heard. -->
<LiveAnnouncer bind:this={announcer} />

<style>
    /* One line, as tall while comparing as with its verdict, so the buttons below never
       move under the pointer. */
    .conflict-compare {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        justify-content: center;
        gap: var(--spacing-xs);
        color: var(--color-text-secondary);
    }

    .compare-bar {
        display: flex;
        width: 120px;
        margin-left: var(--spacing-xs);
    }

    .compare-icon {
        display: inline-flex;
    }

    .compare-icon.same {
        color: var(--color-allow);
    }

    .compare-icon.unreadable {
        color: var(--color-warning-text);
    }

    .compare-verdict {
        font-weight: var(--font-weight-medium);
    }
</style>
