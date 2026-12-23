<script lang="ts">
    /**
     * "They’re in “holiday.zip” now.": the delete dialog's first line when Cmdr itself asks about the
     * originals of an archive it just made, which can be minutes after the compress.
     */
    import { tString } from '#lib/intl/messages.svelte.js'
    import { shownName } from '#lib/path/escape.js'

    interface Props {
        archiveName: string
        /** How many files and folders the dialog's title counts, together. */
        count: number
    }

    const { archiveName, count }: Props = $props()
</script>

<p id="delete-in-archive-text">
    {tString('fileOperations.delete.nowInArchive', { archiveName: shownName(archiveName), count })}
</p>

<style>
    p {
        margin: 0 0 var(--spacing-md);
        overflow-wrap: anywhere;
    }
</style>
