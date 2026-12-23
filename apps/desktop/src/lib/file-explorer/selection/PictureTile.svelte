<script lang="ts">
    /**
     * A file's picture, for a tile nobody asked to open: a search result, a rename review row.
     *
     * A photo that's only in the cloud shows its type icon with the file list's cloud badge,
     * because loading it would make its provider download the whole original (getcmdr/cmdr#2157).
     * The backend decides that (`mediaIndexThumbnailToken`) and checks again when the picture
     * loads, since the provider can free the file in between: a load that fails asks once why.
     *
     * The caller owns the thumbnail's token: it minted it, so it drops it.
     */
    import { asset } from '$app/paths'
    import type { Snippet } from 'svelte'
    import { getCachedIcon, iconCacheVersion, prefetchIcons } from '#lib/icon-cache.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import type { ImageThumbnail } from '#lib/ipc/bindings.js'
    import { getUseAppIconsForDocuments } from '#lib/settings/reactive-settings.svelte.js'
    import { fileIconId } from '#lib/suggested-ops/suggested-ops-copy.js'
    import { mediaIndexDropThumbnailTokens, mediaIndexThumbnailToken } from '#lib/tauri-commands/index.js'
    import { dependOn } from '#lib/utils/reactivity.js'
    // The `cmdr-media://` URL is built ONLY via the viewer's `mediaUrl` (single source; see
    // `routes/viewer/CLAUDE.md`), so a tile reuses the exact preview origin.
    import { mediaUrl } from '../../../routes/viewer/media-view'
    import { getSyncIconLightPath, getSyncIconPath } from '../views/file-list-utils'

    interface Props {
        /** The file, as the backend takes it. */
        path: string
        /** What the backend can show for it; absent until it answered. */
        thumbnail: ImageThumbnail | undefined
        /** The type icon's size, in pixels, for a photo that's only in the cloud. */
        iconSize: number
        /** The cloud badge's element id, for a control whose own label hides the badge's name. */
        badgeId?: string
        /** What a file with nothing to show gets. */
        fallback: Snippet
    }

    const { path, thumbnail, iconSize, badgeId, fallback }: Props = $props()

    /** The thumbnail, or what a failed load learned instead, until the next one arrives. */
    let shown = $derived(thumbnail)

    async function askWhyItFailed(): Promise<void> {
        const failed = thumbnail
        let why: ImageThumbnail = { type: 'noPicture' }
        try {
            const now = await mediaIndexThumbnailToken(path)
            // Its bytes are here, so the picture is what's wrong: asking again wouldn't help.
            if (now.type === 'picture') await mediaIndexDropThumbnailTokens([now.token])
            else why = now
        } catch {
            // Nothing could say why, so it stays a file with no picture.
        }
        if (thumbnail === failed) shown = why
    }

    const iconId = $derived(fileIconId(path))
    const iconUrl = $derived.by((): string => {
        dependOn($iconCacheVersion)
        return getCachedIcon(iconId) ?? asset('icons/default-file.png')
    })
    $effect(() => {
        if (shown?.type !== 'onlineOnly') return
        // Best-effort: without the icon, the bundled file icon stays.
        prefetchIcons([iconId], getUseAppIconsForDocuments()).catch(() => {})
    })
</script>

{#if shown?.type === 'picture'}
    <!-- Presentational: the tile around it names the file (axe image-redundant-alt). -->
    <img
        class="picture"
        src={mediaUrl(shown.token)}
        alt=""
        loading="lazy"
        draggable="false"
        onerror={() => void askWhyItFailed()}
    />
{:else if shown?.type === 'onlineOnly'}
    <span class="online-only" style:--tile-icon-size={`${String(iconSize)}px`}>
        <img class="type-icon" src={iconUrl} alt="" draggable="false" />
        <picture>
            <source srcset={getSyncIconLightPath('online_only')} media="(prefers-color-scheme: light)" />
            <img
                id={badgeId}
                class="cloud-badge"
                src={getSyncIconPath('online_only')}
                alt={tString('fileExplorer.fileIcon.sync.onlineOnly')}
                draggable="false"
            />
        </picture>
    </span>
{:else}
    {@render fallback()}
{/if}

<style>
    .picture {
        width: 100%;
        height: 100%;
        object-fit: cover;
    }

    .online-only {
        position: relative;
        display: inline-flex;
        width: var(--tile-icon-size);
        height: var(--tile-icon-size);
    }

    .type-icon {
        width: 100%;
        height: 100%;
        object-fit: contain;
    }

    /* The file list's badge, in its corner and close to its share of the icon. */
    .cloud-badge {
        position: absolute;
        bottom: -2px;
        right: -2px;
        width: 55%;
        height: 55%;
    }
</style>
