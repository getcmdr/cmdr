<!--
  Which day a section's rollup numbers end on and when they were counted, with a warning once they're behind.
  `onlyWhenStale` is for a section where one small figure comes from the rollup.
-->
<script lang="ts">
    import { freshnessText, staleText, type Rollup } from '#lib/rollup.js'

    const { rollup, onlyWhenStale = false }: { rollup: Rollup; onlyWhenStale?: boolean } = $props()

    const warning = $derived(staleText(rollup))
</script>

{#if warning}
    <p role="status" class="my-2 rounded-lg border border-warning/50 bg-warning/10 px-3 py-2 text-sm text-text-primary">
        {warning}
    </p>
{:else if !onlyWhenStale}
    <p class="mb-3 text-xs text-text-tertiary">{freshnessText(rollup)}</p>
{/if}
