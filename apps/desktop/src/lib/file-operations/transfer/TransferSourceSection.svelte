<script lang="ts">
    /**
     * Where the setup dialog's items come from: the folder, and for a pasted move Cmdr can't vouch for
     * (`doubt`) also why it asks and what goes, by name.
     */
    import type { MoveDoubt } from '#lib/tauri-commands/index.js'
    import { useShortenMiddle } from '#lib/utils/shorten-middle-action.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import TransferDoubtNote from './TransferDoubtNote.svelte'
    import TransferSourceNames from './TransferSourceNames.svelte'

    interface Props {
        sourcePaths: string[]
        sourceFolderPath: string
        /** Shown in place of `sourceFolderPath` (`TransferDialogPropsData`). */
        sourceDisplay?: string
        doubt?: MoveDoubt
    }

    const { sourcePaths, sourceFolderPath, sourceDisplay, doubt }: Props = $props()
</script>

{#if doubt}
    <TransferDoubtNote {doubt} />
{/if}

<!-- The full source path, middle-shortened when it's too long for the row (the tail carries the
     meaning). One line and no card: the clash choices below have to fit in a small window. -->
<div class="source-row">
    <h3 class="source-label type-section-label">{tString('fileOperations.transferDialog.sourceGroupTitle')}</h3>
    <!-- The action writes the text and carries the full path in its tooltip. -->
    <div
        class="source-path"
        use:useShortenMiddle={{ text: sourceDisplay ?? sourceFolderPath, preferBreakAt: sourceDisplay ? ' ' : '/' }}
    ></div>
</div>
{#if doubt}
    <TransferSourceNames {sourcePaths} {sourceFolderPath} />
{/if}

<style>
    /* The label lines up with the "To" card's label below it (`SectionCard`). */
    .source-row {
        display: flex;
        align-items: baseline;
        gap: var(--spacing-sm);
        margin: 0 var(--spacing-md);
    }

    .source-label {
        flex: 0 0 auto;
        margin: 0;
    }

    /* A `0` basis: `useShortenMiddle` measures `clientWidth`, so the element has to be sized
       by the layout rather than by its text. Same `--font-size-md` as the destination path
       box, so the two paths read as a matched pair. */
    .source-path {
        flex: 1 1 0;
        min-width: 0;
        overflow: hidden;
        white-space: nowrap;
    }
</style>
