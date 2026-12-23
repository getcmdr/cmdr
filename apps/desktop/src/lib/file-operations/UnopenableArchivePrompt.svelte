<script lang="ts">
    /**
     * Mounts `UnopenableArchiveDialog` for the question `unopenable-archive.svelte.ts` has on
     * screen. Mounted unconditionally by the main page, so the page stays a one-liner and the
     * host owns visibility.
     */
    import UnopenableArchiveDialog from './UnopenableArchiveDialog.svelte'
    import {
        cancelUnopenableArchivePrompt,
        getUnopenableArchivePrompt,
        isAnsweringUnopenableArchive,
        makeUnopenableArchiveAnyway,
        makeZipInstead,
    } from './unopenable-archive.svelte'

    const prompt = $derived(getUnopenableArchivePrompt())
</script>

{#if prompt}
    {#key prompt.operationId}
        <UnopenableArchiveDialog
            event={prompt.event}
            answering={isAnsweringUnopenableArchive()}
            onMakeAnyway={() => void makeUnopenableArchiveAnyway()}
            onMakeZip={() => void makeZipInstead()}
            onCancel={() => void cancelUnopenableArchivePrompt()}
        />
    {/key}
{/if}
