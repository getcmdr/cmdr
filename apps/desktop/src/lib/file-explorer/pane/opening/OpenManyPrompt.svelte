<script lang="ts">
    /**
     * Mounts `OpenManyDialog` for the question `open-many-prompt.svelte.ts` has up. Mounted
     * unconditionally by the main page, so the page stays a one-liner.
     */
    import OpenManyDialog from './OpenManyDialog.svelte'
    import { answerOpenMany, openManyCount } from './open-many-prompt.svelte'

    const count = $derived(openManyCount())
</script>

{#if count !== null}
    <OpenManyDialog
        {count}
        onOpen={() => {
            answerOpenMany(true)
        }}
        onCancel={() => {
            answerOpenMany(false)
        }}
    />
{/if}
