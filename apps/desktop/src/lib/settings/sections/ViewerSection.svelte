<script lang="ts">
    import SettingsSection from '../components/SettingsSection.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import SettingRow from '../components/SettingRow.svelte'
    import SettingSwitch from '../components/SettingSwitch.svelte'
    import SectionCard from '#lib/ui/SectionCard.svelte'
    import { getSettingDefinition } from '#lib/settings/index.js'
    import { createShouldShow, anyVisible } from '#lib/settings/settings-search.js'

    interface Props {
        searchQuery: string
    }

    const { searchQuery }: Props = $props()

    const shouldShow = $derived(createShouldShow(searchQuery))

    const wordWrapDef = getSettingDefinition('viewer.wordWrap') ?? { label: '', description: '' }
    const textCursorDef = getSettingDefinition('viewer.showTextCursor') ?? { label: '', description: '' }
    const alignChangesDef = getSettingDefinition('compare.alignChanges') ?? { label: '', description: '' }
</script>

<SettingsSection title={tString('settings.section.viewer')}>
    {#if anyVisible(shouldShow, 'viewer.wordWrap', 'viewer.showTextCursor', 'compare.alignChanges')}
        <SectionCard>
            {#if shouldShow('viewer.wordWrap')}
                <SettingRow
                    id="viewer.wordWrap"
                    label={wordWrapDef.label}
                    description={wordWrapDef.description}
                    {searchQuery}
                >
                    <SettingSwitch id="viewer.wordWrap" />
                </SettingRow>
            {/if}
            {#if shouldShow('viewer.showTextCursor')}
                <SettingRow
                    id="viewer.showTextCursor"
                    label={textCursorDef.label}
                    description={textCursorDef.description}
                    {searchQuery}
                >
                    <SettingSwitch id="viewer.showTextCursor" />
                </SettingRow>
            {/if}
            {#if shouldShow('compare.alignChanges')}
                <SettingRow
                    id="compare.alignChanges"
                    label={alignChangesDef.label}
                    description={alignChangesDef.description}
                    {searchQuery}
                >
                    <SettingSwitch id="compare.alignChanges" />
                </SettingRow>
            {/if}
        </SectionCard>
    {/if}
</SettingsSection>
