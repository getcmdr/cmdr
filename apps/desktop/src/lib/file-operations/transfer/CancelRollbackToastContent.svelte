<script lang="ts">
    /**
     * The toast after a cancelled transfer's reversal: what came back, and what
     * stayed where it is.
     *
     * A component rather than a plain string because the leftovers are a LIST —
     * one line per typed reason, each naming a file when it applies to one. A
     * single sentence would have to pick one reason and drop the rest, and the
     * dropped one is exactly what the user is standing in front of.
     *
     * Every line arrives already localized (`cancel-rollback-toast.ts`); this
     * file decides only how they stack.
     */
    import { tString } from '#lib/intl/messages.svelte.js'
    import type { CancelRollbackReadout } from './cancel-rollback-toast'
    import { leftRestOfCut } from './cut-rest.svelte'

    interface Props {
        /** The composed lines. `headline` is absent when the reversal undid
         *  nothing, so the toast opens on the explanation. */
        readout: CancelRollbackReadout
        /** How to undo the rest later, once the operation log has said whether it can. */
        tryAgain: Promise<string | null>
        /** The canceled move, where this says that pasting its cut again moves the rest. The clipboard has it only a
         *  moment later. */
        pasteAgainAfter?: string | null
    }

    const { readout, tryAgain, pasteAgainAfter = null }: Props = $props()
</script>

<div>
    {#if readout.headline !== null}
        <span class="headline">{readout.headline}</span>
    {/if}
    {#if leftRestOfCut(pasteAgainAfter)}
        <span class="paste-again">{tString('fileOperations.transferProgress.pasteForRest')}</span>
    {/if}
    {#if readout.leftBehind !== null}
        <span class="left-behind">{readout.leftBehind}</span>
    {/if}
    {#if readout.reasons.length > 0}
        <ul class="reasons">
            {#each readout.reasons as reason (reason)}
                <li>{reason}</li>
            {/each}
        </ul>
    {/if}
    {#await tryAgain then line}
        {#if line !== null}
            <span class="try-again">{line}</span>
        {/if}
    {/await}
    {#if readout.recovered.length > 0}
        <ul class="recovered">
            {#each readout.recovered as recovery (recovery)}
                <li>{recovery}</li>
            {/each}
        </ul>
    {/if}
    <!-- Under the reasons, not among them: those are files Cmdr chose to keep,
         these are Cmdr's own unfinished writes it couldn't take away yet. -->
    {#if readout.staged.length > 0}
        <ul class="staged">
            {#each readout.staged as line (line)}
                <li>{line}</li>
            {/each}
        </ul>
    {/if}
</div>

<style>
    .headline {
        color: var(--color-text-primary);
    }

    /* The expectation-setting line and the reasons under it are the explanation,
       not the news, so they sit a step back from the headline. */
    .left-behind,
    .paste-again,
    .reasons,
    .try-again,
    .recovered,
    .staged {
        color: var(--color-text-secondary);
    }

    /* A scratch name carries a UUID and can't be broken at a space. */
    .staged {
        overflow-wrap: anywhere;
    }

    .reasons,
    .recovered,
    .staged {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-xs);
        /* Outside, so a reason that wraps lines up under its own text, not under the bullet. */
        padding-left: var(--spacing-lg);
        list-style-position: outside;
    }

    /* A leftover's own name can be long and unbreakable, and it must not push the
       toast off the edge of the window. */
    .reasons li,
    .recovered li {
        overflow-wrap: anywhere;
    }
</style>
