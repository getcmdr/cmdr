<script lang="ts">
    /**
     * "You already have this one", as a step that REPLACES the add form's body, like
     * `HostKeyStep.svelte`. The form keeps what was typed for Back; the answers are the sheet's
     * footer buttons, where Return only ever presses the one that changes nothing.
     */
    import { tString } from '#lib/intl/messages.svelte.js'

    interface Props {
        /** What the Servers list calls the saved one. */
        name: string
    }

    const { name }: Props = $props()
</script>

<div role="status">
    <h3 class="saved-title type-title">{tString('servers.alreadySaved.title', { name })}</h3>
    <p class="saved-body">{tString('servers.alreadySaved.body')}</p>
</div>

<style>
    .saved-title {
        margin: 0 0 var(--spacing-sm);
        overflow-wrap: anywhere;
    }

    .saved-body {
        margin: 0;
        color: var(--color-text-secondary);
    }
</style>
