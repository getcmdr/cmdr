<script lang="ts">
    /**
     * Mounts `UndatedOriginalsDialog` for the question `undated-originals.svelte.ts` has on screen.
     * Mounted unconditionally by the main page, so the host owns visibility.
     */
    import UndatedOriginalsDialog from './UndatedOriginalsDialog.svelte'
    import {
        deleteUndatedOriginals,
        dismissUndatedOriginals,
        getUndatedOriginalsPrompt,
        isAnsweringUndatedOriginals,
        keepUndatedOriginals,
    } from './undated-originals.svelte'

    const prompt = $derived(getUndatedOriginalsPrompt())
</script>

{#if prompt}
    {#key prompt.operationId}
        <UndatedOriginalsDialog
            question={prompt.event}
            answering={isAnsweringUndatedOriginals()}
            onKeep={(always: boolean) => void keepUndatedOriginals(always)}
            onDelete={(always: boolean) => void deleteUndatedOriginals(always)}
            onDismiss={() => void dismissUndatedOriginals()}
        />
    {/key}
{/if}
