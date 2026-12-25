<script lang="ts">
    /**
     * Settings > Behavior > Opening files: everything that decides what opening a file does.
     *
     * Cards, in page order:
     *   1. **What Enter does** — whether Enter opens every selected file
     *      (`behavior.enterOpensSelection`), then, per archive format, whether Enter browses inside, opens, or
     *      asks (`behavior.archiveEnter.zip` / `.ooxml` / `.bundle`). Registry settings, each
     *      a `SettingRow` + `SettingToggleGroup`, so this file reads, writes, defaults, and
     *      validates nothing of its own. The format list and the matcher behind each id live
     *      in `pane/opening/archive-enter-policy.ts`, pinned to these entries by its parity
     *      test. Under the zip and documents rows, `ArchiveEnterHint` names the live keys that
     *      override the row. Each Enter row is followed by its extension list
     *      (`behavior.archiveExtensions.*`, an `ArchiveExtensionsField`): the three fields share
     *      one controller, since the same extension in two lists is a problem on both.
     *   2. **Apps for file types** — `OpenRulesCard`, Cmdr's own open-with rules (which app a
     *      type opens in). Not registry settings: the backend keeps the list, so the card
     *      owns its frame and gates itself on search (`OpenRulesCard.rows.ts`). A rule on a
     *      type Enter browses says so on its row (`OpenRuleEnterNote`).
     *
     *   3. **Remembered apps** — `SendToCard`, the apps remembered from Open with → Other…, listed first
     *      in that menu (folders included). Backend-owned like the rules, so it owns its frame and
     *      gates itself on search (`SendToCard.rows.ts`).
     *
     * The two stores stay apart (registry settings, `open-with-rules.json`); this page is
     * where both read as one decision per type. Card visibility is section-owned
     * (`anyVisible(shouldShow, ...)`), over the same `shouldShow` that gates each row.
     */
    import SettingsSection from '../components/SettingsSection.svelte'
    import SectionCard from '#lib/ui/SectionCard.svelte'
    import SettingRow from '../components/SettingRow.svelte'
    import SettingToggleGroup from '../components/SettingToggleGroup.svelte'
    import SettingSwitch from '../components/SettingSwitch.svelte'
    import ArchiveEnterHint from './ArchiveEnterHint.svelte'
    import ArchiveExtensionsField from './ArchiveExtensionsField.svelte'
    import { createArchiveExtensionFields } from './archive-extension-fields.svelte'
    import OpenRulesCard from './OpenRulesCard.svelte'
    import SendToCard from './SendToCard.svelte'
    import type { ArchiveEnterSettingId } from '#lib/file-explorer/pane/opening/archive-enter-policy.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { getSettingDefinition } from '#lib/settings/index.js'
    import { createShouldShow, anyVisible } from '#lib/settings/settings-search.js'
    import { ARCHIVE_FORMAT_KEYS } from '#lib/file-explorer/pane/opening/archive-extension-lists.js'
    import { rowExtensions } from '#lib/file-explorer/pane/opening/archive-extension-state.svelte.js'
    import { ARCHIVE_EXTENSIONS_SETTING_IDS } from '#lib/settings/archive-extensions-sync.js'
    import { onDestroy, onMount } from 'svelte'

    interface Props {
        searchQuery: string
    }

    const { searchQuery }: Props = $props()

    // The extension lists are search terms too, so an edit to one re-filters a search in progress.
    const shouldShow = $derived.by(() => {
        for (const row of ARCHIVE_FORMAT_KEYS) rowExtensions(row)
        return createShouldShow(searchQuery)
    })

    const SELECTION_ID = 'behavior.enterOpensSelection'
    const ZIP_ID: ArchiveEnterSettingId = 'behavior.archiveEnter.zip'
    const OOXML_ID: ArchiveEnterSettingId = 'behavior.archiveEnter.ooxml'
    const BUNDLE_ID: ArchiveEnterSettingId = 'behavior.archiveEnter.bundle'

    const emptyDef = { label: '', description: '' }
    const selectionDef = getSettingDefinition(SELECTION_ID) ?? emptyDef
    const zipDef = getSettingDefinition(ZIP_ID) ?? emptyDef
    const ooxmlDef = getSettingDefinition(OOXML_ID) ?? emptyDef
    const bundleDef = getSettingDefinition(BUNDLE_ID) ?? emptyDef

    const ZIP_LIST_ID = ARCHIVE_EXTENSIONS_SETTING_IDS.zip
    const OOXML_LIST_ID = ARCHIVE_EXTENSIONS_SETTING_IDS.ooxml
    const BUNDLE_LIST_ID = ARCHIVE_EXTENSIONS_SETTING_IDS.bundle
    const zipListDef = getSettingDefinition(ZIP_LIST_ID) ?? emptyDef
    const ooxmlListDef = getSettingDefinition(OOXML_LIST_ID) ?? emptyDef
    const bundleListDef = getSettingDefinition(BUNDLE_LIST_ID) ?? emptyDef

    const extensionFields = createArchiveExtensionFields()
    onMount(() => extensionFields.follow())
    // A field the page unmounts under the cursor (a search filtering its row away) gets no blur.
    onDestroy(() => {
        extensionFields.flush()
    })
