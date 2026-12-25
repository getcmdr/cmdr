<script lang="ts">
    /**
     * One quiet line at the top of the Servers list while networking is off, saying why no
     * nearby server shows and linking to the "Enable networking" switch. Self-gating (the
     * pane's kind plus the live setting), so `FilePane` renders it unconditionally. The
     * footer's count still says "networking is off" too (`list-kind-words.ts`); this line is the
     * one that says how to turn it back on.
     *
     * ❌ No ×: it's state, not an offer, and it goes away by itself once networking is on.
     */
    import type { Snippet } from 'svelte'
    import LinkButton from '#lib/ui/LinkButton.svelte'
    import Trans from '#lib/intl/Trans.svelte'
    import { getNetworkEnabled } from '#lib/settings/reactive-settings.svelte.js'
    import { openSettingsWindow, settingAnchorId } from '#lib/settings/settings-window.js'
    import { getAppLogger } from '#lib/logging/logger.js'
    import PaneNote from '../chrome/PaneNote.svelte'
    import type { VolumeKind } from '../volume/volume-capabilities'

    interface Props {
        /** The pane's kind: the line shows on the Servers list (`network`) only. */
        kind: VolumeKind
    }

    const { kind }: Props = $props()

    const log = getAppLogger('fileExplorer')

    const visible = $derived(kind === 'network' && !getNetworkEnabled())

    async function openNetworkSetting(): Promise<void> {
        try {
            await openSettingsWindow(
                'servers-network-off-note',
                ['File systems', 'SMB/Network shares'],
                settingAnchorId('network.enabled'),
            )
        } catch (err) {
            log.warn('Failed to open Settings from the Servers list networking-off line: {err}', { err })
        }
    }
</script>

{#snippet settingsLink(children: Snippet)}<LinkButton onclick={() => void openNetworkSetting()}
        >{@render children()}</LinkButton
    >{/snippet}

{#if visible}
    <PaneNote oneLine>
        <span data-network-off-note>
            <Trans key="fileExplorer.network.servers.networkOffNote" snippets={{ settingsLink }} />
        </span>
    </PaneNote>
{/if}
