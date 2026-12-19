<script lang="ts">
    import SectionCard from '#lib/ui/SectionCard.svelte'
    import Button from '#lib/ui/Button.svelte'
    import WindowEmptyState from '#lib/ui/WindowEmptyState.svelte'
    import EmptyFolderState from '#lib/file-explorer/views/EmptyFolderState.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'

    /** The file list's empty state, each in a box standing in for a pane's row area. */
    const variants = [0, 1, 12]
</script>

<SectionCard id="components-empty-states" label="Empty states">
    <div class="variants">
        {#each variants as hiddenCount (hiddenCount)}
            <div class="row-area">
                <EmptyFolderState {hiddenCount} />
            </div>
        {/each}
        <!-- A child window's whole-list empty state: the queue's, then the activity window's refused read. -->
        <div class="window-area">
            <WindowEmptyState icon="hourglass" title={tString('queue.empty.title')} body={tString('queue.empty.body')} />
        </div>
        <div class="window-area">
            <WindowEmptyState role="status" body={tString('activity.loadProblem')} bodyMaxWidth={360}>
                <Button size="mini">{tString('activity.retry')}</Button>
            </WindowEmptyState>
        </div>
    </div>
</SectionCard>

<style>
    .variants {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-sm);
    }

    .row-area {
        position: relative;
        height: 120px;
        border: 1px solid var(--color-border-subtle);
        border-radius: var(--radius-md);
    }

    .window-area {
        display: flex;
        flex-direction: column;
        height: 200px;
        border: 1px solid var(--color-border-subtle);
        border-radius: var(--radius-md);
    }
</style>
