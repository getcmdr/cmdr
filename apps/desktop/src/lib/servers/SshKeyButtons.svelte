<script lang="ts">
    /**
     * The sign-in sheet's footer buttons while the question is WHICH KEY: the ones in the
     * ssh-agent, or a key file.
     *
     * ❗ No default button: Return must not show somebody's keys to a server they haven't
     * read the name of. Pressing one is the consent to show them, and nothing shows them
     * before. Blocked, ❌ not disabled, while a round runs, so focus stays on the button
     * that was pressed.
     */
    import Button from '#lib/ui/Button.svelte'
    import Spinner from '#lib/ui/Spinner.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import type { SignInWith } from '#lib/ipc/bindings.js'
    import { pickKeyFile } from './pick-key-file'

    interface Props {
        /** A round is out. */
        busy: boolean
        /** The id of the line saying what each button shows the server. */
        describedby: string
        onPick: (way: SignInWith) => void
    }

    const { busy, describedby, onPick }: Props = $props()

    async function chooseKeyFile() {
        if (busy) return
        const path = await pickKeyFile()
        if (path !== null) onPick({ kind: 'key_file', path })
    }
</script>

<Button variant="secondary" onclick={() => void chooseKeyFile()} ariaDisabled={busy} aria-describedby={describedby}>
    {tString('servers.sheet.chooseKeyFile')}
</Button>
<Button
    variant="primary"
    onclick={() => {
        if (!busy) onPick({ kind: 'agent' })
    }}
    ariaDisabled={busy}
    aria-describedby={describedby}
>
    {#if busy}
        <span class="busy">
            <Spinner size="sm" />
            {tString('servers.sheet.connecting')}
        </span>
    {:else}
        {tString('servers.sheet.useSshAgent')}
    {/if}
</Button>

<style>
    .busy {
        display: flex;
        align-items: center;
        gap: var(--spacing-sm);
    }
</style>
