<script lang="ts">
    /**
     * Says each quarter of the work once, politely (`../progress-milestones.ts`), while the
     * bars are moving forward. A new phase (a move's removal of the originals) starts its
     * own count; a pause, a cancel, a reversal, or a clash says nothing
     * here, since the title already says each of those (`announceTitleChanges`). The dialog drops
     * it once the operation is over.
     */
    import LiveAnnouncer from '#lib/ui/LiveAnnouncer.svelte'
    import { getNumberFormatter } from '#lib/intl/number-format.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { crossedMilestone } from '../progress-milestones'
    import type { WriteOperationPhase } from '#lib/file-explorer/types.js'

    interface Props {
        phase: WriteOperationPhase | null
        /** How much of the work is done (`progressFraction`), or `null` while nobody can say. */
        fraction: number | null
        /** The bars aren't moving forward right now. */
        quiet: boolean
    }

    const { phase, fraction, quiet }: Props = $props()

    let announcer: { announce: (message: string) => void } | undefined = $state()
    let lastMilestone = 0
    let milestonePhase: WriteOperationPhase | null = null
    $effect(() => {
        if (phase !== milestonePhase) {
            milestonePhase = phase
            lastMilestone = 0
        }
        if (fraction === null || phase === null || quiet) return
        const milestone = crossedMilestone(lastMilestone, fraction)
        if (milestone === null) return
        lastMilestone = milestone
        const percentText = getNumberFormatter({ style: 'percent' }).format(milestone / 100)
        announcer?.announce(tString('fileOperations.transferProgress.milestoneAnnouncement', { percentText }))
    })
</script>

<LiveAnnouncer bind:this={announcer} data-progress-milestones />
