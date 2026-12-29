<script lang="ts">
    /**
     * Settings > Behavior > Navigation & file ops.
     *
     * Cards, in page order:
     *   1. **Navigation** — the `behavior.doubleClickPaneNavigatesToParent` switch
     *      (double-click the empty pane background to go up one folder), what typing
     *      in a pane does (`fileExplorer.typeToJump.mode`: jump or filter), and
     *      whether Space works out a folder's size as it selects it
     *      (`listing.spaceCalculatesFolderSize`).
     *   2. **File operations** — the file-extension-change confirmation radio, what
     *      ⌘V does with non-file clipboard content, whether to skip the OS's junk
     *      files (`fileOperations.osJunkFiles`, what the copy, move, and compress
     *      dialog's toggle starts from), what happens to the originals a move leaves on
     *      a device without dates (`fileOperations.undatedOriginals`), the switch that skips the
     *      copy/move/trash confirmations, whether Delete uses the trash at all
     *      (`fileOperations.useTrash`), and the copy/move dialog's starting "files
     *      already exist" choice (`fileOperations.defaultConflictPolicy`, which the
     *      dialog's "Remember this choice" box also sets). The conflict-preview and progress tuning settings live in
     *      Advanced (their single home); this page holds only its own settings,
     *      never a mirror.
     *   3. **Text editor** — which app F4 opens files in (`TextEditorSelect`).
     *   4. **Terminal** — which app "Open terminal here" launches
     *      (`TerminalAppSelect`). Both rows read their options off this Mac, so
     *      neither is `SettingSelect`, and each card renders only where its capability holds
     *      (`textEditorChoice`, `openTerminalHere`): their settings carry it as `needsCapability`, so search agrees.
     *   5. **Show in Finder** — `RevealHandlerCard`, whose switch is backed by a
     *      macOS preference rather than the registry, so it owns its own card
     *      and gates it on search itself (`RevealHandlerCard.rows.ts`). Its own
     *      doc comment says why.
     *   6. **Operation log** — the recording switch (`operationLog.enabled`) and
     *      the retention limits (`operationLog.maxAge` / `operationLog.maxSize`)
     *      for the file-operation history and undo log.
     *
     * Cmdr's own open-with rules live on the Opening files page (`OpeningFilesSection.svelte`).
     *
     * Card visibility is section-owned: each `SectionCard` frame is wrapped in
     * `{#if anyVisible(shouldShow, ...ids)}` over the SAME `shouldShow` predicate
     * that gates each row, so an all-filtered-out card hides its frame too (no
     * empty cards under search).
     */
    import SettingsSection from '../components/SettingsSection.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import SettingRow from '../components/SettingRow.svelte'
    import SettingSwitch from '../components/SettingSwitch.svelte'
    import SettingToggleGroup from '../components/SettingToggleGroup.svelte'
    import SettingSelect from '../components/SettingSelect.svelte'
    import TextEditorSelect from './TextEditorSelect.svelte'
    import TerminalAppSelect from './TerminalAppSelect.svelte'
    import FinderExtensionCard from './FinderExtensionCard.svelte'
    import RevealHandlerCard from './RevealHandlerCard.svelte'
    import SectionCard from '#lib/ui/SectionCard.svelte'
    import { getSettingDefinition } from '#lib/settings/index.js'
    import { createShouldShow, anyVisible } from '#lib/settings/settings-search.js'
    import { hasCapability } from '#lib/platform/index.js'
    import { confirmDialog } from '#lib/utils/confirm-dialog.js'

    interface Props {
        searchQuery: string
    }

    const { searchQuery }: Props = $props()

    const shouldShow = $derived(createShouldShow(searchQuery))

    // The text editor and terminal rows speak macOS's vocabulary (LaunchServices
    // bundle ids); elsewhere F4 keeps the OS default and there's no terminal table.
    const offersTextEditorChoice = hasCapability('textEditorChoice')
    const offersOpenTerminalHere = hasCapability('openTerminalHere')

    const defaultDef = { label: '', description: '', disabled: false, disabledReason: '' }
    const doubleClickDef = getSettingDefinition('behavior.doubleClickPaneNavigatesToParent') ?? defaultDef
    const typeModeDef = getSettingDefinition('fileExplorer.typeToJump.mode') ?? defaultDef
    const spaceSizeDef = getSettingDefinition('listing.spaceCalculatesFolderSize') ?? defaultDef
    const extensionChangesDef = getSettingDefinition('fileOperations.allowFileExtensionChanges') ?? defaultDef
    const pasteAsFileDef = getSettingDefinition('fileOperations.pasteClipboardAsFile') ?? defaultDef
    const osJunkFilesDef = getSettingDefinition('fileOperations.osJunkFiles') ?? defaultDef
    const undatedOriginalsDef = getSettingDefinition('fileOperations.undatedOriginals') ?? defaultDef
    const skipConfirmationDef = getSettingDefinition('fileOperations.skipConfirmation') ?? defaultDef
    const runInBackgroundDef = getSettingDefinition('fileOperations.runInBackground') ?? defaultDef
    const useTrashDef = getSettingDefinition('fileOperations.useTrash') ?? defaultDef
    const conflictPolicyDef = getSettingDefinition('fileOperations.defaultConflictPolicy') ?? defaultDef
    const keepProgressOpenDef = getSettingDefinition('fileOperations.keepProgressOpenWhenDone') ?? defaultDef
    const textEditorAppDef = getSettingDefinition('behavior.textEditorApp') ?? defaultDef
    const openTerminalHereAppDef = getSettingDefinition('behavior.openTerminalHereApp') ?? defaultDef
    const operationLogEnabledDef = getSettingDefinition('operationLog.enabled') ?? defaultDef
    const operationLogMaxAgeDef = getSettingDefinition('operationLog.maxAge') ?? defaultDef
    const operationLogMaxSizeDef = getSettingDefinition('operationLog.maxSize') ?? defaultDef

    /** Turning the trash off makes every later Delete one nothing undoes, so it asks first. Back on is always safe. */
    async function confirmTrashChange(usesTrash: boolean): Promise<boolean> {
        if (usesTrash) return true
        return confirmDialog(
            tString('settings.fileOperations.useTrash.turnOffConfirm'),
            tString('settings.fileOperations.useTrash.turnOffConfirmTitle'),
            tString('settings.fileOperations.useTrash.turnOffConfirmButton'),
        )
    }
