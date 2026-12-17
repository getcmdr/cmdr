<script lang="ts">
    /**
     * The delete dialog's line for "Use the trash" turned off in Settings (`fileOperations.useTrash`):
     * why this F8 deletes for good, right under the tallies of what goes. A quiet line, not a banner,
     * but still a `role="alert"`, and its text carries the `delete-warning-text` id the dialog's
     * `aria-describedby` names, so a screen reader hears it with the dialog. `DeleteDialog` shows it
     * only where no banner (the id's other owner) already says why the delete is permanent.
     */
    import Icon from '#lib/ui/Icon.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
</script>

<p class="trash-off-note type-small" role="alert" data-test="delete-trash-turned-off">
    <span class="trash-off-icon" aria-hidden="true"><Icon name="triangle-alert" size={14} /></span>
    <span id="delete-warning-text">{tString('fileOperations.delete.trashTurnedOffNote')}</span>
</p>

<style>
    /* No frame, fill, or margin of its own: the dialog body's gap spaces it. The text takes the
       AA-safe warning shade; the icon keeps the brand one, as in the dialog's banners. */
    .trash-off-note {
        display: flex;
        align-items: flex-start;
        justify-content: flex-end;
        gap: var(--spacing-xs);
        margin: 0;
        color: var(--color-warning-text);
    }

    .trash-off-icon {
        flex-shrink: 0;
        color: var(--color-warning);
        margin-top: 1px;
    }
</style>
