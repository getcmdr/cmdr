<script lang="ts">
    /**
     * Dev-only harness that renders whichever gallery dialog the Debug window asked
     * for, in the MAIN window.
     *
     * Main window, not Debug: these dialogs are designed against the two-pane
     * backdrop, `ModalDialog` reports every mount to the Rust `SoftDialogTracker`
     * (so a Debug-window copy would lie to MCP), and the Debug window's minimal
     * capability set would make window- and URL-opening buttons fail silently.
     *
     * Most dialogs here are PROP-DRIVEN: they take everything they render as props,
     * so the harness passes a fixture and the shipping component does the rest.
     * Nothing below branches inside a dialog.
     *
     * The store-seeded ones are the exception, and they render NOTHING here: they
     * take no content props, so the harness patches the real module store and the
     * APP's own mount site renders them. The harness still owns the undo — the
     * seed's restore closure is an `$effect` cleanup below — and watches for the
     * dialog closing itself, since it closes through its own store rather than
     * through `closeGalleryDialog`.
     *
     * Two more open without the harness at all: `onboarding` through the app's
     * own command, and `drive-index-stale` through the real backend event it
     * self-mounts off. `listener-setup.ts` routes those before this harness ever
     * hears about them.
     *
     * Five of them (delete, transfer, mkdir, mkfile, go-to-path) do real work on
     * mount, so their props are BUILT from the real fixture directory the request
     * carries (`disk-fixture.ts`) rather than written by hand: the scan tallies,
     * conflict warnings, and space figures are then the real ones.
     *
     * Every fixture callback closes the preview. The gallery deliberately performs
     * no action: `onResolve`, `onCommit`, `onSaveAs` and friends have nothing real
     * behind them here, and pretending otherwise would be the lie this instrument
     * exists to avoid.
     *
     * Mounted from `routes/(main)/+layout.svelte` inside `{#if import.meta.env.DEV}`.
     * Details: [DETAILS.md](DETAILS.md).
     */
    import type { SoftDialogId } from '#lib/ui/dialog-registry.js'
    import type { CrashReport } from '#lib/tauri-commands/index.js'
    import AlertDialog from '#lib/ui/AlertDialog.svelte'
    import AboutThisDialog from '#lib/about-this/AboutThisDialog.svelte'
    import type { AboutCardData } from '#lib/about-this/about-card.js'
    import AboutWindow from '#lib/licensing/AboutWindow.svelte'
    import AcknowledgementsDialog from '#lib/licensing/AcknowledgementsDialog.svelte'
    import CommercialReminderModal from '#lib/licensing/CommercialReminderModal.svelte'
    import BackgroundCloseDialog from '#lib/background/BackgroundCloseDialog.svelte'
    import ExpirationModal from '#lib/licensing/ExpirationModal.svelte'
    import UpdateChoiceDialog from '#lib/licensing/UpdateChoiceDialog.svelte'
    import LicenseKeyDialog from '#lib/licensing/LicenseKeyDialog.svelte'
    import ExtensionChangeDialog from '#lib/file-explorer/rename/ExtensionChangeDialog.svelte'
    import RenameConflictDialog from '#lib/file-explorer/rename/RenameConflictDialog.svelte'
    import UnlockDialog from '#lib/file-operations/transfer/UnlockDialog.svelte'
    import TransferErrorDialog from '#lib/file-operations/transfer/TransferErrorDialog.svelte'
    import SignInSheet from '#lib/servers/SignInSheet.svelte'
    import CrashReportDialog from '#lib/crash-reporter/CrashReportDialog.svelte'
    import SelectionDialog from '#lib/selection-dialog/SelectionDialog.svelte'
    import DeleteDialog from '#lib/file-operations/delete/DeleteDialog.svelte'
    import TransferDialog from '#lib/file-operations/transfer/TransferDialog.svelte'
    import NewFolderDialog from '#lib/file-operations/mkdir/NewFolderDialog.svelte'
    import NewFileDialog from '#lib/file-operations/mkfile/NewFileDialog.svelte'
    import GoToPathDialog from '#lib/go-to-path/GoToPathDialog.svelte'
    import { MtpPermissionDialog, PtpcameradDialog } from '#lib/mtp/index.js'
    import MoveToApplicationsDialog from '#lib/updates/MoveToApplicationsDialog.svelte'
    import QuitConfirmationDialog from '#lib/quit/QuitConfirmationDialog.svelte'
    import DeleteAiModelDialog from '#lib/settings/sections/DeleteAiModelDialog.svelte'
    import ForgetMemoryDialog from '#lib/settings/sections/ForgetMemoryDialog.svelte'
    import DeleteFolderVisitsDialog from '#lib/settings/sections/DeleteFolderVisitsDialog.svelte'
    import SmbLinkConsentDialog from '#lib/file-explorer/network/SmbLinkConsentDialog.svelte'
    import TagRenameDialog from '#lib/file-explorer/tags/TagRenameDialog.svelte'
    import type { TagRenameFixture } from './fixtures/tag-rename'
    import DeleteAllDataDialog from '#lib/settings/sections/DeleteAllDataDialog.svelte'
    import SettingsFileDialog from '#lib/settings-file/SettingsFileDialog.svelte'
    // The viewer copy dialogs live in the viewer window's route. Same relative-import
    // shape `lib/search/ImageSearchResults.svelte` uses for `routes/viewer/media-view`.
    import ViewerCopyDialogs from '../../routes/viewer/ViewerCopyDialogs.svelte'
    import StartNowConfirmDialog from '../file-operations/StartNowConfirmDialog.svelte'
    import RollbackConfirmDialog from '../file-operations/RollbackConfirmDialog.svelte'
    import type { RollbackConfirmFixture } from './fixtures/rollback'
    import OpenManyDialog from '../file-explorer/pane/opening/OpenManyDialog.svelte'
    import type { OpenManyFixture } from './fixtures/open-many'
    import SourcesGoneDialog from '../file-operations/SourcesGoneDialog.svelte'
    import type { SourcesGoneFixture } from './fixtures/sources-gone'
    import LockedSourcesDialog from '../file-operations/LockedSourcesDialog.svelte'
    import type { LockedSourcesFixture } from './fixtures/locked-sources'
    import UnopenableArchiveDialog from '../file-operations/UnopenableArchiveDialog.svelte'
    import type { UnopenableArchiveFixture } from './fixtures/unopenable-archive'
    import UndatedOriginalsDialog from '../file-operations/UndatedOriginalsDialog.svelte'
    import type { UndatedOriginalsFixture } from './fixtures/undated-originals'
    import ChangeAttributesDialog from '../file-operations/attributes/ChangeAttributesDialog.svelte'
    import type { ChangeAttributesFixture } from './fixtures/attributes'
    import { getAppLogger } from '#lib/logging/logger.js'
    import { untrack } from 'svelte'
    import TransferProgressDialog from '#lib/file-operations/transfer/TransferProgressDialog.svelte'
    import type { CompletionView, TransferCompletePayload } from '#lib/file-explorer/pane/dialogs/dialog-props.js'
    import { DEFAULT_VOLUME_ID } from '#lib/tauri-commands/index.js'
    import {
        closeGalleryDialog,
        getOpenGalleryDialog,
        type GalleryDiskFixture,
        type GalleryPreviewContext,
    } from './gallery-state.svelte'
    import type { TransferProgressRun } from './fixtures/transfer-progress'
    import { fixtureRecords } from './fixtures'
    import { ABOUT_THIS_HINT_DISMISSED } from './fixtures/about-this'
    import { buildStoreSeed, type StoreSeededDialogId } from './fixtures/store-seeded'
    import type { StoreSeed } from './store-seeding'
    import type { AlertFixture } from './fixtures/alert'
    import type {
        DeleteAiModelFixture,
        DeleteAllDataFixture,
        ForgetMemoryFixture,
        DeleteFolderVisitsFixture,
        SmbLinkConsentFixture,
    } from './fixtures/ai-model'
    import type { SettingsFileFixture } from './fixtures/settings-file'
    import type { DeleteFixture, GoToPathFixture, NewEntryFixture, TransferFixture } from './fixtures/disk'
    import type { ExpirationFixture, UpdateChoiceFixture } from './fixtures/licensing'
    import type { ExtensionChangeFixture, RenameConflictFixture } from './fixtures/rename'
    import type { ArchivePasswordFixture } from './fixtures/archive-password'
    import type { TransferErrorFixture } from './fixtures/transfer-error-extra-states'
    import type { PtpcameradFixture } from './fixtures/devices'
    import type { MoveToApplicationsFixture } from './fixtures/updates'
    import type { QuitFixture } from './fixtures/quit'
    import type { ConflictFixture, PutBackFixture, StopEditFixture } from './fixtures/remote-edit'
    import ConflictDialog from '#lib/remote-edit/ConflictDialog.svelte'
    import PutBackDialog from '#lib/remote-edit/PutBackDialog.svelte'
    import StopEditDialog from '#lib/remote-edit/StopEditDialog.svelte'
    import type { ToolAskFixture } from './fixtures/tool-ask'
    import ToolAskDialog from '#lib/tool-ask/ToolAskDialog.svelte'
    import { heldSlot } from '#lib/ui/held-slot.svelte.js'
    import type { SelectionFixture } from './fixtures/selection'
    import type { SignInSheetFixture } from './fixtures/servers'

    const log = getAppLogger('dialogGallery')

    /** What to render for the current request. `null` means nothing is previewed. */
    type RenderPlan =
        | { kind: 'alert'; props: AlertFixture }
        | { kind: 'tell-me-about-this'; card: AboutCardData; aiHintDismissed: boolean }
        | { kind: 'about' }
        | { kind: 'start-now-confirmation' }
        | { kind: 'rollback-confirmation'; props: RollbackConfirmFixture }
        | { kind: 'tool-ask'; props: ToolAskFixture }
        | { kind: 'sources-gone'; props: SourcesGoneFixture }
        | { kind: 'locked-sources'; props: LockedSourcesFixture }
        | { kind: 'unopenable-archive'; props: UnopenableArchiveFixture }
        | { kind: 'undated-originals'; props: UndatedOriginalsFixture }
        | { kind: 'change-attributes'; props: ChangeAttributesFixture }
        | { kind: 'acknowledgements' }
        | { kind: 'commercial-reminder' }
        | { kind: 'background-close' }
        | { kind: 'expiration'; props: ExpirationFixture }
        | { kind: 'update-choice'; props: UpdateChoiceFixture }
        | { kind: 'license' }
        | { kind: 'extension-change'; props: ExtensionChangeFixture }
        | { kind: 'rename-conflict'; props: RenameConflictFixture }
        | { kind: 'archive-password'; props: ArchivePasswordFixture }
        | { kind: 'transfer-error'; props: TransferErrorFixture }
        | { kind: 'server-sign-in'; props: SignInSheetFixture }
        | { kind: 'mtp-permission' }
        | { kind: 'ptpcamerad'; props: PtpcameradFixture }
        | { kind: 'move-to-applications'; props: MoveToApplicationsFixture }
        | { kind: 'crash-report'; props: { report: CrashReport } }
        | { kind: 'viewer-copy'; props: { confirmBytes: number | null; refuseBytes: number | null } }
        | { kind: 'selection'; props: SelectionFixture & { mode: 'add' | 'remove' } }
        | { kind: 'delete'; props: DeleteFixture }
        | { kind: 'transfer'; props: TransferFixture }
        | { kind: 'mkdir'; props: NewEntryFixture }
        | { kind: 'mkfile'; props: NewEntryFixture }
        | { kind: 'go-to-path'; props: GoToPathFixture }
        | { kind: 'transfer-progress'; props: TransferProgressRun }
        | { kind: 'delete-ai-model'; props: DeleteAiModelFixture }
        | { kind: 'forget-memory'; props: ForgetMemoryFixture }
        | { kind: 'delete-folder-visits'; props: DeleteFolderVisitsFixture }
        | { kind: 'smb-link-consent'; props: SmbLinkConsentFixture }
        | { kind: 'open-many-files'; props: OpenManyFixture }
        | { kind: 'tag-rename'; props: TagRenameFixture }
        | { kind: 'delete-all-data'; props: DeleteAllDataFixture }
        | { kind: 'settings-file'; props: SettingsFileFixture }
        | { kind: 'quit-confirmation'; props: QuitFixture }
        | { kind: 'remote-edit-conflict'; props: ConflictFixture }
        | { kind: 'remote-edit-stop'; props: StopEditFixture }
        | { kind: 'remote-edit-put-back'; props: PutBackFixture }
        /** Renders nothing: the app's own mount site shows the seeded dialog. */
        | { kind: 'store-seeded'; seed: StoreSeed }
        | null

    /**
     * Wraps a looked-up fixture in a plan, or reports the miss as `null`. A state id
     * that doesn't resolve renders NOTHING: a design review has to be able to trust
     * that what's on screen is what the fixture says, so a half-filled dialog is the
     * one outcome the harness must never produce.
     */
    function withFixture<T>(fixture: T | undefined, build: (fixture: T) => RenderPlan): RenderPlan {
        return fixture === undefined ? null : build(fixture)
    }

    /**
     * Same, for the disk-backed dialogs: their fixture is a builder that needs the
     * resolved fixture directory. No directory (the pane couldn't get there) means
     * no dialog, for the same reason a missing fixture does.
     */
    function withDiskFixture<T>(
        build: ((disk: GalleryDiskFixture) => T) | undefined,
        disk: GalleryDiskFixture | undefined,
        toPlan: (props: T) => RenderPlan,
    ): RenderPlan {
        return build === undefined || disk === undefined ? null : toPlan(build(disk))
    }

    /**
     * Same, for the store-seeded dialogs: the fixture is a patch for a real app
     * store, so the "plan" is the seed rather than a prop bag. A state id with no
     * patch seeds nothing, for the same reason a missing fixture renders nothing.
     */
    function withStoreSeed(dialogId: StoreSeededDialogId, stateId: string): RenderPlan {
        const seed = buildStoreSeed(dialogId, stateId)
        return seed === null ? null : { kind: 'store-seeded', seed }
    }

    /** The "Go to path" preview has no pane jump behind it, so closing IS the outcome. */
    function closeGoToPathPreview(): Promise<undefined> {
        closeGalleryDialog()
        return Promise.resolve(undefined)
    }

    /**
     * How each dialog turns a request into a plan, one entry per dialog id. A table
     * rather than a `switch` because the switch grew past the complexity ceiling at
     * this many dialogs; each entry still owns its own typed fixture lookup, so
     * nothing here is cast.
     *
     * The callback-only ones take no fixture, so there's none to miss; what states
     * each exposes is what its gallery row discloses.
     */
    type PlanResolver = (stateId: string, context: GalleryPreviewContext) => RenderPlan
    const planResolvers: Partial<Record<SoftDialogId, PlanResolver>> = {
        alert: (id) => withFixture(fixtureRecords.alert[id], (f) => ({ kind: 'alert', props: f })),
        'tell-me-about-this': (id) =>
            withFixture(fixtureRecords['tell-me-about-this'][id], (card) => ({
                kind: 'tell-me-about-this',
                card,
                aiHintDismissed: ABOUT_THIS_HINT_DISMISSED.has(id),
            })),
        expiration: (id) => withFixture(fixtureRecords.expiration[id], (f) => ({ kind: 'expiration', props: f })),
        'update-choice': (id) =>
            withFixture(fixtureRecords['update-choice'][id], (f) => ({ kind: 'update-choice', props: f })),
        'extension-change': (id) =>
            withFixture(fixtureRecords['extension-change'][id], (f) => ({ kind: 'extension-change', props: f })),
        'rename-conflict': (id) =>
            withFixture(fixtureRecords['rename-conflict'][id], (f) => ({ kind: 'rename-conflict', props: f })),
        'archive-password': (id) =>
            withFixture(fixtureRecords['archive-password'][id], (f) => ({ kind: 'archive-password', props: f })),
        'transfer-error': (id) =>
            withFixture(fixtureRecords['transfer-error'][id], (f) => ({ kind: 'transfer-error', props: f })),
        'server-sign-in': (id) =>
            withFixture(fixtureRecords['server-sign-in'][id], (f) => ({ kind: 'server-sign-in', props: f })),
        ptpcamerad: (id) => withFixture(fixtureRecords.ptpcamerad[id], (f) => ({ kind: 'ptpcamerad', props: f })),
        'move-to-applications': (id) =>
            withFixture(fixtureRecords['move-to-applications'][id], (f) => ({ kind: 'move-to-applications', props: f })),
        'quit-confirmation': (id) =>
            withFixture(fixtureRecords['quit-confirmation'][id], (f) => ({ kind: 'quit-confirmation', props: f })),
        'remote-edit-conflict': (id) =>
            withFixture(fixtureRecords['remote-edit-conflict'][id], (f) => ({
                kind: 'remote-edit-conflict',
                props: f,
            })),
        'remote-edit-stop': (id) =>
            withFixture(fixtureRecords['remote-edit-stop'][id], (f) => ({ kind: 'remote-edit-stop', props: f })),
        'remote-edit-put-back': (id) =>
            withFixture(fixtureRecords['remote-edit-put-back'][id], (f) => ({
                kind: 'remote-edit-put-back',
                props: f,
            })),
        'crash-report': (id) =>
            withFixture(fixtureRecords['crash-report'][id], (report) => ({ kind: 'crash-report', props: { report } })),
        'viewer-copy-confirm': (id) =>
            withFixture(fixtureRecords['viewer-copy-confirm'][id], (f) => ({
                kind: 'viewer-copy',
                props: { confirmBytes: f.bytes, refuseBytes: null },
            })),
        'viewer-copy-refuse': (id) =>
            withFixture(fixtureRecords['viewer-copy-refuse'][id], (f) => ({
                kind: 'viewer-copy',
                props: { confirmBytes: null, refuseBytes: f.bytes },
            })),
        'selection-add': (id) =>
            withFixture(fixtureRecords['selection-add'][id], (f) => ({
                kind: 'selection',
                props: { ...f, mode: 'add' },
            })),
        'selection-remove': (id) =>
            withFixture(fixtureRecords['selection-remove'][id], (f) => ({
                kind: 'selection',
                props: { ...f, mode: 'remove' },
            })),
        'delete-ai-model': (id) =>
            withFixture(fixtureRecords['delete-ai-model'][id], (f) => ({ kind: 'delete-ai-model', props: f })),
        'forget-memory': (id) =>
            withFixture(fixtureRecords['forget-memory'][id], (f) => ({ kind: 'forget-memory', props: f })),
        'delete-folder-visits': (id) =>
            withFixture(fixtureRecords['delete-folder-visits'][id], (f) => ({
                kind: 'delete-folder-visits',
                props: f,
            })),
        'smb-link-consent': (id) =>
            withFixture(fixtureRecords['smb-link-consent'][id], (f) => ({ kind: 'smb-link-consent', props: f })),
        'open-many-files': (id) =>
            withFixture(fixtureRecords['open-many-files'][id], (f) => ({ kind: 'open-many-files', props: f })),
        'tag-rename': (id) => withFixture(fixtureRecords['tag-rename'][id], (f) => ({ kind: 'tag-rename', props: f })),
        'delete-all-data': (id) =>
            withFixture(fixtureRecords['delete-all-data'][id], (f) => ({ kind: 'delete-all-data', props: f })),
        'settings-file': (id) =>
            withFixture(fixtureRecords['settings-file'][id], (f) => ({ kind: 'settings-file', props: f })),

        'bulk-rename-review': (id) => withStoreSeed('bulk-rename-review', id),
        'error-report': (id) => withStoreSeed('error-report', id),
        feedback: (id) => withStoreSeed('feedback', id),
        'operation-log': (id) => withStoreSeed('operation-log', id),
        'suggested-ops': (id) => withStoreSeed('suggested-ops', id),
        'whats-new': (id) => withStoreSeed('whats-new', id),

        'delete-confirmation': (id, { disk }) =>
            withDiskFixture(fixtureRecords['delete-confirmation'][id], disk, (props) => ({ kind: 'delete', props })),
        'transfer-confirmation': (id, { disk }) =>
            withDiskFixture(fixtureRecords['transfer-confirmation'][id], disk, (props) => ({
                kind: 'transfer',
                props,
            })),
        'mkdir-confirmation': (id, { disk }) =>
            withDiskFixture(fixtureRecords['mkdir-confirmation'][id], disk, (props) => ({ kind: 'mkdir', props })),
        'new-file-confirmation': (id, { disk }) =>
            withDiskFixture(fixtureRecords['new-file-confirmation'][id], disk, (props) => ({ kind: 'mkfile', props })),
        'go-to-path': (id, { disk }) =>
            withDiskFixture(fixtureRecords['go-to-path'][id], disk, (props) => ({ kind: 'go-to-path', props })),
        // A real copy the dialog starts itself, resolved by `transfer-progress-preview.ts`.
        'transfer-progress': (_id, { transfer }) => (transfer ? { kind: 'transfer-progress', props: transfer } : null),

        'sources-gone': (id) =>
            withFixture(fixtureRecords['sources-gone'][id], (f) => ({
                kind: 'sources-gone',
                props: f,
            })),
        'locked-sources': (id) =>
            withFixture(fixtureRecords['locked-sources'][id], (f) => ({
                kind: 'locked-sources',
                props: f,
            })),
        'unopenable-archive': (id) =>
            withFixture(fixtureRecords['unopenable-archive'][id], (f) => ({
                kind: 'unopenable-archive',
                props: f,
            })),
        'undated-originals': (id) =>
            withFixture(fixtureRecords['undated-originals'][id], (f) => ({
                kind: 'undated-originals',
                props: f,
            })),
        'change-attributes': (id) =>
            withFixture(fixtureRecords['change-attributes'][id], (f) => ({
                kind: 'change-attributes',
                props: f,
            })),
        'tool-ask': (id) =>
            withFixture(fixtureRecords['tool-ask'][id], (f) => ({
                kind: 'tool-ask',
                props: f,
            })),
        'rollback-confirmation': (id) =>
            withFixture(fixtureRecords['rollback-confirmation'][id], (f) => ({
                kind: 'rollback-confirmation',
                props: f,
            })),
        'start-now-confirmation': () => ({ kind: 'start-now-confirmation' }),
        about: () => ({ kind: 'about' }),
        acknowledgements: () => ({ kind: 'acknowledgements' }),
        'commercial-reminder': () => ({ kind: 'commercial-reminder' }),
        'background-close': () => ({ kind: 'background-close' }),
        license: () => ({ kind: 'license' }),
        'mtp-permission': () => ({ kind: 'mtp-permission' }),
    }

    const plan = $derived.by((): RenderPlan => {
        const open = getOpenGalleryDialog()
        if (!open) return null

        const resolved = planResolvers[open.dialogId]?.(open.stateId, open) ?? null
        if (resolved) return resolved

        log.debug('Dialog gallery has no fixture for {dialogId} / {stateId}', {
            dialogId: open.dialogId,
            stateId: open.stateId,
        })
        return null
    })
    /** The plan as last shown, so a closing dialog's portals never read a null plan (see the template). */
    const shownPlan = heldSlot(() => plan)

    /**
     * Restoring a seeded store is STRUCTURAL: the undo is this effect's cleanup,
     * so closing the dialog, swapping to another preview, and unmounting the
     * harness all put the store back. No fixture has to remember, and no preview
     * can leave the app half-seeded.
     *
     * `untrack` matters: `apply()` reads the fields it's about to overwrite, and
     * a tracked read would make the effect depend on its own writes (restore,
     * re-seed, forever).
     */
    $effect(() => {
        if (plan?.kind !== 'store-seeded') return
        const seed = plan.seed
        return untrack(() => seed.apply())
    })

    /**
     * A store-seeded dialog closes through ITS OWN store (Escape, its Cancel
     * button), never through `closeGalleryDialog`, so the gallery would otherwise
     * still believe a preview is up and `+page.svelte` would keep suppressing
     * every global shortcut. `seeded` guards the first pass, where the store is
     * still closed until the effect above runs.
     */
    let seeded = false
    $effect(() => {
        if (plan?.kind !== 'store-seeded') {
            seeded = false
            return
        }
        // Read first, unconditionally: this is the subscription that brings us
        // back when the dialog closes itself.
        const isOpen = plan.seed.isOpen()
        if (isOpen) seeded = true
        else if (seeded) closeGalleryDialog()
    })