</script>

<SettingsSection title={tString('settings.section.navigationAndFileOps')}>
    {#if anyVisible(shouldShow, 'behavior.doubleClickPaneNavigatesToParent', 'fileExplorer.typeToJump.mode', 'listing.spaceCalculatesFolderSize')}
        <SectionCard label={tString('settings.navigationAndFileOps.card.navigation')}>
            {#if shouldShow('behavior.doubleClickPaneNavigatesToParent')}
                <SettingRow
                    id="behavior.doubleClickPaneNavigatesToParent"
                    label={doubleClickDef.label}
                    description={doubleClickDef.description}
                    {searchQuery}
                >
                    <SettingSwitch id="behavior.doubleClickPaneNavigatesToParent" />
                </SettingRow>
            {/if}
            {#if shouldShow('fileExplorer.typeToJump.mode')}
                <SettingRow
                    id="fileExplorer.typeToJump.mode"
                    label={typeModeDef.label}
                    description={typeModeDef.description}
                    {searchQuery}
                >
                    <SettingToggleGroup id="fileExplorer.typeToJump.mode" />
                </SettingRow>
            {/if}
            {#if shouldShow('listing.spaceCalculatesFolderSize')}
                <SettingRow
                    id="listing.spaceCalculatesFolderSize"
                    label={spaceSizeDef.label}
                    description={spaceSizeDef.description}
                    {searchQuery}
                >
                    <SettingSwitch id="listing.spaceCalculatesFolderSize" />
                </SettingRow>
            {/if}
        </SectionCard>
    {/if}

    {#if anyVisible(
        shouldShow,
        'fileOperations.allowFileExtensionChanges',
        'fileOperations.pasteClipboardAsFile',
        'fileOperations.osJunkFiles',
        'fileOperations.undatedOriginals',
        'fileOperations.skipConfirmation',
        'fileOperations.runInBackground',
        'fileOperations.useTrash',
        'fileOperations.defaultConflictPolicy',
        'fileOperations.keepProgressOpenWhenDone',
    )}
        <SectionCard label={tString('settings.navigationAndFileOps.card.fileOperations')}>
            {#if shouldShow('fileOperations.allowFileExtensionChanges')}
                <SettingRow
                    id="fileOperations.allowFileExtensionChanges"
                    label={extensionChangesDef.label}
                    description={extensionChangesDef.description}
                    {searchQuery}
                >
                    <SettingToggleGroup id="fileOperations.allowFileExtensionChanges" />
                </SettingRow>
            {/if}
            {#if shouldShow('fileOperations.pasteClipboardAsFile')}
                <SettingRow
                    id="fileOperations.pasteClipboardAsFile"
                    label={pasteAsFileDef.label}
                    description={pasteAsFileDef.description}
                    {searchQuery}
                >
                    <SettingToggleGroup id="fileOperations.pasteClipboardAsFile" />
                </SettingRow>
            {/if}
            {#if shouldShow('fileOperations.osJunkFiles')}
                <SettingRow
                    id="fileOperations.osJunkFiles"
                    label={osJunkFilesDef.label}
                    description={osJunkFilesDef.description}
                    {searchQuery}
                >
                    <SettingToggleGroup id="fileOperations.osJunkFiles" />
                </SettingRow>
            {/if}
            {#if shouldShow('fileOperations.undatedOriginals')}
                <SettingRow
                    id="fileOperations.undatedOriginals"
                    label={undatedOriginalsDef.label}
                    description={undatedOriginalsDef.description}
                    {searchQuery}
                >
                    <SettingToggleGroup id="fileOperations.undatedOriginals" />
                </SettingRow>
            {/if}
            {#if shouldShow('fileOperations.skipConfirmation')}
                <SettingRow
                    id="fileOperations.skipConfirmation"
                    label={skipConfirmationDef.label}
                    description={skipConfirmationDef.description}
                    {searchQuery}
                >
                    <SettingSwitch id="fileOperations.skipConfirmation" />
                </SettingRow>
            {/if}
            {#if shouldShow('fileOperations.runInBackground')}
                <SettingRow
                    id="fileOperations.runInBackground"
                    label={runInBackgroundDef.label}
                    description={runInBackgroundDef.description}
                    {searchQuery}
                >
                    <SettingSwitch id="fileOperations.runInBackground" />
                </SettingRow>
            {/if}
            {#if shouldShow('fileOperations.useTrash')}
                <SettingRow
                    id="fileOperations.useTrash"
                    label={useTrashDef.label}
                    description={useTrashDef.description}
                    {searchQuery}
                >
                    <SettingSwitch id="fileOperations.useTrash" confirmChange={confirmTrashChange} />
                </SettingRow>
            {/if}
            {#if shouldShow('fileOperations.defaultConflictPolicy')}
                <SettingRow
                    id="fileOperations.defaultConflictPolicy"
                    label={conflictPolicyDef.label}
                    description={conflictPolicyDef.description}
                    {searchQuery}
                >
                    <SettingSelect id="fileOperations.defaultConflictPolicy" />
                </SettingRow>
            {/if}
            {#if shouldShow('fileOperations.keepProgressOpenWhenDone')}
                <SettingRow
                    id="fileOperations.keepProgressOpenWhenDone"
                    label={keepProgressOpenDef.label}
                    description={keepProgressOpenDef.description}
                    {searchQuery}
                >
                    <SettingSwitch id="fileOperations.keepProgressOpenWhenDone" />
                </SettingRow>
            {/if}
        </SectionCard>
    {/if}

    {#if offersTextEditorChoice && anyVisible(shouldShow, 'behavior.textEditorApp')}
        <SectionCard label={tString('settings.navigationAndFileOps.card.textEditor')}>
            {#if shouldShow('behavior.textEditorApp')}
                <SettingRow
                    id="behavior.textEditorApp"
                    label={textEditorAppDef.label}
                    description={textEditorAppDef.description}
                    {searchQuery}
                >
                    <TextEditorSelect ariaLabel={textEditorAppDef.label} />
                </SettingRow>
            {/if}
        </SectionCard>
    {/if}

    {#if offersOpenTerminalHere && anyVisible(shouldShow, 'behavior.openTerminalHereApp')}
        <SectionCard label={tString('settings.navigationAndFileOps.card.terminal')}>
            {#if shouldShow('behavior.openTerminalHereApp')}
                <SettingRow
                    id="behavior.openTerminalHereApp"
                    label={openTerminalHereAppDef.label}
                    description={openTerminalHereAppDef.description}
                    {searchQuery}
                >
                    <TerminalAppSelect ariaLabel={openTerminalHereAppDef.label} />
                </SettingRow>
            {/if}
        </SectionCard>
    {/if}

    <!-- Owns its own card frame: its state comes from macOS, not the registry, so
         only it can tell whether there's anything to render. -->
    <RevealHandlerCard {searchQuery} />
    <FinderExtensionCard {searchQuery} />

    {#if anyVisible(shouldShow, 'operationLog.enabled', 'operationLog.maxAge', 'operationLog.maxSize')}
        <SectionCard label={tString('settings.navigationAndFileOps.card.operationLog')}>
            <p class="operation-log-intro">{tString('settings.operationLog.intro')}</p>

            {#if shouldShow('operationLog.enabled')}
                <SettingRow
                    id="operationLog.enabled"
                    label={operationLogEnabledDef.label}
                    description={operationLogEnabledDef.description}
                    {searchQuery}
                >
                    <SettingSwitch id="operationLog.enabled" />
                </SettingRow>
            {/if}

            {#if shouldShow('operationLog.maxAge')}
                <SettingRow
                    id="operationLog.maxAge"
                    label={operationLogMaxAgeDef.label}
                    description={operationLogMaxAgeDef.description}
                    {searchQuery}
                >
                    <SettingSelect id="operationLog.maxAge" />
                </SettingRow>
            {/if}

            {#if shouldShow('operationLog.maxSize')}
                <SettingRow
                    id="operationLog.maxSize"
                    label={operationLogMaxSizeDef.label}
                    description={operationLogMaxSizeDef.description}
                    {searchQuery}
                >
                    <SettingSelect id="operationLog.maxSize" />
                </SettingRow>
            {/if}
        </SectionCard>
    {/if}
</SettingsSection>

<style>
    .operation-log-intro {
        margin: 0 0 var(--spacing-md);
        color: var(--color-text-secondary);
    }
</style>