</script>

<SettingsSection title={tString('settings.section.openingFiles')}>
    {#if anyVisible(shouldShow, SELECTION_ID, ZIP_ID, ZIP_LIST_ID, OOXML_ID, OOXML_LIST_ID, BUNDLE_ID, BUNDLE_LIST_ID)}
        <SectionCard label={tString('settings.openingFiles.card.enter')}>
            {#if shouldShow(SELECTION_ID)}
                <SettingRow
                    id={SELECTION_ID}
                    label={selectionDef.label}
                    description={selectionDef.description}
                    {searchQuery}
                >
                    <SettingSwitch id={SELECTION_ID} />
                </SettingRow>
            {/if}

            {#if shouldShow(ZIP_ID)}
                <SettingRow id={ZIP_ID} label={zipDef.label} description={zipDef.description} {searchQuery}>
                    {#snippet descriptionNote()}<ArchiveEnterHint id={ZIP_ID} />{/snippet}
                    <SettingToggleGroup id={ZIP_ID} />
                </SettingRow>
            {/if}

            {#if shouldShow(ZIP_LIST_ID)}
                <SettingRow id={ZIP_LIST_ID} label={zipListDef.label} description={zipListDef.description} {searchQuery}>
                    <ArchiveExtensionsField row="zip" fields={extensionFields} />
                </SettingRow>
            {/if}

            {#if shouldShow(OOXML_ID)}
                <SettingRow id={OOXML_ID} label={ooxmlDef.label} description={ooxmlDef.description} {searchQuery}>
                    {#snippet descriptionNote()}<ArchiveEnterHint id={OOXML_ID} />{/snippet}
                    <SettingToggleGroup id={OOXML_ID} />
                </SettingRow>
            {/if}

            {#if shouldShow(OOXML_LIST_ID)}
                <SettingRow
                    id={OOXML_LIST_ID}
                    label={ooxmlListDef.label}
                    description={ooxmlListDef.description}
                    {searchQuery}
                >
                    <ArchiveExtensionsField row="ooxml" fields={extensionFields} />
                </SettingRow>
            {/if}

            {#if shouldShow(BUNDLE_ID)}
                <SettingRow id={BUNDLE_ID} label={bundleDef.label} description={bundleDef.description} {searchQuery}>
                    <SettingToggleGroup id={BUNDLE_ID} />
                </SettingRow>
            {/if}

            {#if shouldShow(BUNDLE_LIST_ID)}
                <SettingRow
                    id={BUNDLE_LIST_ID}
                    label={bundleListDef.label}
                    description={bundleListDef.description}
                    {searchQuery}
                >
                    <ArchiveExtensionsField row="bundle" fields={extensionFields} />
                </SettingRow>
            {/if}
        </SectionCard>
    {/if}

    <!-- Owns its own card frame: the rules live in the backend, not the registry. -->
    <OpenRulesCard {searchQuery} />

    <!-- Owns its own card frame too: the list lives in the backend, filled from the Open with menu. -->
    <SendToCard {searchQuery} />
</SettingsSection>
