<script lang="ts">
    /**
     * A settled row's own lines about a copy or move that left files behind: how many, and why. The names
     * are a press away, on Show: queue updates carry numbers only.
     */
    import type { OperationSnapshot } from '#lib/tauri-commands/index.js'
    import { leftSentence, reasonsInShort, reasonHint } from '../partly-done/partly-done-wording'
    import { locationName } from './row-items'

    interface Props {
        snapshot: OperationSnapshot
        /** Why the last Retry didn't start. */
        refusal: string | null
    }

    const { snapshot, refusal }: Props = $props()

    const list = $derived(snapshot.notTransferred)
    const reasons = $derived(list?.reasons ?? [])
    const why = $derived(reasonsInShort(reasons))
    const source = $derived(locationName(snapshot.items?.from ?? snapshot.source ?? ''))
</script>

{#if list && list.files > 0}
    <p class="line selectable type-small-note">
        {leftSentence({ isMove: snapshot.operationType === 'move', left: list.files }, source)}
        {#if why !== null}<span class="why">{why}.</span>{/if}
    </p>
    {#if reasons.length === 1}
        <p class="line selectable type-fine-print">{reasonHint(reasons[0].reason)}</p>
    {/if}
{/if}
{#if refusal !== null}<p class="line refusal type-small-note" role="alert">{refusal}</p>{/if}

<style>
    .line {
        margin: 0;
    }

    .refusal {
        color: var(--color-warning-text);
    }

    .selectable {
        user-select: text;
        -webkit-user-select: text;
        cursor: text;
    }
</style>