</script>

<!--
  Read through `shownPlan`, the plan as last shown: a close nulls the plan, and a portaled
  part (the transfer dialog's `Select`, the card's "More" menu) can re-run before this
  block tears the dialog down (`#lib/ui/DETAILS.md` § "A slot-fed dialog holds its last props").

  Keyed on the plan, so every trigger REMOUNTS rather than re-rendering with new
  props. The disk-backed dialogs start their work in `onMount` (the delete and
  transfer scans), so a reused component would keep the previous state's tally on
  screen next to the new state's file list — a number that's real, but not of what
  you're looking at. Production keys these two dialogs for the same reason
  (`DialogManager.svelte`).
-->
{#key plan}
    {#if plan && shownPlan.current}
        {@const shown = shownPlan.current}
        {#if shown.kind === 'alert'}
            <AlertDialog {...shown.props} onClose={closeGalleryDialog} />
        {:else if shown.kind === 'tell-me-about-this'}
            <AboutThisDialog
                card={shown.card}
                onClose={closeGalleryDialog}
                onGoTo={closeGalleryDialog}
                onAct={closeGalleryDialog}
                onChangeAttributes={closeGalleryDialog}
                onStopVerdict={() => {}}
                aiHintDismissed={shown.aiHintDismissed}
                onDismissAiHint={() => {}}
            />
        {:else if shown.kind === 'about'}
            <AboutWindow onClose={closeGalleryDialog} />
        {:else if shown.kind === 'acknowledgements'}
            <AcknowledgementsDialog onClose={closeGalleryDialog} />
        {:else if shown.kind === 'commercial-reminder'}
            <CommercialReminderModal onClose={closeGalleryDialog} />
        {:else if shown.kind === 'background-close'}
            <!-- Rendered straight from the component, so neither button reaches the backend: no
                 window closes and nothing quits. -->
            <BackgroundCloseDialog onKeepRunning={closeGalleryDialog} onQuit={closeGalleryDialog} />
        {:else if shown.kind === 'expiration'}
            <ExpirationModal {...shown.props} onClose={closeGalleryDialog} />
        {:else if shown.kind === 'update-choice'}
            <UpdateChoiceDialog {...shown.props} onChoose={closeGalleryDialog} onClose={closeGalleryDialog} />
        {:else if shown.kind === 'license'}
            <LicenseKeyDialog onClose={closeGalleryDialog} onSuccess={closeGalleryDialog} />
        {:else if shown.kind === 'extension-change'}
            <ExtensionChangeDialog {...shown.props} onKeepOld={closeGalleryDialog} onUseNew={closeGalleryDialog} />
        {:else if shown.kind === 'rename-conflict'}
            <RenameConflictDialog {...shown.props} onResolve={closeGalleryDialog} />
        {:else if shown.kind === 'archive-password'}
            <UnlockDialog {...shown.props} onSubmit={closeGalleryDialog} onCancel={closeGalleryDialog} />
        {:else if shown.kind === 'transfer-error'}
            <TransferErrorDialog
                {...shown.props}
                onClose={closeGalleryDialog}
                onRetry={closeGalleryDialog}
                onCopyAnyway={closeGalleryDialog}
            />
        {:else if shown.kind === 'server-sign-in'}
            <SignInSheet request={shown.props.request} onDone={closeGalleryDialog} />
        {:else if shown.kind === 'mtp-permission'}
            <MtpPermissionDialog onClose={closeGalleryDialog} onRetry={closeGalleryDialog} />
        {:else if shown.kind === 'ptpcamerad'}
            <PtpcameradDialog {...shown.props} onClose={closeGalleryDialog} onRetry={closeGalleryDialog} />
        {:else if shown.kind === 'move-to-applications'}
            <MoveToApplicationsDialog {...shown.props} onClose={closeGalleryDialog} />
        {:else if shown.kind === 'quit-confirmation'}
            <QuitConfirmationDialog
                {...shown.props}
                onQuit={closeGalleryDialog}
                onUploadAndQuit={closeGalleryDialog}
                onKeepWorking={closeGalleryDialog}
            />
        {:else if shown.kind === 'remote-edit-conflict'}
            <ConflictDialog
                {...shown.props}
                onAnswer={closeGalleryDialog}
                onCompare={closeGalleryDialog}
                onLater={closeGalleryDialog}
            />
        {:else if shown.kind === 'remote-edit-stop'}
            <StopEditDialog
                {...shown.props}
                onUpload={closeGalleryDialog}
                onTrash={closeGalleryDialog}
                onResolve={closeGalleryDialog}
                onKeep={closeGalleryDialog}
            />
        {:else if shown.kind === 'remote-edit-put-back'}
            <PutBackDialog
                {...shown.props}
                onConfirm={closeGalleryDialog}
                onTryAgain={closeGalleryDialog}
                onClose={closeGalleryDialog}
            />
        {:else if shown.kind === 'crash-report'}
            <CrashReportDialog {...shown.props} onClose={closeGalleryDialog} />
        {:else if shown.kind === 'viewer-copy'}
            <ViewerCopyDialogs
                {...shown.props}
                onCancelConfirm={closeGalleryDialog}
                onProceedConfirm={closeGalleryDialog}
                onDismissRefuse={closeGalleryDialog}
                onSaveAs={closeGalleryDialog}
            />
        {:else if shown.kind === 'selection'}
            <SelectionDialog {...shown.props} onCommit={closeGalleryDialog} onClose={closeGalleryDialog} />
        {:else if shown.kind === 'delete'}
            <DeleteDialog {...shown.props} onConfirm={closeGalleryDialog} onCancel={closeGalleryDialog} />
        {:else if shown.kind === 'transfer'}
            <TransferDialog {...shown.props} onConfirm={closeGalleryDialog} onCancel={closeGalleryDialog} />
        {:else if shown.kind === 'mkdir'}
            <NewFolderDialog {...shown.props} initiator="user" onCreated={closeGalleryDialog} onCancel={closeGalleryDialog} />
        {:else if shown.kind === 'mkfile'}
            <NewFileDialog {...shown.props} initiator="user" onCreated={closeGalleryDialog} onCancel={closeGalleryDialog} />
        {:else if shown.kind === 'go-to-path'}
            <GoToPathDialog {...shown.props} getPaneRows={() => null} canSearchFiles onGo={closeGoToPathPreview} onCancel={closeGalleryDialog} onSearchFiles={closeGalleryDialog} />
        {:else if shown.kind === 'transfer-progress'}
            <!-- Starts a real copy on mount, like the app's own: every outcome only closes the preview.
                 With "Keep the progress window open…" on, a completion stays on its done state until closed. -->
            <TransferProgressDialog
                {...shown.props}
                operationType="copy"
                previewId={null}
                sourceVolumeId={DEFAULT_VOLUME_ID}
                destVolumeId={DEFAULT_VOLUME_ID}
                conflictResolution="stop"
                onComplete={(_payload: TransferCompletePayload, view: CompletionView) => {
                    if (!view.keptOpen) closeGalleryDialog()
                }}
                onDoneClosed={closeGalleryDialog}
                onCancelled={closeGalleryDialog}
                onError={closeGalleryDialog}
                onQueue={closeGalleryDialog}
            />
        {:else if shown.kind === 'delete-ai-model'}
            <DeleteAiModelDialog {...shown.props} onConfirm={closeGalleryDialog} onCancel={closeGalleryDialog} />
        {:else if shown.kind === 'forget-memory'}
            <ForgetMemoryDialog {...shown.props} onConfirm={closeGalleryDialog} onCancel={closeGalleryDialog} />
        {:else if shown.kind === 'delete-folder-visits'}
            <DeleteFolderVisitsDialog {...shown.props} onConfirm={closeGalleryDialog} onCancel={closeGalleryDialog} />
        {:else if shown.kind === 'smb-link-consent'}
            <SmbLinkConsentDialog {...shown.props} onAllowed={closeGalleryDialog} onCancel={closeGalleryDialog} />
        {:else if shown.kind === 'open-many-files'}
            <OpenManyDialog {...shown.props} onOpen={closeGalleryDialog} onCancel={closeGalleryDialog} />
        {:else if shown.kind === 'tag-rename'}
            <TagRenameDialog {...shown.props} onConfirm={closeGalleryDialog} onCancel={closeGalleryDialog} />
        {:else if shown.kind === 'delete-all-data'}
            <DeleteAllDataDialog
                {...shown.props}
                onConfirm={closeGalleryDialog}
                onCancel={closeGalleryDialog}
                onQuit={closeGalleryDialog}
            />
        {:else if shown.kind === 'settings-file'}
            <SettingsFileDialog {...shown.props} onConfirm={closeGalleryDialog} onClose={closeGalleryDialog} />
        {:else if shown.kind === 'tool-ask'}
            <ToolAskDialog {...shown.props} onAllow={closeGalleryDialog} onDecline={closeGalleryDialog} />
        {:else if shown.kind === 'start-now-confirmation'}
            <StartNowConfirmDialog onConfirm={closeGalleryDialog} onCancel={closeGalleryDialog} />
        {:else if shown.kind === 'rollback-confirmation'}
            <RollbackConfirmDialog {...shown.props} onConfirm={closeGalleryDialog} onCancel={closeGalleryDialog} />
        {:else if shown.kind === 'sources-gone'}
            <SourcesGoneDialog
                {...shown.props}
                answering={false}
                onContinue={closeGalleryDialog}
                onCancel={closeGalleryDialog}
            />
        {:else if shown.kind === 'locked-sources'}
            <LockedSourcesDialog
                {...shown.props}
                answering={false}
                onMoveAnyway={closeGalleryDialog}
                onSkip={closeGalleryDialog}
                onCancel={closeGalleryDialog}
            />
        {:else if shown.kind === 'unopenable-archive'}
            <UnopenableArchiveDialog
                {...shown.props}
                answering={false}
                onMakeAnyway={closeGalleryDialog}
                onMakeZip={closeGalleryDialog}
                onCancel={closeGalleryDialog}
            />
        {:else if shown.kind === 'undated-originals'}
            <UndatedOriginalsDialog
                {...shown.props}
                answering={false}
                onKeep={closeGalleryDialog}
                onDelete={closeGalleryDialog}
                onDismiss={closeGalleryDialog}
            />
        {:else if shown.kind === 'change-attributes'}
            {@const answer = shown.props.answer}
            <ChangeAttributesDialog
                read={() => (answer === 'reading' ? new Promise<never>(() => {}) : Promise.resolve(answer))}
                onConfirm={closeGalleryDialog}
                onCancel={closeGalleryDialog}
            />
        {/if}
    {/if}
{/key}
