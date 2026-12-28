<script lang="ts">
    import SectionCard from '#lib/ui/SectionCard.svelte'
    import Icon from '#lib/ui/Icon.svelte'
    import { ICON_COMPONENTS, type IconName } from '#lib/ui/icons/icon-map.js'
    import GlyphGrid from '../GlyphGrid.svelte'

    /** Where each glyph shows up in the app. Derived by grepping `name="<icon>"` call sites. */
    const USAGE: Record<IconName, string> = {
        'app-window': 'Show button on a running operation row in the operation queue, which puts that operation back in the main window\'s progress dialog.',
        archive: 'Archive action on an Ask Cmdr chat row in the sessions panel, and the archived-view toggle.',
        'archive-restore': 'Unarchive action on an archived Ask Cmdr chat row in the sessions panel.',
        'arrow-down': 'Next change button in the compare window’s toolbar.',
        'arrow-left': 'Back button in the onboarding wizard, and a Synchronize folders row that copies to the left.',
        'arrow-right': 'Rename metaphor between the current and new name in the Ask Cmdr bulk-rename review dialog, and a Synchronize folders row that copies to the right.',
        'arrow-up': 'Previous change button in the compare window’s toolbar.',
        'arrow-left-right': 'Swap sides button between the two folder paths in Synchronize folders.',
        bot: 'The status-corner wake indicator while Ask Cmdr is running a conversation it started on its own.',
        bucket: 'Row icon for an S3 bucket in its account’s bucket list: a bucket (`andrsrxn:bucket`, MIT).',
        'chart-no-axes-column': 'The usage-stats row of the onboarding open-beta checklist.',
        check: 'Selected-state check in onboarding cloud-provider rows, the settings checkbox, the select and combobox dropdowns, the breadcrumb volume menu, and the transfer scan-complete marker.',
        'chevron-down': 'Closed-state indicator on the combobox trigger, and the expand toggle in the download toast.',
        'chevron-right': 'Expand toggle for the per-file error list in the transfer error dialog.',
        'chevron-up': 'Collapse toggle in the expanded download toast.',
        'chevrons-up-down': 'macOS pop-up-button chevron stepper on the select trigger.',
        circle: 'Waiting (not-started) step marker in the drive-indexing checklist.',
        'circle-alert': 'Serious-error marker in the error pane, the transfer error dialog, inline error rows, and the SMB share-list error state.',
        'circle-check': 'Done step marker in the drive-indexing checklist, and the "indexed" file-icon image-index overlay.',
        'circle-dashed': 'The "waiting to be indexed" (pending) file-icon image-index overlay.',
        'circle-dot': 'The "some images still pending" folder-icon image-index coverage overlay.',
        'circle-question-mark': 'A Synchronize folders row whose direction is undecided (the person picks one).',
        'circle-pause': 'The Ask Cmdr spend-pause card: a running answer passed its cost threshold and waits for Keep going or Stop. Also a paused index, on the drive status button.',
        'circle-slash': 'The "not included in image search" (excluded) file-icon image-index overlay, and "Turn off indexing for this drive" in the drive status menu.',
        'circle-x': 'Unreachable-host status marker in the network (SMB) browser, and the "could not be indexed" (failed) file-icon image-index overlay. Also a stopped index, on the drive status button.',
        clock: 'An outdated index, on the drive status button (amber), and the timed-out-host status marker in the network (SMB) browser.',
        copy: 'Type marker for a copy operation row in the operation queue window.',
        'database-x': '"Don\'t use the index" toggle in the Search-in popover, an icon without a label.',
        dot: 'A Synchronize folders row the run leaves alone (nothing to do, or skipped).',
        'corner-down-left': 'Back-to-presets button in the settings custom-value input (returns to the preset dropdown).',
        download: 'Download button for the on-device CLIP semantic-search model in the Image search settings card.',
        eject: 'Eject control for removable and network volumes in the volume breadcrumb.',
        ellipsis: 'The Sort by menu button beside the date header in Full view.',
        eye: 'Reveal-password toggle in settings password fields.',
        'eye-off': 'Hide-password toggle in settings password fields.',
        equal: 'A Synchronize folders row that is the same on both sides, and its = show filter.',
        'equal-not': 'The ≠ show filter in Synchronize folders (different, with no newer side).',
        file: 'Fallback file glyph in the search and selection results, and the drag overlay, when no OS icon is available.',
        'file-archive': 'Type marker for a zip-edit (archive_edit) operation row in the operation queue window.',
        'file-plus': 'Type marker for a new-file (create) operation row in the operation queue window.',
        folder:
            'Fallback folder glyph in the search and selection results, the SMB share list, the drag overlay, and the volume-breadcrumb placeholder.',
        'folder-input': 'Type marker for a move operation row in the operation queue window.',
        'folder-open': 'An expanded folder row in the live transfer tree.',
        'folder-plus': 'Type marker for a new-folder (create) operation row in the operation queue window.',
        gauge: 'Slower than it could be, on the drive status button: a share on the OS connection, or a phone on USB 1.',
        'git-branch': 'Git repo branch chip, and the branch portal entry inside a `.git` directory.',
        'git-commit-horizontal': 'Commit portal entry inside a virtual `.git` directory.',
        'git-fork': 'Fallback git portal entry inside a virtual `.git` directory.',
        'grip-vertical': 'Drag handle on a waiting operation row in the operation queue, which drags it to another place in line.',
        globe: 'Network volume marker in the volume breadcrumb (volume row and placeholder).',
        heart: 'The "Like Cmdr on AlternativeTo" row of the onboarding open-beta checklist.',
        history: 'The "Browse snapshots" row a restic backup repository shows in its folder.',
        hourglass:
            'Pending recursive-size indicator in the file lists and selection info, and the drive-indexing status indicator.',
        house: 'The delete dialog’s refusal to delete the person’s own home folder, or a folder holding it.',
        info: 'The drive status button while nothing needs the person, the restricted-path marker in the volume breadcrumb and file lists, and the info banner in the transfer error dialog.',
        key: 'A server whose key changed, on the drive status button, and the forget-saved-password button in the SMB share-list header.',
        link: 'Symlink badge overlaid on a file or folder icon when the entry is a symlink.',
        list: 'Queue button on the transfer progress dialog (send the transfer to the background, managed in the queue window).',
        'list-checks': 'The "Select" row of the with-AI / without-AI comparison table on the onboarding AI step.',
        lock: 'Pinned-tab marker in the tab bar, the read-only-volume indicator in the breadcrumb, and the SMB login-form lock.',
        mail: 'The email row of the onboarding open-beta checklist.',
        menu: "The main-menu button off macOS: GNOME's main menu, and the stand-in for a menu bar the user hid.",
        'messages-square': 'Opens the Ask Cmdr sessions panel (past chats) from the rail header.',
        monitor: 'System theme-mode toggle option.',
        'monitor-filled':
            'Row icon for an SMB server in the Servers list, in the accent color (`--color-server-icon`): a monitor with a filled screen, like macOS draws one.',
        moon: 'Dark theme-mode toggle option.',
        'more-horizontal': 'Row actions menu trigger in the search and selection results.',
        'package-badge':
            'Full-color badge at the bottom-right of a document or app package’s file icon (`.docx`, `.epub`, `.jar`, `.apk`, …): a taped box (`iconoven:package`, MIT), its tooltip naming the key that opens it as a folder.',
        paperclip: 'The "ask about selection" attach button in the Ask Cmdr composer, and its drag-to-attach drop hint.',
        pause: 'Pause control on an operation queue row and the progress dialog (pauses that transfer in place).',
        pencil: 'Type marker for a rename operation row in the operation queue window.',
        pin: 'The "Pin to switcher" row action on a saved server, in the volume switcher row\'s submenu and the Servers list\'s row menu.',
        'pin-off': 'The "Unpin" row action on a pinned server, in the volume switcher row\'s submenu and the Servers list\'s row menu.',
        play: 'Resume control on a paused operation queue row and the progress dialog (resumes the operation).',
        plus: 'New-tab button at the right end of each pane\'s tab bar.',
        'refresh-cw': 'Queue row of a synchronize run (two-way copy plus deletes).',
        'rotate-ccw': 'Reset-to-default button on a settings row.',
        'rotate-cw': 'Retry control for a timed-out volume refresh in the volume breadcrumb, and the "changed since indexing" (stale) file-icon image-index overlay.',
        search: 'Search-field leading icon in the settings sidebar and the shared query bar, and "Turn on indexing for this drive" in the drive status menu.',
        'search-slash': 'Indexing is off, on the drive status button.',
        server: 'Row icon for an SFTP or WebDAV server in the Servers list, and a favorite on a share or server in the favorites menu when the folder has no icon of its own.',
        settings: 'View options button (a gear) in the compare window’s toolbar.',
        'shield-check': 'Privacy-reassurance banner in the onboarding AI step.',
        'shield-off': 'Privacy-warning banner in the onboarding AI step.',
        smartphone: 'A favorite on a phone (MTP or ADB) in the favorites menu, when the folder has no icon of its own.',
        sparkles: 'AI-suggestion marker in the onboarding AI step, and the Ask Cmdr rail header and empty state.',
        square: 'Stop button in the Ask Cmdr composer while the assistant is answering.',
        star: 'The "Star the repo on GitHub" row of the onboarding open-beta checklist.',
        'star-off': 'The "Remove from favorites" row action in a favorite\'s submenu in the favorites menu.',
        sun: 'Light theme-mode toggle option.',
        tag: 'Tag portal entry inside a virtual `.git` directory.',
        'trash-2': 'Type marker for a delete or trash operation row in the operation queue window.',
        'triangle-alert':
            'Warning marker in the delete and transfer dialogs, the onboarding AI step, unreachable tabs, the Advanced and Keyboard-shortcuts settings banners, the MTP connection error, and the SMB login form. Also the status-corner wake indicator when Ask Cmdr is allowed to watch but a gate (Full Disk Access, or a provider) still stands in the way.',
        unplug: 'Disconnect control on a server row in the volume switcher, where a removable drive shows Eject, and a server Cmdr can’t connect to, on the drive status button.',
        user: 'The "Sign in as…" button in an SMB server’s share list header, and a server that signed the person out, on the drive status button.',
        x: 'Clear-field button in the go-to-path dialog, and the dismiss button on toasts, and a Synchronize folders row that deletes on one side.',
        'zip-badge':
            'Full-color badge at the bottom-right of an archive’s file icon (zip, 7z, RAR, tar, and a confirmed self-extracting `.exe`): a zipped file (`andrsrxn:zip`, MIT), its tooltip naming the key that opens it as a folder.',
        zap: '"Connect directly" in the drive status menu and an SMB share\'s volume-switcher submenu, while the share is on the OS connection.',
    }

    interface IconEntry {
        id: IconName
        caption: string
        usage: string
    }

    const items: IconEntry[] = (Object.keys(ICON_COMPONENTS) as IconName[]).map((name) => ({
        id: name,
        caption: name,
        usage: USAGE[name],
    }))
</script>

<SectionCard id="graphics-icons" label="Icons">
    <GlyphGrid {items}>
        {#snippet intro()}
            Inline glyphs rendered through <code>Icon</code>, from the shared registry in
            <code>lib/ui/icons/icon-map.ts</code>. They inherit <code>currentColor</code>, so each one tints to its
            surrounding text. Shown at a uniform 24px review size.
        {/snippet}
        {#snippet glyph(item: IconEntry)}
            <Icon name={item.id} size={24} aria-hidden="true" />
        {/snippet}
    </GlyphGrid>
</SectionCard>

<style>
    code {
        font-family: var(--font-mono);
    }
</style>
