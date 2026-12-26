<script lang="ts">
    /**
     * "Put each archive in its own folder", Extract mode only, in the "To" card above the
     * junk-files row. `CompressMoveToggle.svelte`'s note about `align-items: flex-start`
     * holds here too.
     */
    import Checkbox from '#lib/ui/Checkbox.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import type { ExtractMode } from './extract-mode.svelte'

    interface Props {
        extract: ExtractMode
        /** A confirm is on its way: the choice is settled. */
        locked: boolean
    }

    const { extract, locked }: Props = $props()
</script>

<div class="extract-landing type-small">
    <Checkbox
        checked={extract.ownFolder}
        onCheckedChange={(checked: boolean) => {
            extract.ownFolder = checked
        }}
        disabled={locked}
        >{tString('fileOperations.extract.ownFolder', { count: extract.archiveCount })}</Checkbox
    >
</div>

<style>
    .extract-landing {
        display: flex;
        flex-direction: column;
        align-items: flex-start;
    }
</style>
