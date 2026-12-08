<script lang="ts">
    /**
     * Settings > Behavior > Opening files: everything that decides what opening a file does.
     *
     * Cards, in page order:
     *   1. **What Enter does** — per archive format, whether Enter browses inside, opens, or
     *      asks (`behavior.archiveEnter.zip` / `.ooxml` / `.bundle`). Registry settings, each
     *      a `SettingRow` + `SettingToggleGroup`, so this file reads, writes, defaults, and
     *      validates nothing of its own. The format list and the matcher behind each id live
     *      in `pane/opening/archive-enter-policy.ts`, pinned to these entries by its parity
     *      test. Under the zip and documents rows, `ArchiveEnterHint` names the live keys that
     *      override the row.
     *   2. **Apps for file types** — `OpenRulesCard`, Cmdr's own open-with rules (which app a
     *      type opens in). Not registry settings: the backend keeps the list, so the card
     *      owns its frame and gates itself on search (`OpenRulesCard.rows.ts`). A rule on a
     *      type Enter browses says so on its row (`OpenRuleEnterNote`).
     *
     *   3. **Send to** — `SendToCard`, the apps remembered from Open with → Other…, listed first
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
    import ArchiveEnterHint from './ArchiveEnterHint.svelte'
    import OpenRulesCard from './OpenRulesCard.svelte'
    import SendToCard from './SendToCard.svelte'
    import type { ArchiveEnterSettingId } from '#lib/file-explorer/pane/opening/archive-enter-policy.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { getSettingDefinition } from '#lib/settings/index.js'
    import { createShouldShow, anyVisible } from '#lib/settings/settings-search.js'

    interface Props {
        searchQuery: string
    }

    const { searchQuery }: Props = $props()

    const shouldShow = $derived(createShouldShow(searchQuery))

    const ZIP_ID: ArchiveEnterSettingId = 'behavior.archiveEnter.zip'
    const OOXML_ID: ArchiveEnterSettingId = 'behavior.archiveEnter.ooxml'
    const BUNDLE_ID: ArchiveEnterSettingId = 'behavior.archiveEnter.bundle'

    const emptyDef = { label: '', description: '' }
    const zipDef = getSettingDefinition(ZIP_ID) ?? emptyDef
    const ooxmlDef = getSettingDefinition(OOXML_ID) ?? emptyDef
    const bundleDef = getSettingDefinition(BUNDLE_ID) ?? emptyDef
</script>

<SettingsSection title={tString('settings.section.openingFiles')}>
    {#if anyVisible(shouldShow, ZIP_ID, OOXML_ID, BUNDLE_ID)}
        <SectionCard label={tString('settings.openingFiles.card.enter')}>
            {#if shouldShow(ZIP_ID)}
                <SettingRow id={ZIP_ID} label={zipDef.label} description={zipDef.description} {searchQuery}>
                    {#snippet descriptionNote()}<ArchiveEnterHint id={ZIP_ID} />{/snippet}
                    <SettingToggleGroup id={ZIP_ID} />
                </SettingRow>
            {/if}

            {#if shouldShow(OOXML_ID)}
                <SettingRow id={OOXML_ID} label={ooxmlDef.label} description={ooxmlDef.description} {searchQuery}>
                    {#snippet descriptionNote()}<ArchiveEnterHint id={OOXML_ID} />{/snippet}
                    <SettingToggleGroup id={OOXML_ID} />
                </SettingRow>
            {/if}

            {#if shouldShow(BUNDLE_ID)}
                <SettingRow id={BUNDLE_ID} label={bundleDef.label} description={bundleDef.description} {searchQuery}>
                    <SettingToggleGroup id={BUNDLE_ID} />
                </SettingRow>
            {/if}
        </SectionCard>
    {/if}

    <!-- Owns its own card frame: the rules live in the backend, not the registry. -->
    <OpenRulesCard {searchQuery} />

    <!-- Owns its own card frame too: the list lives in the backend, filled from the Open with menu. -->
    <SendToCard {searchQuery} />
</SettingsSection>
