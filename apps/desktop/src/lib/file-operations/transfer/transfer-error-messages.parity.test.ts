/**
 * Byte-for-byte parity net for the write-error copy.
 *
 * `getUserFriendlyMessage` pulls its title/message/suggestion from the
 * `errors.write.*` catalog (via `getMessage`, raw lookup, no ICU) instead of
 * inline literals. Verb-dependent fields select a per-operation key variant
 * (`<field>.copy` / `.move` / `.compress` / `.delete` / `.trash`), so each language phrases
 * each operation naturally. This test pins the FULL rendered output — every
 * variant, with each verb-dependent field exercised across its operations, plus
 * the platform/op branches — to the exact English. `TransferErrorDialog` /
 * `FallbackErrorContent` render exactly this output, so pinning it here pins the
 * dialog.
 *
 * The expected strings below are written out independently of the catalog; if a
 * catalog edit drifts the rendered copy, this fails.
 * (`transfer-error-messages.test.ts` covers the same factory with partial /
 * structural assertions; this is the exhaustive full-string net.)
 */
import { describe, expect, it, vi, onTestFinished } from 'vitest'
import { withPlatform } from '#lib/platform/test-platform.js'
import { getUserFriendlyMessage } from './transfer-error-messages'
import type { FriendlyErrorMessage } from './transfer-error-messages'
import type { WriteOperationError, TransferOperationType } from '#lib/file-explorer/types.js'
import { colorizeSize } from '#lib/file-explorer/selection/selection-info-utils.js'
import { formatByteSizeTiered, formatDuration, seconds } from '#lib/units/index.js'

// The insufficient_space message interpolates colorized, formatted sizes. Those
// helpers are NOT part of the migrated copy (only the template moved), so derive
// the expected interpolations from them rather than hardcoding their HTML.
const REQUIRED = 1073741824
const AVAILABLE = 536870912
const requiredSize = colorizeSize(formatByteSizeTiered(REQUIRED))
const availableSize = colorizeSize(formatByteSizeTiered(AVAILABLE))

// files_too_large_for_filesystem also interpolates colorized, formatted sizes.
const FAT_MAX = 4294967295
const BIG_FILE = 5368709120
const fatMaxSize = colorizeSize(formatByteSizeTiered(FAT_MAX))
const bigFileSize = colorizeSize(formatByteSizeTiered(BIG_FILE))

// server_connection_lost interpolates the wait, formatted by the one duration
// formatter: derived like the sizes above, since only the template is copy.
const fifteenMinutes = formatDuration(seconds(900))

// `trash_not_supported` interpolates the live `file.deletePermanently` binding.
// Pin it so the suggestion is deterministic across platforms.
vi.mock('#lib/shortcuts/index.js', async (orig) => {
  const actual = await orig<typeof import('#lib/shortcuts/index.js')>()
  return { ...actual, getLiveShortcuts: (id: string) => (id === 'file.deletePermanently' ? ['⇧F8'] : []) }
})
/** Runs the rest of the current test on macOS or, with `false`, off it. */
function setMacOS(isMac: boolean) {
  onTestFinished(withPlatform(isMac ? 'macos' : 'linux'))
}

interface Case {
  name: string
  error: WriteOperationError
  op?: TransferOperationType
  /** The OS the case runs on: macOS unless `false`. */
  mac?: boolean
  expected: FriendlyErrorMessage
}

const cases: Case[] = [
  {
    name: 'source_not_found (copy)',
    error: { type: 'source_not_found', path: '/p' },
    expected: {
      title: 'Couldn’t find the file',
      message: 'The file or folder you tried to copy no longer exists.',
      suggestion: 'It may have been moved, renamed, or deleted. Try refreshing the file list.',
    },
  },
  {
    name: 'source_already_at_destination (move)',
    error: {
      type: 'source_already_at_destination',
      path: '/nas/photos/inbox',
      destination: '/nas/photos/2026/inbox',
    },
    op: 'move',
    expected: {
      title: 'Already moved',
      message:
        '“inbox” isn’t in its old folder anymore, and “/nas/photos/2026/inbox” already exists. An earlier move most likely finished, even though Cmdr couldn’t confirm it at the time.',
      suggestion: 'Open the destination to check it’s what you expect. Cmdr didn’t change anything this time.',
    },
  },
  {
    name: 'source_not_found (trash)',
    error: { type: 'source_not_found', path: '/p' },
    op: 'trash',
    expected: {
      title: 'Couldn’t find the file',
      message: 'The file or folder you tried to move to trash no longer exists.',
      suggestion: 'It may have been moved, renamed, or deleted. Try refreshing the file list.',
    },
  },
  {
    // The wording here is the whole point of the variant: it must read as a
    // DESTINATION problem and promise the originals are fine. Reported as a
    // missing source (which it was until this variant existed), the same
    // failure reads as data loss.
    name: 'destination_not_found (copy)',
    error: { type: 'destination_not_found', path: '/photos' },
    expected: {
      title: 'Couldn’t find the destination folder',
      message:
        'The folder you’re copying into isn’t there anymore, so there was nowhere to put your files. The originals are untouched.',
      suggestion:
        'It may have been renamed or removed, or the drive may have disconnected. Pick another destination, or open the folder again and retry.',
    },
  },
  {
    name: 'destination_not_found (move)',
    error: { type: 'destination_not_found', path: '/photos' },
    op: 'move',
    expected: {
      title: 'Couldn’t find the destination folder',
      message:
        'The folder you’re moving into isn’t there anymore, so there was nowhere to put your files. The originals are untouched.',
      suggestion:
        'It may have been renamed or removed, or the drive may have disconnected. Pick another destination, or open the folder again and retry.',
    },
  },
  {
    // One sentence for copy and move: the refusal comes before either writes.
    // It has to name the FILE, which is often not the folder the user typed.
    name: 'destination_not_a_folder',
    error: { type: 'destination_not_a_folder', path: '/photos/2026' },
    op: 'move',
    expected: {
      title: 'A file is in the way',
      message:
        'Cmdr couldn’t create the destination folder, because there’s a file at “/photos/2026”, where a folder needs to be. Nothing was written, and the originals are untouched.',
      suggestion: 'Pick another destination, or rename or move that file and try again.',
    },
  },
  {
    name: 'destination_exists',
    error: { type: 'destination_exists', path: '/p' },
    expected: {
      title: 'Name already taken',
      message: 'There’s already something at “/p”. Cmdr left it alone, and your originals are untouched.',
      suggestion: 'Try again, or choose a different name or location.',
    },
  },
  {
    // A folder may be half moved by then, so no word that every original is where it was.
    name: 'destination_exists (move)',
    error: { type: 'destination_exists', path: '/p' },
    op: 'move',
    expected: {
      title: 'Name already taken',
      message:
        'There’s already something at “/p”. Cmdr left it alone, and whatever hasn’t moved yet is still in its old place.',
      suggestion: 'Try again, or choose a different name or location.',
    },
  },
  {
    name: 'destination_exists (delete)',
    error: { type: 'destination_exists', path: '/p' },
    op: 'delete',
    expected: {
      title: 'Name already taken',
      message: 'There’s already something at “/p”, and Cmdr left it alone.',
      suggestion: 'Try again, or choose a different name or location.',
    },
  },
  {
    name: 'destination_inside_source (move)',
    error: { type: 'destination_inside_source', source: '/a', destination: '/a/b' },
    op: 'move',
    expected: {
      title: 'Can’t move a folder into itself',
      message: 'You’re trying to move a folder into one of its own subfolders.',
      suggestion: 'Choose a destination outside of the folder you are moving.',
    },
  },
  {
    name: 'duplicate_source_names (move)',
    error: { type: 'duplicate_source_names', name: 'invoices', first: '/a/invoices', second: '/b/invoices' },
    op: 'move',
    expected: {
      title: 'Two items have the same name',
      message:
        'You picked two items called invoices, so they’d both land in the same spot: /a/invoices and /b/invoices.',
      suggestion: 'Move them one at a time, or rename one first.',
    },
  },
  {
    name: 'duplicate_source_names (copy)',
    error: { type: 'duplicate_source_names', name: 'invoices', first: '/a/invoices', second: '/b/invoices' },
    op: 'copy',
    expected: {
      title: 'Two items have the same name',
      message:
        'You picked two items called invoices, so they’d both land in the same spot: /a/invoices and /b/invoices.',
      suggestion: 'Copy them one at a time, or rename one first.',
    },
  },
  ...(
    [
      [
        'notASource',
        'One of the new names is for /d/ghost.pdf, which isn’t part of this suggestion, so nothing started.',
        'Ask the agent to suggest it again.',
      ],
      [
        'sameName',
        'Two items would end up as /d/ghost.pdf. Many disks treat those as one name, so one would replace the other.',
        'Ask the agent for a different name for each item.',
      ],
      [
        'ontoASource',
        'An item would land as /d/ghost.pdf, which is another item in this same suggestion, and replace it.',
        'Ask the agent for names that don’t match the items being moved or copied.',
      ],
      [
        'alreadyInDestination',
        '/d/ghost.pdf is already in the destination folder, so giving it a new name there is a rename.',
        'Rename the items already in that folder, then move or copy the rest.',
      ],
      [
        'routeCannotName',
        'Cmdr can’t give each item its own name on the way into or out of a zip archive, so nothing went to /d/ghost.pdf.',
        'Move or copy them under their own names, then rename them there.',
      ],
    ] as const
  ).map(([reason, message, suggestion]) => ({
    name: `named_leaves_refused (${reason})`,
    error: { type: 'named_leaves_refused' as const, path: '/d/ghost.pdf', reason },
    op: 'move' as const,
    expected: { title: 'These new names can’t be used', message, suggestion },
  })),
  {
    name: 'sources_span_volumes',
    error: { type: 'sources_span_volumes', path: '/r/Browse snapshots' },
    op: 'copy',
    expected: {
      title: 'Part of your selection is inside a backup, archive, or git history',
      message:
        '/r/Browse snapshots is inside a backup’s snapshots, an archive, or a repository’s history, and the rest of your selection isn’t, so Cmdr can’t read them together. Nothing was changed.',
      suggestion: 'Do it in two steps: those items on their own, then the rest.',
    },
  },
  {
    name: 'symlink_loop',
    error: { type: 'symlink_loop', path: '/p' },
    expected: {
      title: 'Link loop detected',
      message: 'This folder contains symbolic links that create an infinite loop.',
      suggestion:
        'One of the symbolic links leads to a folder that holds it. Delete that one first. On a network share, you may need to do that on the server itself.',
    },
  },
  {
    name: 'cancelled (copy)',
    error: { type: 'cancelled', message: 'm' },
    expected: {
      title: 'Copy canceled',
      message: 'The copy operation was canceled.',
      suggestion: 'You can try again when ready.',
    },
  },
  {
    name: 'cancelled (trash)',
    error: { type: 'cancelled', message: 'm' },
    op: 'trash',
    expected: {
      title: 'Move to trash canceled',
      message: 'The move to trash operation was canceled.',
      suggestion: 'You can try again when ready.',
    },
  },
  {
    name: 'device_disconnected (move)',
    error: { type: 'device_disconnected', path: '/p', side: null },
    op: 'move',
    expected: {
      title: 'Device disconnected',
      message: 'The device was disconnected during the move.',
      suggestion: 'Make sure the device is properly connected and try again.',
    },
  },
  // The three sentences a vanished drive earns that need no counts. The counted
  // ones (a copy's "1,284 of 12,900 files") are pinned in
  // `transfer-error-messages.test.ts`, which can pass the progress this net's
  // `Case` shape deliberately doesn't carry.
  {
    name: 'device_disconnected (the move destination left, originals kept)',
    error: {
      type: 'device_disconnected',
      path: '/p',
      side: { role: 'destination', volumeId: 'v', volumeName: 'Tëstkamera', counterpartName: 'Macintosh HD' },
    },
    op: 'move',
    expected: {
      title: 'Device disconnected',
      message:
        'Tëstkamera was disconnected before Cmdr could finish the move, so all your files are still on Macintosh HD.',
      suggestion: 'Make sure the device is properly connected and try again.',
    },
  },
  {
    name: 'move_not_confirmed (named destination)',
    error: { type: 'move_not_confirmed', path: '/p', errno: 5, volumeName: 'Tëstkamera' },
    op: 'move',
    expected: {
      title: 'Couldn’t confirm the move',
      message: 'Cmdr couldn’t confirm the last files were saved on Tëstkamera, so it kept the originals of those.',
      suggestion: 'Have a look at the destination, then try the move again. What hasn’t moved is still where it was.',
    },
  },
  {
    name: 'move_not_confirmed (no name to show)',
    error: { type: 'move_not_confirmed', path: '/p', errno: null, volumeName: null },
    op: 'move',
    expected: {
      title: 'Couldn’t confirm the move',
      message: 'Cmdr couldn’t confirm the last files were saved at the destination, so it kept the originals of those.',
      suggestion: 'Have a look at the destination, then try the move again. What hasn’t moved is still where it was.',
    },
  },
  {
    name: 'trash_not_supported',
    error: { type: 'trash_not_supported', path: '/p' },
    op: 'trash',
    expected: {
      title: 'Trash not supported',
      message: 'This volume doesn’t support trash.',
      suggestion: 'Use ⇧F8 to delete permanently instead.',
    },
  },
  {
    name: 'connection_interrupted',
    error: { type: 'connection_interrupted', path: '/p' },
    expected: {
      title: 'Connection interrupted',
      message: 'The connection was interrupted.',
      suggestion:
        'Check your connection and try again. If copying to a network location, ensure the server is reachable.',
    },
  },
  {
    name: 'write_not_confirmed',
    error: { type: 'write_not_confirmed', path: '/p' },
    expected: {
      title: 'The device didn’t confirm it saved the file',
      message: 'The device received all of this file but didn’t confirm it saved it, even after a long wait.',
      suggestion: 'Check whether the file is on the device. If it isn’t, restart the device and try again.',
    },
  },
  {
    name: 'read_error (move)',
    error: { type: 'read_error', path: '/p', message: 'm' },
    op: 'move',
    expected: {
      title: 'Couldn’t move',
      message: 'Couldn’t read from the source.',
      suggestion: 'Try again. If the problem persists, check the technical details below.',
    },
  },
  {
    name: 'source_damaged (move), in the words of read_error',
    error: { type: 'source_damaged', path: '/p', message: 'm' },
    op: 'move',
    expected: {
      title: 'Couldn’t move',
      message: 'Couldn’t read from the source.',
      suggestion: 'Try again. If the problem persists, check the technical details below.',
    },
  },
  {
    name: 'write_error (copy)',
    error: { type: 'write_error', path: '/p', message: 'm' },
    expected: {
      title: 'Couldn’t copy',
      message: 'Couldn’t write to the destination.',
      suggestion: 'Try again. If the problem persists, check the technical details below.',
    },
  },
  {
    name: 'name_too_long',
    error: { type: 'name_too_long', path: '/p' },
    expected: {
      title: 'Name too long',
      message: 'The filename is too long for the destination.',
      suggestion: 'Try renaming the file to use a shorter name.',
    },
  },
  {
    name: 'invalid_name',
    error: { type: 'invalid_name', path: '/p', message: 'm' },
    expected: {
      title: 'Invalid filename',
      message: '/p has a name the destination can’t store.',
      suggestion:
        'Rename it to something shorter and plainer, then try again. Some destinations refuse tabs or line breaks in a name, and some refuse reserved names like CON, NUL, or LPT1.',
    },
  },
  {
    // The path is interpolated into `{@html}`-rendered markup, so a name
    // carrying `<`, `&`, or a quote has to arrive escaped. SMB names are exactly
    // where such characters show up (smb2 maps them through the private-use
    // area), so this is the realistic case, not a contrived one.
    name: 'invalid_name (escapes HTML in the path)',
    error: { type: 'invalid_name', path: '/share/<b>"a&b"</b>.json', message: 'm' },
    expected: {
      title: 'Invalid filename',
      message: '/share/&lt;b&gt;"a&amp;b"&lt;/b&gt;.json has a name the destination can’t store.',
      suggestion:
        'Rename it to something shorter and plainer, then try again. Some destinations refuse tabs or line breaks in a name, and some refuse reserved names like CON, NUL, or LPT1.',
    },
  },
  {
    name: 'archive_entry_name_refused (parentTraversal)',
    error: { type: 'archive_entry_name_refused', entry: 'docs/..\\notes.txt', reason: 'parentTraversal' },
    op: 'compress',
    expected: {
      title: 'This name can’t go in an archive',
      message:
        'docs/..\\notes.txt has a name that points outside the archive once a backslash counts as a folder separator, which is how archive tools read it. Opening the archive would hide it, and some tools would put it outside the folder they extract to.',
      suggestion: 'Rename it, or leave it out of the selection, then compress again.',
    },
  },
  {
    name: 'archive_entry_name_refused (tooDeep, escapes HTML)',
    error: { type: 'archive_entry_name_refused', entry: 'a/<b>.txt', reason: 'tooDeep' },
    op: 'compress',
    expected: {
      title: 'This name can’t go in an archive',
      message:
        'a/&lt;b&gt;.txt sits inside more folders than an archive can safely hold, so opening the archive would hide it.',
      suggestion: 'Rename it, or leave it out of the selection, then compress again.',
    },
  },
  {
    name: 'archive_entry_name_refused (tooLong)',
    error: { type: 'archive_entry_name_refused', entry: 'a/b.txt', reason: 'tooLong' },
    op: 'compress',
    expected: {
      title: 'This name can’t go in an archive',
      message: 'a/b.txt has a longer path than an archive can hold.',
      suggestion: 'Rename it, or leave it out of the selection, then compress again.',
    },
  },
  {
    name: 'archive_entry_names_collide',
    error: {
      type: 'archive_entry_names_collide',
      entry: 'a\\b.txt',
      other: 'a/b.txt',
      archivePath: 'a/b.txt',
    },
    op: 'compress',
    expected: {
      title: 'Two items would share one name in the archive',
      message:
        'a\\b.txt and a/b.txt would both claim a/b.txt inside the archive, because archive tools read a backslash as a folder separator. Opening the archive would show only one of them.',
      suggestion: 'Rename one of them, or leave one out of the selection, then compress again.',
    },
  },
  {
    name: 'archive_too_big_to_open (items)',
    error: { type: 'archive_too_big_to_open', limit: 'items', max: 2_000_000 },
    op: 'compress',
    expected: {
      title: 'This is too much for one archive',
      message:
        'Cmdr can only open archives that hold fewer than 2,000,000 items, folders included, so it couldn’t open this one.',
      suggestion: 'Select fewer items at a time, and make more than one archive.',
    },
  },
  {
    name: 'archive_too_big_to_open (pathBytes)',
    error: { type: 'archive_too_big_to_open', limit: 'pathBytes', max: 268_435_456 },
    op: 'compress',
    expected: {
      title: 'This is too much for one archive',
      message: `The paths of the selected items (their folders and names) add up to more than <span class="size-mb">268 MB</span>, the most Cmdr can open in one archive.`,
      suggestion: 'Select fewer items at a time, and make more than one archive.',
    },
  },
  {
    name: 'archive_too_big_to_open (listMemory)',
    error: { type: 'archive_too_big_to_open', limit: 'listMemory', max: 1_073_741_824 },
    op: 'compress',
    expected: {
      title: 'This is too much for one archive',
      message: `Listing what’s in this 7z would take more than <span class="size-gb">1 GB</span> of memory, the most Cmdr uses for that.`,
      suggestion: 'Make a zip instead, which doesn’t have this limit, or select fewer items at a time.',
    },
  },
  {
    name: 'archive_too_large',
    error: {
      type: 'archive_too_large',
      path: '/tmp/backup.7z/notes.txt',
      message: 'archive exceeds the 2000000-item limit',
    },
    op: 'copy',
    expected: {
      title: 'This archive is too large to read',
      message:
        'It holds so many items, or takes so much memory to read, that Cmdr stopped before it could slow your computer down. The archive itself may be fine.',
      suggestion: 'Try unpacking it with another app.',
    },
  },
  {
    name: 'no_room_on_this_computer (escapes HTML)',
    error: {
      type: 'no_room_on_this_computer',
      path: '/DCIM/a&b.mp4',
      required: REQUIRED,
      available: AVAILABLE,
    },
    expected: {
      title: 'Not enough free space on this computer',
      message: `A copy within one phone passes through this computer first. /DCIM/a&amp;b.mp4 needs ${requiredSize}, and Cmdr can use ${availableSize} here.`,
      suggestion: 'Free up some space on this computer, then try again.',
    },
  },
  {
    name: 'nested_archive_too_large (escapes HTML)',
    error: { type: 'nested_archive_too_large', path: '/tmp/outer.zip/a&b.zip' },
    op: 'copy',
    expected: {
      title: 'This archive is too large to open here',
      message:
        '/tmp/outer.zip/a&amp;b.zip is packed inside another archive, so Cmdr unpacks it before reading what’s inside, and it’s bigger than the room Cmdr sets aside for that on your disk.',
      suggestion: 'Copy it out of the outer archive to a folder, then copy what you need from that copy.',
    },
  },
  {
    name: 'archive_duplicate_entry_name (escapes HTML)',
    error: { type: 'archive_duplicate_entry_name', path: '/tmp/a&b.zip', name: 'Summer/<beach>.jpg' },
    op: 'copy',
    expected: {
      title: 'This zip holds two items with the same name',
      message:
        '/tmp/a&amp;b.zip holds two items named Summer/&lt;beach&gt;.jpg. Cmdr shows only the later one, and changing the zip would lose the earlier one for good.',
      suggestion: 'Rename one of the two in another zip tool, then try again.',
    },
  },
  {
    name: 'archive_access_would_change',
    error: { type: 'archive_access_would_change', path: '/photos/a&b.zip' },
    op: 'copy',
    expected: {
      title: 'This would change who can open the zip',
      message:
        '/photos/a&amp;b.zip is shared with people in a way Cmdr can’t give the changed zip on this server, so it left the zip as it was.',
      suggestion:
        'Copy the zip to your computer and change it there, or change who can open it on the server, then try again.',
    },
  },
  {
    name: 'archive_duplicate_entry_name (no name known)',
    error: { type: 'archive_duplicate_entry_name', path: '/tmp/a&b.zip', name: null },
    op: 'move',
    expected: {
      title: 'This zip holds two items with the same name',
      message:
        '/tmp/a&amp;b.zip holds two items under one name. Cmdr shows only the later one, and changing the zip would lose the earlier one for good.',
      suggestion: 'Rename one of the two in another zip tool, then try again.',
    },
  },
  {
    name: 'archive_encrypted_entry (escapes HTML)',
    error: { type: 'archive_encrypted_entry', path: '/tmp/a&b.zip', name: 'receipts/<march>.pdf' },
    op: 'move',
    expected: {
      title: 'This zip holds a password-protected item',
      message:
        'receipts/&lt;march&gt;.pdf in /tmp/a&amp;b.zip is password-protected, and Cmdr can’t keep a protected item intact while changing the zip. It left the zip as it was.',
      suggestion: 'Copy out what you need instead, or change the zip in a tool that handles passwords.',
    },
  },
  {
    name: 'archive_entry_under_file (escapes HTML)',
    error: { type: 'archive_entry_under_file', path: '/tmp/a&b.zip', entry: '<notes>/a.txt', file: '<notes>' },
    op: 'move',
    expected: {
      title: 'Cmdr can’t put an item inside a file',
      message:
        '&lt;notes&gt;/a.txt would go inside &lt;notes&gt; in /tmp/a&amp;b.zip, but &lt;notes&gt; is a file there, so no zip tool could show or open it. Cmdr left the zip as it was.',
      suggestion: 'Rename that file in the zip, or put the item somewhere else, then try again.',
    },
  },
  {
    name: 'archive_entry_not_found (escapes HTML)',
    error: { type: 'archive_entry_not_found', path: '/tmp/a&b.zip', name: 'receipts/<march>.pdf' },
    op: 'delete',
    expected: {
      title: 'Couldn’t find the item in this zip',
      message:
        'Cmdr couldn’t find receipts/&lt;march&gt;.pdf in /tmp/a&amp;b.zip. The zip may have changed since Cmdr listed it. Cmdr left it as it was.',
      suggestion: 'Check what the zip holds now, then try again.',
    },
  },
  {
    name: 'archive_changed_meanwhile (escapes HTML)',
    error: { type: 'archive_changed_meanwhile', path: '/tmp/a&b.zip' },
    op: 'move',
    expected: {
      title: 'The zip changed meanwhile',
      message:
        'The zip at /tmp/a&amp;b.zip changed while Cmdr was working on it, so Cmdr left it alone. Your change isn’t in it.',
      suggestion:
        'The zip isn’t the one you started with anymore. Look at what’s in it now before you change it again.',
    },
  },
  {
    name: 'io_error (delete)',
    error: { type: 'io_error', path: '/p', message: 'm' },
    op: 'delete',
    expected: {
      title: 'Couldn’t delete',
      message: 'Couldn’t delete the file.',
      suggestion: 'Try again. If the problem persists, check the technical details below.',
    },
  },
  {
    name: 'permission_denied (copy → default suggestion)',
    error: {
      type: 'permission_denied',
      path: '/p',
      message: 'm',
      errno: null,
      refusal: 'unclassified',
      refusedFolder: null,
      side: null,
    },
    expected: {
      title: 'Couldn’t access this location',
      message: 'You don’t have permission to copy files here.',
      suggestion:
        'Check that you have write access to the destination folder. You may need to unlock the device or change folder permissions.',
    },
  },
  {
    name: 'permission_denied (delete, macOS)',
    error: {
      type: 'permission_denied',
      path: '/p',
      message: 'm',
      errno: null,
      refusal: 'unclassified',
      refusedFolder: null,
      side: null,
    },
    op: 'delete',
    mac: true,
    expected: {
      title: 'Can’t delete “p”',
      message: 'You don’t have permission to delete files here.',
      suggestion:
        'Check that you have write access to the parent folder. The file may be locked. Unlock it in Finder (Get Info > uncheck Locked) and try again.',
    },
  },
  {
    name: 'permission_denied (delete, Linux)',
    error: {
      type: 'permission_denied',
      path: '/p',
      message: 'm',
      errno: null,
      refusal: 'unclassified',
      refusedFolder: null,
      side: null,
    },
    op: 'delete',
    mac: false,
    expected: {
      title: 'Can’t delete “p”',
      message: 'You don’t have permission to delete files here.',
      suggestion:
        'Check that you have write access to the parent folder. The file may be protected. Check its permissions (e.g. via chmod or your file manager) and try again.',
    },
  },
  // ERR-4TEMD's own shape: the SOURCE folder refused a same-volume move, and the
  // backend proved which folder that was. The sentence names it instead of sending
  // the user to check a destination that was never the problem.
  {
    name: 'permission_denied (move, the refusing folder is named)',
    error: {
      type: 'permission_denied',
      path: '/Applications/PixInsight/src/scripts/Toolbox/Colors.js',
      message: 'm',
      errno: 13,
      refusal: 'folderPermissions',
      refusedFolder: '/Applications/PixInsight/src/scripts/Toolbox',
      side: null,
    },
    op: 'move',
    mac: true,
    expected: {
      title: 'Couldn’t access this location',
      message: 'Your macOS user can’t change /Applications/PixInsight/src/scripts/Toolbox.',
      suggestion:
        'Changing it needs administrator rights. To give your own account access, select the folder in Finder, choose Get Info, and look under Sharing & Permissions.',
    },
  },
  {
    name: 'permission_denied (folder permissions, Linux)',
    error: {
      type: 'permission_denied',
      path: '/srv/locked/a.txt',
      message: 'm',
      errno: 13,
      refusal: 'folderPermissions',
      refusedFolder: '/srv/locked',
      side: null,
    },
    op: 'copy',
    mac: false,
    expected: {
      title: 'Couldn’t access this location',
      message: 'Your user account can’t change /srv/locked.',
      suggestion:
        'Changing it needs administrator rights. To give your own account access, adjust the folder’s permissions (for example with chmod) and try again.',
    },
  },
  // `EPERM`: the OS itself. Administrator rights change nothing, so the advice must
  // NOT be the one above, whatever the operation was.
  {
    name: 'permission_denied (system protected, macOS)',
    error: {
      type: 'permission_denied',
      path: '/System/Library/CoreServices/a',
      message: 'm',
      errno: 1,
      refusal: 'systemProtected',
      refusedFolder: null,
      side: null,
    },
    op: 'delete',
    mac: true,
    expected: {
      title: 'Can’t delete “a”',
      message: 'You don’t have permission to delete files here.',
      suggestion:
        'macOS protects this one itself, so administrator rights won’t change it. The item may be locked: select it in Finder, choose Get Info, and uncheck Locked.',
    },
  },
  {
    name: 'permission_denied (system protected, Linux)',
    error: {
      type: 'permission_denied',
      path: '/proc/1/x',
      message: 'm',
      errno: 1,
      refusal: 'systemProtected',
      refusedFolder: null,
      side: null,
    },
    op: 'delete',
    mac: false,
    expected: {
      title: 'Can’t delete “x”',
      message: 'You don’t have permission to delete files here.',
      suggestion:
        'The system protects this one itself, so administrator rights won’t change it. The item may carry a protection flag that has to be cleared first.',
    },
  },
  {
    name: 'insufficient_space',
    error: { type: 'insufficient_space', required: REQUIRED, available: AVAILABLE, volumeName: null },
    expected: {
      title: 'The destination may not have enough space',
      // The size HTML comes from colorizeSize(formatByteSizeTiered(...)); the
      // template text around it is the migrated copy this pins.
      message: `This needs up to ${requiredSize}, and the destination has ${availableSize} free.`,
      suggestion:
        'Files already at the destination may mean the copy needs less space. If the destination fills up, Cmdr stops and tells you. To be safe, free up some space or choose a different location.',
    },
  },
  {
    // The connection to a server ended the copy after the outage wait gave up: the
    // connection heads the title, the file is context by name only.
    name: 'server_connection_lost (copy, gave up)',
    error: { type: 'server_connection_lost', path: '/nas/photos/a.jpg', volumeName: 'Testnas', gaveUpAfterSecs: 900 },
    op: 'copy',
    expected: {
      title: 'Lost the connection to Testnas',
      message: `Cmdr waited ${fifteenMinutes} for Testnas to come back, then stopped. It was copying a.jpg.`,
      suggestion:
        'Check that the server is on and your network is up, then try again. Files that finished copying are already there.',
    },
  },
  {
    name: 'server_connection_lost (move, gave up)',
    error: { type: 'server_connection_lost', path: '/nas/photos/a.jpg', volumeName: 'Testnas', gaveUpAfterSecs: 900 },
    op: 'move',
    expected: {
      title: 'Lost the connection to Testnas',
      message: `Cmdr waited ${fifteenMinutes} for Testnas to come back, then stopped. It was moving a.jpg.`,
      suggestion:
        'Check that the server is on and your network is up, then try again. Files that finished moving are already there.',
    },
  },
  {
    // No wait this time: the server wants a sign-in, or the link kept dropping.
    name: 'server_connection_lost (copy, dropped)',
    error: { type: 'server_connection_lost', path: '/nas/photos/a.jpg', volumeName: 'Testnas', gaveUpAfterSecs: null },
    op: 'copy',
    expected: {
      title: 'Lost the connection to Testnas',
      message: 'The connection to Testnas dropped while Cmdr was copying a.jpg.',
      suggestion:
        'Check that the server is on and your network is up, then try again. Files that finished copying are already there.',
    },
  },
  {
    name: 'server_connection_lost (move, dropped)',
    error: { type: 'server_connection_lost', path: '/nas/photos/a.jpg', volumeName: 'Testnas', gaveUpAfterSecs: null },
    op: 'move',
    expected: {
      title: 'Lost the connection to Testnas',
      message: 'The connection to Testnas dropped while Cmdr was moving a.jpg.',
      suggestion:
        'Check that the server is on and your network is up, then try again. Files that finished moving are already there.',
    },
  },
  {
    name: 'server_connection_lost (delete, gave up)',
    error: { type: 'server_connection_lost', path: '/nas/photos/a.jpg', volumeName: 'Testnas', gaveUpAfterSecs: 900 },
    op: 'delete',
    expected: {
      title: 'Lost the connection to Testnas',
      message: `Cmdr waited ${fifteenMinutes} for Testnas to come back, then stopped. It was deleting a.jpg.`,
      suggestion:
        'Check that the server is on and your network is up, then try again. Files Cmdr already deleted are gone.',
    },
  },
  {
    name: 'server_connection_lost (delete, dropped)',
    error: { type: 'server_connection_lost', path: '/nas/photos/a.jpg', volumeName: 'Testnas', gaveUpAfterSecs: null },
    op: 'delete',
    expected: {
      title: 'Lost the connection to Testnas',
      message: 'The connection to Testnas dropped while Cmdr was deleting a.jpg.',
      suggestion:
        'Check that the server is on and your network is up, then try again. Files Cmdr already deleted are gone.',
    },
  },
  {
    name: 'server_connection_lost (compress, gave up)',
    error: { type: 'server_connection_lost', path: '/nas/photos.zip', volumeName: 'Testnas', gaveUpAfterSecs: 900 },
    op: 'compress',
    expected: {
      title: 'Lost the connection to Testnas',
      message: `Cmdr waited ${fifteenMinutes} for Testnas to come back, then stopped. It was creating photos.zip.`,
      suggestion: 'Check that the server is on and your network is up, then try again.',
    },
  },
  {
    name: 'server_connection_lost (archive edit, dropped)',
    error: { type: 'server_connection_lost', path: '/nas/photos.zip', volumeName: 'Testnas', gaveUpAfterSecs: null },
    op: 'archive_edit',
    expected: {
      title: 'Lost the connection to Testnas',
      message: 'The connection to Testnas dropped while Cmdr was updating photos.zip.',
      suggestion: 'Check that the server is on and your network is up, then try again.',
    },
  },
  {
    // A delete that waited out the drop and found someone else's file at a path it listed.
    name: 'changed_while_disconnected',
    error: { type: 'changed_while_disconnected', path: '/nas/photos/a.jpg', volumeName: 'Testnas' },
    op: 'delete',
    expected: {
      title: 'Cmdr left a changed file alone',
      message:
        'The connection to Testnas dropped during the delete. When it came back, a.jpg wasn’t the file Cmdr had listed, so Cmdr left it and stopped.',
      suggestion:
        'Check what’s there now, then delete again if you still want it gone. Files Cmdr deleted before it are gone.',
    },
  },
  {
    // A server reply refused for its signature has its own stopped state (#457), never the
    // generic "couldn't finish" one.
    name: 'reply_signature_refused',
    error: { type: 'reply_signature_refused', path: '/p', message: 'signature verification failed' },
    expected: {
      title: 'Server reply refused',
      message: 'The server’s reply had no valid signature, so Cmdr stopped there.',
      suggestion:
        'A flaky network device can cause this, and so can someone tampering with traffic between you and the server. Reconnect, and if it happens again, check your network.',
    },
  },
  {
    // A share that can't encrypt under "Always require SMB encryption" has its own stopped state (#966).
    name: 'smb_encryption_required',
    error: { type: 'smb_encryption_required', path: '/p' },
    expected: {
      title: 'Connection not encrypted',
      message:
        'The share’s connection can’t encrypt, and Cmdr is set to always require SMB encryption, so Cmdr stopped.',
      suggestion:
        'Sign in with an account rather than as a guest, or turn on SMB encryption on the server. You can also turn off “Always require SMB encryption” in Settings.',
    },
  },
  {
    // A server that didn't confirm the negotiation has its own stopped state (#1000).
    name: 'smb_negotiation_invalid',
    error: { type: 'smb_negotiation_invalid', path: '/p', message: 'dialect' },
    expected: {
      title: 'Connection not confirmed',
      message:
        'The server didn’t confirm the security settings it agreed on with Cmdr, so Cmdr closed the connection and stopped. A misbehaving server can cause this, and so can someone tampering with the connection.',
      suggestion: 'Check your network and the server’s settings, then reconnect.',
    },
  },
  {
    // A share that only accepts encryption the connection couldn't agree on (#1000).
    name: 'smb_encryption_unavailable',
    error: { type: 'smb_encryption_unavailable', path: '/p' },
    expected: {
      title: 'Share requires encryption',
      message:
        'The share only accepts encrypted connections, and the server didn’t agree on a way to encrypt one with Cmdr, so Cmdr stopped.',
      suggestion: 'Check the server’s SMB encryption settings.',
    },
  },
  {
    // The write itself was refused for lack of room, so nothing was measured:
    // the copy names no sizes, where "needs 0 bytes but only has 0 bytes" used
    // to render.
    name: 'destination_full',
    error: { type: 'destination_full', path: '/p' },
    expected: {
      title: 'Destination is full',
      message: 'The destination ran out of space before everything was written.',
      suggestion:
        'Free up some space on the destination or choose a different location. If the destination has a storage quota, you may have reached it.',
    },
  },
  {
    name: 'read_only_device (named)',
    error: { type: 'read_only_device', path: '/p', deviceName: 'My Phone', side: 'destination' },
    expected: {
      title: 'Read-only device',
      message: 'My Phone is read-only. You can copy files from it, but not to it.',
      suggestion: 'Choose a different destination that supports writing.',
    },
  },
  {
    name: 'read_only_device (no name → fallback)',
    error: { type: 'read_only_device', path: '/p', deviceName: null, side: 'destination' },
    expected: {
      title: 'Read-only device',
      message: 'The destination is read-only. You can copy files from it, but not to it.',
      suggestion: 'Choose a different destination that supports writing.',
    },
  },
  {
    name: 'file_locked (macOS)',
    error: { type: 'file_locked', path: '/work/app/<Locked>.txt' },
    op: 'delete',
    mac: true,
    expected: {
      title: 'Can’t delete “<Locked>.txt”',
      message: '/work/app/&lt;Locked&gt;.txt is locked.',
      suggestion: 'Unlock it in Finder (Get Info > uncheck Locked) and try again.',
    },
  },
  {
    name: 'file_locked (Linux)',
    error: { type: 'file_locked', path: '/work/app/<Locked>.txt' },
    op: 'delete',
    mac: false,
    expected: {
      title: 'Can’t delete “<Locked>.txt”',
      message: '/work/app/&lt;Locked&gt;.txt is locked.',
      suggestion:
        'The file may be protected. Check its permissions (e.g. via chmod or your file manager) and try again.',
    },
  },
  {
    name: 'new_data_kept_at',
    error: {
      type: 'new_data_kept_at',
      path: '/Volumes/nas/notes.txt',
      keptAt: '/Volumes/nas/notes (recovered).txt',
      message: 'the connection dropped',
    },
    expected: {
      title: 'Your new file is under a different name',
      message:
        'The new /Volumes/nas/notes.txt is written and complete, but the destination wouldn’t let it take that name, and the file it was replacing is already gone. The new one is at /Volumes/nas/notes (recovered).txt.',
      suggestion:
        'Open /Volumes/nas/notes (recovered).txt to check it, then rename it. If the destination is a network share or a phone, reconnect it first and the rename will go through.',
    },
  },
  {
    name: 'landing_not_recorded',
    error: { type: 'landing_not_recorded', path: '/Volumes/nas/notes.txt' },
    expected: {
      title: 'Cmdr didn’t replace this file',
      message:
        'Cmdr couldn’t save its note about replacing /Volumes/nas/notes.txt, so it left the file where it was. Nothing there changed.',
      suggestion: 'Try again. If it keeps happening, check that your Mac’s disk has free space, then restart Cmdr.',
    },
  },
  {
    // Says nothing moved, and the two ways a person can move it.
    name: 'holds_protected',
    error: { type: 'holds_protected', path: '/Users/test_user_1/projects/app/.env' },
    expected: {
      title: 'This move would take private data along',
      message:
        'Moving this would take /Users/test_user_1/projects/app/.env along with it, and that’s private data. An agent can’t move it without your yes, so nothing moved.',
      suggestion: 'Move it yourself, or ask the agent again and say yes when Cmdr asks.',
    },
  },
  {
    // A landing, not a carry: says where something would have gone, and that nothing moved.
    name: 'lands_protected',
    error: { type: 'lands_protected', path: '/Users/test_user_1/code/app/.git/hooks' },
    expected: {
      title: 'This move would put something where it shouldn’t go',
      message:
        'Moving this would put something in /Users/test_user_1/code/app/.git/hooks, where programs start by themselves or private data sits. An agent can’t put it there without your yes, so nothing moved.',
      suggestion: 'Move it yourself, or ask the agent again and say yes when Cmdr asks.',
    },
  },
  {
    // Says nothing changed, and the two ways to reach the one they meant.
    name: 'shares_its_name',
    error: { type: 'shares_its_name', path: '/Volumes/archive/letters/caf\u00e9.txt' },
    expected: {
      title: 'Two items here have the same name',
      message:
        'This folder has two items called “caf\u00e9.txt”. The names look the same but are stored differently, and only one of the two opens from here. Cmdr can’t tell which one you picked, so nothing changed.',
      suggestion:
        'If this is a network share, connect to it directly in Cmdr to reach both items, or rename one of them on the server.',
    },
  },
  {
    // Says the item is there, why it can't be taken, and how to reach it.
    name: 'item_out_of_reach',
    error: { type: 'item_out_of_reach', path: '/Volumes/archive/letters/caf\u00e9.txt' },
    expected: {
      title: 'This computer can’t open that item',
      message:
        '/Volumes/archive/letters/caf\u00e9.txt is there, but this computer can’t open it by its name: often, another item there has a name that looks the same. Nothing changed.',
      suggestion:
        'To reach every item on a network share, connect to it directly in Cmdr, or rename the item on the server.',
    },
  },
  {
    // Says why the folder stayed, and that the rest of the delete went through.
    name: 'folder_stayed (something in it)',
    error: {
      type: 'folder_stayed',
      path: '/Volumes/archive/letters',
      holdsItems: true,
      cause: { type: 'io_error', path: '/Volumes/archive/letters', message: 'Directory not empty (os error 66)' },
    },
    expected: {
      title: 'A folder is still there',
      message:
        '/Volumes/archive/letters is still there because it isn’t empty. Something may have arrived in it during the delete. Cmdr deleted everything else it could.',
      suggestion: 'See what’s in the folder first. If you don’t need it, delete the folder again.',
    },
  },
  {
    // ❌ Never "delete the existing file first": it can't be deleted from here (#2318).
    name: 'name_out_of_reach',
    error: { type: 'name_out_of_reach', path: '/Volumes/archive/letters/caf\u00e9.txt' },
    expected: {
      title: 'This name is already taken',
      message:
        'The folder already has an item called “caf\u00e9.txt”. Its name looks the same but is stored differently, and Cmdr can’t reach that item over this connection, so nothing changed.',
      suggestion:
        'Pick another name, or if this is a network share, connect to it directly in Cmdr to reach that item.',
    },
  },
  {
    // Says the file at the destination stays: an Overwrite put it at stake.
    name: 'links_not_supported',
    error: { type: 'links_not_supported', path: '/Volumes/USB/notes.txt' },
    expected: {
      title: 'This drive can’t hold links',
      message:
        'The destination’s file system can’t hold links, so Cmdr didn’t put this one at /Volumes/USB/notes.txt. Nothing there changed.',
      suggestion: 'Copy to a drive formatted as APFS or Mac OS Extended, or leave the link out of what you copy.',
    },
  },
  {
    // Says the drive holds links and what to turn on: the refusal is Windows', not the drive's.
    name: 'links_need_developer_mode',
    error: { type: 'links_need_developer_mode', path: 'C:/Users/test_user_1/notes.txt' },
    expected: {
      title: 'Turn on Developer Mode to copy links',
      message:
        'Windows lets apps make symbolic links only with Developer Mode on, so Cmdr didn’t put the link at C:/Users/test_user_1/notes.txt. Nothing there changed.',
      suggestion:
        'Turn on Developer Mode in Windows Settings (search for “Developer settings”), then copy again. Or leave the link out of what you copy.',
    },
  },
  {
    // Names the file: a move involves two, and "this file" left a reader guessing
    // between the one being moved and the one at the destination (cmdr-reports#17).
    name: 'delete_pending',
    error: { type: 'delete_pending', path: '/Volumes/archive/photos/a.jpg' },
    expected: {
      title: 'File is being removed',
      message:
        'The file at /Volumes/archive/photos/a.jpg is on its way out. The server marked it for deletion, but another open handle is keeping it around until that handle closes.',
      suggestion:
        'Wait a moment and try again. Once the last handle closes, the file disappears. If it sticks around, close any other apps that might have it open.',
    },
  },
  {
    // An SMB sharing violation (cmdr-reports#110). Names the file, for the same
    // reason as `delete_pending`.
    name: 'file_in_use',
    error: { type: 'file_in_use', path: '/Volumes/archive/photos/a.pdf' },
    expected: {
      title: 'File is in use',
      message:
        'The file at /Volumes/archive/photos/a.pdf is open somewhere else: in another app, on another computer, or on the server itself.',
      suggestion:
        'Close it there and try again. If nothing seems to have it open, wait a moment: the server may be busy with it.',
    },
  },

  {
    // Names the file that was left out: the ones before it may have landed.
    name: 'no_overwrite_guard',
    error: { type: 'no_overwrite_guard', path: '/webdav/docs/notes.txt' },
    expected: {
      title: 'This server can’t protect existing files',
      message:
        'The server can’t promise that a new file leaves an existing one alone, so Cmdr didn’t put one at /webdav/docs/notes.txt. Nothing there changed.',
      suggestion:
        'Pick another destination, or ask whoever runs the server to support the WebDAV MOVE method with its Overwrite header.',
    },
  },

  {
    // Names the archived file: one object deep in a copied folder is the whole
    // problem, and a restore is asked for by name.
    name: 'source_in_cold_storage',
    error: { type: 'source_in_cold_storage', path: 's3://AKIA@s3.eu-west-1.amazonaws.com:443/photos/2019.tar' },
    expected: {
      title: 'This file is archived',
      message:
        'The file at s3://AKIA@s3.eu-west-1.amazonaws.com:443/photos/2019.tar is archived, so it can’t be read until it’s restored.',
      suggestion:
        'Restore it in your storage provider’s console, then try again. A restore can take anywhere from minutes to two days.',
    },
  },

  {
    // An S3 folder that lists empty yet keeps keys no path can address (`p//x`):
    // the words explain the empty pane, ❌ never "not empty".
    name: 'folder_holds_unlisted_items',
    error: { type: 'folder_holds_unlisted_items', path: 's3://AKIA@s3.eu-west-1.amazonaws.com:443/photos/exports' },
    op: 'delete',
    expected: {
      title: 'This folder still holds hidden items',
      message:
        's3://AKIA@s3.eu-west-1.amazonaws.com:443/photos/exports looks empty, but the storage keeps items in it under names Cmdr can’t show, so the folder stays.',
      suggestion: 'Remove those items in your storage provider’s console or another S3 tool, then try again.',
    },
  },

  {
    // An Overwrite onto a file the OS can't tell from its source: the words say
    // nothing was replaced, ❌ never that the copy is done.
    name: 'cant_tell_if_same_file',
    error: { type: 'cant_tell_if_same_file', path: 'D:/Shared/test_user_1/notes.txt' },
    op: 'copy',
    expected: {
      title: 'This might be the file you’re copying',
      message:
        'This drive doesn’t say whether D:/Shared/test_user_1/notes.txt is the very file you’re copying, reached another way. Replacing it could have erased your original, so Cmdr stopped the copy here and left that file as it was.',
      suggestion:
        'If you’re sure they’re two different files, delete the one at the destination and copy again. Or copy to another folder, or keep both files under different names.',
    },
  },
  {
    // The same, for a move: its Overwrite, or a folder it would merge into.
    name: 'cant_tell_if_same_file (move)',
    error: { type: 'cant_tell_if_same_file', path: 'D:/Shared/test_user_1/notes.txt' },
    op: 'move',
    expected: {
      title: 'This might be the item you’re moving',
      message:
        'This drive doesn’t say whether D:/Shared/test_user_1/notes.txt is the very item you’re moving, reached another way. Replacing it or merging into it could have lost your original, so Cmdr stopped the move here and left that item as it was.',
      suggestion:
        'If you’re sure they’re two different items, delete the one at the destination and move again. Or move to another folder, or keep both under different names.',
    },
  },
  {
    // A compress onto an existing archive that might be one of its source files.
    name: 'cant_tell_if_same_file (compress)',
    error: { type: 'cant_tell_if_same_file', path: 'D:/Shared/test_user_1/reports.zip' },
    op: 'compress',
    expected: {
      title: 'This archive might be a file you’re compressing',
      message:
        'This drive doesn’t say whether the archive D:/Shared/test_user_1/reports.zip is one of the files you’re compressing, reached another way. Replacing it could have erased that file, so Cmdr didn’t start the compress.',
      suggestion:
        'Give the archive another name, or save it in another folder. If you’re sure it’s a different file, delete it first and compress again.',
    },
  },

  {
    // A share whose links look like folders: names the share, escaped, and what the way out is.
    name: 'folders_may_be_links (switchedOffForShare)',
    error: {
      type: 'folders_may_be_links',
      path: '/Volumes/r/album',
      volumeId: 'smb-1',
      share: 'R&D',
      why: 'switchedOffForShare',
    },
    op: 'delete',
    expected: {
      title: 'Folders here may be links to other folders',
      message:
        '“R&amp;D” shows links to other folders as ordinary folders, and only its server can tell them apart. Cmdr can’t ask it while the direct connection is off, so it stopped before removing anything.',
      suggestion: 'Turn on the direct connection for this share, and Cmdr takes you back to the same question.',
    },
  },

  {
    // A share whose links look like folders: names the share, escaped, and what the way out is.
    name: 'folders_may_be_links (switchedOffForAll)',
    error: {
      type: 'folders_may_be_links',
      path: '/Volumes/r/album',
      volumeId: 'smb-1',
      share: 'R&D',
      why: 'switchedOffForAll',
    },
    op: 'delete',
    expected: {
      title: 'Folders here may be links to other folders',
      message:
        '“R&amp;D” shows links to other folders as ordinary folders, and only its server can tell them apart. Cmdr can’t ask it while the direct connection is off, so it stopped before removing anything.',
      suggestion:
        'Direct connections are off for every share. You can turn one on for this share alone, and Cmdr takes you back to the same question.',
    },
  },

  {
    // A share whose links look like folders: names the share, escaped, and what the way out is.
    name: 'folders_may_be_links (serverTooOld)',
    error: {
      type: 'folders_may_be_links',
      path: '/Volumes/r/album',
      volumeId: 'smb-1',
      share: 'R&D',
      why: 'serverTooOld',
    },
    op: 'delete',
    expected: {
      title: 'Folders here may be links to other folders',
      message:
        '“R&amp;D” shows links to other folders as ordinary folders, and its server is too old to tell them apart. If a folder you picked is a link or holds one, going on also removes the files that link leads to.',
      suggestion: 'Go on only if you know there are no links in there.',
    },
  },

  {
    // A share whose links look like folders: names the share, escaped, and what the way out is.
    name: 'folders_may_be_links (signInNeeded)',
    error: {
      type: 'folders_may_be_links',
      path: '/Volumes/r/album',
      volumeId: 'smb-1',
      share: 'R&D',
      why: 'signInNeeded',
    },
    op: 'delete',
    expected: {
      title: 'Folders here may be links to other folders',
      message:
        '“R&amp;D” shows links to other folders as ordinary folders, and Cmdr needs to sign in before it can ask its server which is which. If a folder you picked is a link or holds one, going on also removes the files that link leads to.',
      suggestion: 'Go on only if you know there are no links in there.',
    },
  },

  {
    // A share whose links look like folders: names the share, escaped, and what the way out is.
    name: 'folders_may_be_links (notReachable)',
    error: {
      type: 'folders_may_be_links',
      path: '/Volumes/r/album',
      volumeId: 'smb-1',
      share: 'R&D',
      why: 'notReachable',
    },
    op: 'delete',
    expected: {
      title: 'Folders here may be links to other folders',
      message:
        '“R&amp;D” shows links to other folders as ordinary folders, and Cmdr couldn’t connect to its server directly to ask which is which. If a folder you picked is a link or holds one, going on also removes the files that link leads to.',
      suggestion: 'Go on only if you know there are no links in there.',
    },
  },

  {
    // Two names for one folder: names both, escaped, and says how to keep the files.
    name: 'folders_may_be_links (sameFolder)',
    error: {
      type: 'folders_may_be_links',
      path: '/Volumes/r/a&b',
      volumeId: 'smb-1',
      share: 'R&D',
      why: 'sameFolder',
      sameAs: 'a&b link',
    },
    op: 'delete',
    expected: {
      title: 'These two folders are the same one',
      message:
        '“a&amp;b” and “a&amp;b link” are the same folder on the server: one is a link to the other, and Cmdr can’t tell which. Going on takes the files out of both.',
      suggestion: 'To keep the files, cancel and remove the link on the server itself.',
    },
  },

  {
    // A link its mount acts through: names it and its share, escaped, and offers the switch.
    name: 'link_on_mount (switchedOffForShare)',
    error: {
      type: 'link_on_mount',
      path: '/Volumes/r/album/a&b.txt',
      volumeId: 'smb-1',
      share: 'R&D',
      why: 'switchedOffForShare',
    },
    op: 'move',
    expected: {
      title: 'Cmdr left a link alone',
      message:
        '“a&amp;b.txt” is a link on the share “R&amp;D”. Without a direct connection, any change would reach the file or folder it leads to, so Cmdr left both alone.',
      suggestion: 'Turn on the direct connection for this share, and Cmdr takes you back to the same question.',
    },
  },

  {
    // The same where the connection is allowed and didn't come about.
    name: 'link_on_mount (notReachable)',
    error: {
      type: 'link_on_mount',
      path: '/Volumes/r/album/cover.jpg',
      volumeId: 'smb-1',
      share: 'R&D',
      why: 'notReachable',
    },
    op: 'delete',
    expected: {
      title: 'Cmdr left a link alone',
      message:
        '“cover.jpg” is a link on the share “R&amp;D”. Without a direct connection, any change would reach the file or folder it leads to, so Cmdr left both alone.',
      suggestion: 'Connect to the share directly and try again, or change the link on the server itself.',
    },
  },

  {
    // A link the server acts through whoever asks: ❌ never "you don't have permission".
    name: 'link_acts_on_target',
    error: { type: 'link_acts_on_target', path: '/Volumes/r/album/a&b.txt' },
    op: 'delete',
    expected: {
      title: 'Cmdr left a link alone',
      message:
        '“a&amp;b.txt” is a link that only the server itself can change. Anything Cmdr does to it would reach the file or folder it leads to, so Cmdr left both alone.',
      suggestion: 'Change or remove the link on the server itself, then try again.',
    },
  },

  {
    // A link back up a mounted share: names the link and both folders, and says nothing was deleted.
    name: 'link_leads_back',
    error: { type: 'link_leads_back', path: '/Volumes/r/album/2024/loop', leadsTo: '/Volumes/r/album' },
    op: 'delete',
    expected: {
      title: 'A link here leads back to its own folder',
      message:
        'Nothing was deleted. “loop” in “2024” is a link that leads back to “album”, and only the server can remove it.',
      suggestion: 'Remove the link on the server itself, then try again.',
    },
  },

  {
    // The one selected item holds another user's folder. Names it, escaped, and says nothing went.
    name: 'folders_not_writable (one item, another user)',
    error: {
      type: 'folders_not_writable',
      path: '/Applications/Test <App>.app',
      itemCount: 1,
      ownedByAnotherUser: 1,
      readOnly: 0,
      locked: 0,
      named: [{ path: '/Applications/Test <App>.app', block: 'ownedByAnotherUser', lock: null }],
    },
    op: 'delete',
    expected: {
      title: 'Can’t delete “Test <App>.app”',
      message:
        'Test &lt;App&gt;.app, or a folder inside it, belongs to another user, so Cmdr can’t delete all of it. Nothing was deleted.',
      suggestion: 'Finder can delete everything after asking for an administrator’s password.',
    },
  },

  {
    name: 'folders_not_writable (one item, read-only)',
    error: {
      type: 'folders_not_writable',
      path: '/work/photos',
      itemCount: 1,
      ownedByAnotherUser: 0,
      readOnly: 1,
      locked: 0,
      named: [{ path: '/work/photos', block: 'readOnly', lock: null }],
    },
    op: 'delete',
    expected: {
      title: 'Can’t delete “photos”',
      message: 'photos, or a folder inside it, is read-only, so Cmdr can’t delete all of it. Nothing was deleted.',
      suggestion: 'Turn on write access in Finder’s Get Info, then try again.',
    },
  },

  {
    // Both reasons in one selection: write access alone wouldn't do, so the other user's leads.
    name: 'folders_not_writable (some of several)',
    error: {
      type: 'folders_not_writable',
      path: '/work/<app>',
      itemCount: 9,
      ownedByAnotherUser: 5,
      readOnly: 1,
      locked: 0,
      named: [
        { path: '/work/photos', block: 'readOnly', lock: null },
        { path: '/work/<app>', block: 'ownedByAnotherUser', lock: null },
        {
          path: '/work/Quarterly report for the whole company, final version 2.key',
          block: 'ownedByAnotherUser',
          lock: null,
        },
        { path: '/work/lib', block: 'ownedByAnotherUser', lock: null },
      ],
    },
    op: 'delete',
    expected: {
      title: 'Can’t delete 6 of 9 items',
      message:
        '5 items belong to another user, or hold a folder that does: &lt;app&gt;, Quarterly report fo…final version 2.key, lib, and 2 more. 1 item is read-only, or holds a folder that is: photos. Nothing was deleted.',
      suggestion: 'Finder can delete everything after asking for an administrator’s password.',
    },
  },

  {
    // The person's own home folder: refused whoever asked.
    name: 'home_folder (is home)',
    error: { type: 'home_folder', path: '/Users/test_user_11', relation: 'isHome', action: 'delete' },
    op: 'delete',
    expected: {
      title: 'Please don’t delete your home folder',
      message: 'Hey, you can’t delete your own home folder.',
      suggestion:
        'If you want to get rid of all your files, go in there, select all, and delete. Although, it still sounds like a very bad idea.',
    },
  },

  {
    // A folder holding the home folder: names it, escaped, as code.
    name: 'home_folder (holds home)',
    error: { type: 'home_folder', path: '/Users/<x>', relation: 'holdsHome', action: 'delete' },
    op: 'trash',
    expected: {
      title: 'Please don’t delete your home folder',
      message:
        'You can’t delete <code>/Users/&lt;x&gt;</code> because it contains your home folder, and you can’t delete your home folder.',
      suggestion:
        'If you want to free up space, be a bit more specific. If you want to get rid of everything on this machine, do an OS reset.',
    },
  },

  {
    // A move of the home folder: the account would break, so it gets its own words.
    name: 'home_folder (move, is home)',
    error: { type: 'home_folder', path: '/Users/test_user_11', relation: 'isHome', action: 'move' },
    op: 'move',
    expected: {
      title: 'Please don’t move your home folder',
      message:
        'Hey, your home folder lives right where it is. Move it, and your Mac will look for you in the wrong place next time you log in.',
      suggestion:
        'If you want your files somewhere else, go in there, pick what you need, and move that. Your Mac will thank you.',
    },
  },

  {
    name: 'home_folder (rename, holds home)',
    error: { type: 'home_folder', path: '/Users', relation: 'holdsHome', action: 'rename' },
    op: 'move',
    expected: {
      title: 'Please don’t rename your home folder',
      message:
        'You can’t rename <code>/Users</code> because your home folder is in there, and your Mac expects to find it at this exact path.',
      suggestion: 'Rename something inside it instead, or let this one be. It’s holding up more than it looks.',
    },
  },

  {
    // A delete that would have walked into a mounted drive: names the mount,
    // which can sit deep inside the selection, and says nothing was deleted.
    name: 'mounted_volume_inside (delete)',
    error: { type: 'mounted_volume_inside', mountPoint: '/Users/test_user_11/projects/backup/nas', action: 'delete' },
    op: 'delete',
    expected: {
      title: 'A mounted drive is in the way',
      message:
        'A drive or server is mounted at /Users/test_user_11/projects/backup/nas, and deleting there would erase everything on it. Cmdr stopped before deleting anything.',
      suggestion:
        'Eject that drive, then delete again. To clear the drive itself, open it and delete what’s on it there.',
    },
  },

  {
    // An Overwrite that would have replaced a folder holding a mounted drive.
    name: 'mounted_volume_inside (copy)',
    error: { type: 'mounted_volume_inside', mountPoint: '/Users/test_user_11/projects/backup/nas', action: 'replace' },
    op: 'copy',
    expected: {
      title: 'A mounted drive is in the way',
      message:
        'A drive or server is mounted at /Users/test_user_11/projects/backup/nas, so replacing the folder that holds it would erase everything on the drive. Cmdr left that folder and the drive as they were.',
      suggestion: 'Eject that drive, then try again. To keep the folder, choose Skip or Rename instead of Overwrite.',
    },
  },

  {
    // A move's own Overwrite still words itself as the replacement it refused.
    name: 'mounted_volume_inside (move, Overwrite)',
    error: { type: 'mounted_volume_inside', mountPoint: '/Users/test_user_11/projects/backup/nas', action: 'replace' },
    op: 'move',
    expected: {
      title: 'A mounted drive is in the way',
      message:
        'A drive or server is mounted at /Users/test_user_11/projects/backup/nas, so replacing the folder that holds it would erase everything on the drive. Cmdr left that folder and the drive as they were.',
      suggestion: 'Eject that drive, then try again. To keep the folder, choose Skip or Rename instead of Overwrite.',
    },
  },

  {
    // A move onto another drive of a folder holding a mounted drive: it would
    // have copied the drive's files off, then deleted them there.
    name: 'mounted_volume_inside (move)',
    error: { type: 'mounted_volume_inside', mountPoint: '/Users/test_user_11/projects/backup/nas', action: 'move' },
    op: 'move',
    expected: {
      title: 'A mounted drive is in the way',
      message:
        'A drive or server is mounted at /Users/test_user_11/projects/backup/nas, so moving the folder that holds it would move everything off the drive. Cmdr stopped before moving anything.',
      suggestion:
        'Eject that drive, then move again. To move what’s on the drive, open it and move the files from there.',
    },
  },

  {
    // A server-side copy saw its source replaced mid-copy and saved nothing:
    // named, and the source is said to be where it was, since a move kept it.
    name: 'source_changed',
    error: { type: 'source_changed', path: 's3://AKIA@nbg1.your-objectstorage.com:443/docs/report.pdf' },
    expected: {
      title: 'This file changed during the copy',
      message:
        'The file at s3://AKIA@nbg1.your-objectstorage.com:443/docs/report.pdf changed while Cmdr was copying it, so Cmdr saved nothing. The file stays where it was.',
      suggestion: 'Try again to copy the version that’s there now.',
    },
  },
  {
    // A log still being written while it's packed: the file is the news, not the
    // destination, and there's no archive to look for (#2261).
    name: 'source_changed (compress)',
    error: { type: 'source_changed', path: '/Users/test_user_1/logs/live.log' },
    op: 'compress',
    expected: {
      title: 'A file changed during the compress',
      message:
        'The file at /Users/test_user_1/logs/live.log changed while Cmdr was compressing it, so Cmdr saved no archive. Your files stay where they were.',
      suggestion:
        'If another app is still writing to the file, as with a download or a log, wait until that app is done, or leave the file out. Then try again.',
    },
  },

  // Per-operation variant coverage: each verb-dependent field must render the
  // right copy for every operation it can occur under. The cases above already
  // pin one operation per field; these fill in the rest so all four
  // `<field>.${op}` keys are exercised.
  {
    name: 'source_not_found (move)',
    error: { type: 'source_not_found', path: '/p' },
    op: 'move',
    expected: {
      title: 'Couldn’t find the file',
      message: 'The file or folder you tried to move no longer exists.',
      suggestion: 'It may have been moved, renamed, or deleted. Try refreshing the file list.',
    },
  },
  {
    name: 'source_not_found (delete)',
    error: { type: 'source_not_found', path: '/p' },
    op: 'delete',
    expected: {
      title: 'Couldn’t find the file',
      message: 'The file or folder you tried to delete no longer exists.',
      suggestion: 'It may have been moved, renamed, or deleted. Try refreshing the file list.',
    },
  },
  {
    name: 'destination_inside_source (copy)',
    error: { type: 'destination_inside_source', source: '/a', destination: '/a/b' },
    op: 'copy',
    expected: {
      title: 'Can’t copy a folder into itself',
      message: 'You’re trying to copy a folder into one of its own subfolders.',
      suggestion: 'Choose a destination outside of the folder you are copying.',
    },
  },
  {
    name: 'lands_on_its_own_archive (copy, escapes HTML)',
    error: { type: 'lands_on_its_own_archive', source: '/d/a&b.zip/a&b.zip', archive: '/d/a&b.zip' },
    op: 'copy',
    expected: {
      title: 'Can’t copy an item over its own archive',
      message:
        '/d/a&amp;b.zip/a&amp;b.zip is inside /d/a&amp;b.zip, so copying it here would replace that archive and everything else in it. Nothing changed.',
      suggestion: 'Choose another folder for it, then try again.',
    },
  },
  {
    name: 'lands_on_its_own_archive (move)',
    error: { type: 'lands_on_its_own_archive', source: '/d/box.zip/box.zip', archive: '/d/box.zip' },
    op: 'move',
    expected: {
      title: 'Can’t move an item over its own archive',
      message:
        '/d/box.zip/box.zip is inside /d/box.zip, so moving it here would replace that archive and everything else in it. Nothing changed.',
      suggestion: 'Choose another folder for it, then try again.',
    },
  },
  {
    name: 'cancelled (move)',
    error: { type: 'cancelled', message: 'm' },
    op: 'move',
    expected: {
      title: 'Move canceled',
      message: 'The move operation was canceled.',
      suggestion: 'You can try again when ready.',
    },
  },
  {
    name: 'cancelled (delete)',
    error: { type: 'cancelled', message: 'm' },
    op: 'delete',
    expected: {
      title: 'Delete canceled',
      message: 'The delete operation was canceled.',
      suggestion: 'You can try again when ready.',
    },
  },
  {
    name: 'device_disconnected (copy)',
    error: { type: 'device_disconnected', path: '/p', side: null },
    op: 'copy',
    expected: {
      title: 'Device disconnected',
      message: 'The device was disconnected during the copy.',
      suggestion: 'Make sure the device is properly connected and try again.',
    },
  },
  {
    name: 'device_disconnected (delete)',
    error: { type: 'device_disconnected', path: '/p', side: null },
    op: 'delete',
    expected: {
      title: 'Device disconnected',
      message: 'The device was disconnected during the delete.',
      suggestion: 'Make sure the device is properly connected and try again.',
    },
  },
  {
    name: 'device_disconnected (trash)',
    error: { type: 'device_disconnected', path: '/p', side: null },
    op: 'trash',
    expected: {
      title: 'Device disconnected',
      message: 'The device was disconnected during the move to trash.',
      suggestion: 'Make sure the device is properly connected and try again.',
    },
  },
  {
    name: 'read_error (trash)',
    error: { type: 'read_error', path: '/p', message: 'm' },
    op: 'trash',
    expected: {
      title: 'Couldn’t move to trash',
      message: 'Couldn’t read from the source.',
      suggestion: 'Try again. If the problem persists, check the technical details below.',
    },
  },
  {
    name: 'write_error (move)',
    error: { type: 'write_error', path: '/p', message: 'm' },
    op: 'move',
    expected: {
      title: 'Couldn’t move',
      message: 'Couldn’t write to the destination.',
      suggestion: 'Try again. If the problem persists, check the technical details below.',
    },
  },
  {
    name: 'io_error (copy)',
    error: { type: 'io_error', path: '/p', message: 'm' },
    op: 'copy',
    expected: {
      title: 'Couldn’t copy',
      message: 'Couldn’t copy the file.',
      suggestion: 'Try again. If the problem persists, check the technical details below.',
    },
  },
  {
    name: 'io_error (move)',
    error: { type: 'io_error', path: '/p', message: 'm' },
    op: 'move',
    expected: {
      title: 'Couldn’t move',
      message: 'Couldn’t move the file.',
      suggestion: 'Try again. If the problem persists, check the technical details below.',
    },
  },
  {
    name: 'io_error (trash)',
    error: { type: 'io_error', path: '/p', message: 'm' },
    op: 'trash',
    expected: {
      title: 'Couldn’t move to trash',
      message: 'Couldn’t move the file to trash.',
      suggestion: 'Try again. If the problem persists, check the technical details below.',
    },
  },
  {
    name: 'permission_denied (move → default suggestion)',
    error: {
      type: 'permission_denied',
      path: '/p',
      message: 'm',
      errno: null,
      refusal: 'unclassified',
      refusedFolder: null,
      side: null,
    },
    op: 'move',
    expected: {
      title: 'Couldn’t access this location',
      message: 'You don’t have permission to move files here.',
      suggestion:
        'Check that you have write access to the destination folder. You may need to unlock the device or change folder permissions.',
    },
  },
  {
    name: 'permission_denied (trash, macOS)',
    error: {
      type: 'permission_denied',
      path: '/p',
      message: 'm',
      errno: null,
      refusal: 'unclassified',
      refusedFolder: null,
      side: null,
    },
    op: 'trash',
    mac: true,
    expected: {
      title: 'Couldn’t access this location',
      message: 'You don’t have permission to move files to the trash here.',
      suggestion:
        'Check that you have write access to the parent folder. The file may be locked. Unlock it in Finder (Get Info > uncheck Locked) and try again.',
    },
  },
  // The fallback (catch-all) path: an unrecognized error type. `delete_pending`
  // and all typed variants above are recognized, so use a fabricated type to
  // hit the `default` branch and pin its per-operation copy.
  {
    name: 'fallback (copy)',
    error: { type: 'totally_unknown' } as unknown as WriteOperationError,
    op: 'copy',
    expected: {
      title: 'Couldn’t copy',
      message: 'Something went wrong while copying.',
      suggestion: 'Try again, or check the technical details below for more information.',
    },
  },
  {
    name: 'fallback (move)',
    error: { type: 'totally_unknown' } as unknown as WriteOperationError,
    op: 'move',
    expected: {
      title: 'Couldn’t move',
      message: 'Something went wrong while moving.',
      suggestion: 'Try again, or check the technical details below for more information.',
    },
  },
  {
    name: 'fallback (delete)',
    error: { type: 'totally_unknown' } as unknown as WriteOperationError,
    op: 'delete',
    expected: {
      title: 'Couldn’t delete',
      message: 'Something went wrong while deleting.',
      suggestion: 'Try again, or check the technical details below for more information.',
    },
  },
  {
    name: 'fallback (trash)',
    error: { type: 'totally_unknown' } as unknown as WriteOperationError,
    op: 'trash',
    expected: {
      title: 'Couldn’t move to trash',
      message: 'Something went wrong while moving to trash.',
      suggestion: 'Try again, or check the technical details below for more information.',
    },
  },
  {
    name: 'files_too_large_for_filesystem (one)',
    error: {
      type: 'files_too_large_for_filesystem',
      filesystem: 'fat32',
      maxSize: FAT_MAX,
      files: [{ name: 'movie.mkv', size: BIG_FILE }],
      totalCount: 1,
    },
    expected: {
      title: 'File too large for this drive',
      message: `movie.mkv is ${bigFileSize}, but this drive is formatted as FAT32, which can’t store files larger than ${fatMaxSize}.`,
      suggestion: 'To store files this large, use a drive formatted as exFAT, which has no such limit.',
    },
  },
  // The SOURCE refused, so "you don't have permission to copy files here" (which
  // points at the destination) would send the user to fix the half that was fine.
  {
    name: 'permission_denied (the source refused a copy)',
    error: {
      type: 'permission_denied',
      path: '/Volumes/share/private/a.txt',
      message: 'm',
      errno: null,
      refusal: 'unclassified',
      refusedFolder: null,
      side: 'source',
    },
    op: 'copy',
    expected: {
      title: 'Couldn’t access this location',
      message: 'You don’t have permission to read /Volumes/share/private/a.txt, so it can’t be copied.',
      suggestion: 'Check that you have access to this item and to the folder it’s in.',
    },
  },
  {
    name: 'permission_denied (the source refused a copy, and nobody said which file)',
    error: {
      type: 'permission_denied',
      path: '',
      message: 'm',
      errno: null,
      refusal: 'unclassified',
      refusedFolder: null,
      side: 'source',
    },
    op: 'copy',
    expected: {
      title: 'Couldn’t access this location',
      message: 'You don’t have permission to read this item, so it can’t be copied.',
      suggestion: 'Check that you have access to this item and to the folder it’s in.',
    },
  },
  {
    name: 'permission_denied (the source refused a move, macOS)',
    error: {
      type: 'permission_denied',
      path: '/Volumes/share/a.txt',
      message: 'm',
      errno: null,
      refusal: 'unclassified',
      refusedFolder: null,
      side: 'source',
    },
    op: 'move',
    mac: true,
    expected: {
      title: 'Couldn’t access this location',
      message: 'You don’t have permission to move this item out of its folder.',
      suggestion:
        'Check that you have write access to the parent folder. The file may be locked. Unlock it in Finder (Get Info > uncheck Locked) and try again.',
    },
  },
  // Everything a move copied arrived, and the switch stopped it from removing an original: ❌ not
  // the switch's own "start it again", which would only meet the files already there.
  {
    name: 'source_not_removed (direct connections switched off)',
    error: {
      type: 'source_not_removed',
      path: '/Volumes/media/a.jpg',
      landedAt: '/Users/me/photos/a.jpg',
      cause: { type: 'direct_connection_off', path: '/Volumes/media/a.jpg', volumeName: 'media' },
    },
    op: 'move',
    expected: {
      title: 'The copy arrived, but the original stayed',
      message:
        'Everything arrived at /Users/me/photos/a.jpg, but Cmdr couldn’t remove the original at /Volumes/media/a.jpg, so it’s in both places now. Nothing was lost.',
      suggestion:
        'Cmdr’s direct connection to media was switched off before the move was done. To finish the move, delete the original yourself.',
    },
  },
  // ❗ Never told to delete the original: the newer zip may hold a newer one than the copy, or none.
  {
    name: 'source_not_removed (out of a zip that changed meanwhile)',
    error: {
      type: 'source_not_removed',
      path: '/Users/me/a&b.zip/notes.txt',
      landedAt: '/Users/me/notes',
      cause: { type: 'archive_changed_meanwhile', path: '/Users/me/a&b.zip' },
    },
    op: 'move',
    expected: {
      title: 'The zip changed meanwhile',
      message:
        'Everything arrived at /Users/me/notes. The zip at /Users/me/a&amp;b.zip changed meanwhile, so Cmdr removed nothing from it.',
      suggestion:
        'The zip isn’t the one you started with anymore. Look at what’s in it now before you change it again.',
    },
  },
  // Said the same way whatever the operation was doing.
  {
    name: 'direct_connection_off',
    error: { type: 'direct_connection_off', path: '/Volumes/media/a.jpg', volumeName: 'media' },
    expected: {
      title: 'Direct connections were switched off',
      message:
        'Cmdr closed its direct connection to media, so this stopped partway. What was already done stays done, and nothing else was touched.',
      suggestion: 'To do the rest, start it again. If media isn’t connected anymore, open it from Servers first.',
    },
  },
  // cmdr-reports#17: the copy landed and a Finder-locked original refused to go.
  // The headline is that nothing was lost; the cause keeps its own advice.
  {
    name: 'source_not_removed (a locked original, macOS)',
    error: {
      type: 'source_not_removed',
      path: '/Users/me/a.jpg',
      landedAt: '/Volumes/archive/photos/a.jpg',
      cause: {
        type: 'permission_denied',
        path: '/Users/me/a.jpg',
        message: 'Operation not permitted (os error 1)',
        errno: 1,
        refusal: 'systemProtected',
        refusedFolder: null,
        side: 'source',
      },
    },
    op: 'move',
    mac: true,
    expected: {
      title: 'The copy arrived, but the original stayed',
      message:
        'Everything arrived at /Volumes/archive/photos/a.jpg, but Cmdr couldn’t remove the original at /Users/me/a.jpg, so it’s in both places now. Nothing was lost.',
      suggestion:
        'macOS protects this one itself, so administrator rights won’t change it. The item may be locked: select it in Finder, choose Get Info, and uncheck Locked. To finish the move, delete the original yourself.',
    },
  },
  {
    name: 'originals_kept_aside (one)',
    error: {
      type: 'originals_kept_aside',
      cause: { type: 'source_not_found', path: '/src/thing/b.txt' },
      recovered: [{ path: '/dst/thing', keptAt: '/dst/thing (recovered)', reason: 'folderTookName' }],
    },
    expected: {
      title: 'Your file is under a new name',
      message:
        'A folder took the name /dst/thing, so your file is now at /dst/thing (recovered). Nothing was thrown away. The file or folder you tried to copy no longer exists.',
      suggestion:
        'Open /dst/thing (recovered) to check it. Once you’ve moved the folder out of the way, you can rename your file back. It may have been moved, renamed, or deleted. Try refreshing the file list.',
    },
  },
  {
    name: 'originals_kept_aside (many, keeping the cause’s own advice)',
    error: {
      type: 'originals_kept_aside',
      cause: { type: 'insufficient_space', required: REQUIRED, available: AVAILABLE, volumeName: null },
      recovered: [
        { path: '/dst/one', keptAt: '/dst/one (recovered)', reason: 'folderTookName' },
        { path: '/dst/two', keptAt: '/dst/two (recovered)', reason: 'folderTookName' },
      ],
    },
    expected: {
      title: 'Your file is under a new name',
      message: `Folders took the names of 2 of your files, so those files are now under new names. Nothing was thrown away; the technical details below list every one. This needs up to ${requiredSize}, and the destination has ${availableSize} free.`,
      suggestion:
        'Check the details below for where each file is. Once you’ve moved the folders out of the way, you can rename them back. Files already at the destination may mean the copy needs less space. If the destination fills up, Cmdr stops and tells you. To be safe, free up some space or choose a different location.',
    },
  },
  {
    name: 'originals_kept_aside (one, the share dropped mid-replace)',
    error: {
      type: 'originals_kept_aside',
      cause: { type: 'server_connection_lost', path: '/nas/photos/a.jpg', volumeName: 'Testnas', gaveUpAfterSecs: 900 },
      recovered: [
        {
          path: '/nas/photos/a.jpg',
          keptAt: '/nas/photos/a.jpg.cmdr-temp-00000000-0000-0000-0000-000000000001',
          reason: 'replaceInterrupted',
        },
      ],
    },
    expected: {
      title: 'Your file is under a new name',
      message: `The connection dropped while Cmdr was replacing /nas/photos/a.jpg, so your original file is now at /nas/photos/a.jpg.cmdr-temp-00000000-0000-0000-0000-000000000001. Nothing was thrown away. Cmdr waited ${fifteenMinutes} for Testnas to come back, then stopped. It was copying a.jpg.`,
      suggestion:
        'Cmdr puts it back by itself the next time it reaches the share. To check it now, open /nas/photos/a.jpg.cmdr-temp-00000000-0000-0000-0000-000000000001. Check that the server is on and your network is up, then try again. Files that finished copying are already there.',
    },
  },
  {
    name: 'originals_kept_aside (many, the share dropped mid-replace)',
    error: {
      type: 'originals_kept_aside',
      cause: { type: 'server_connection_lost', path: '/nas/photos/a.jpg', volumeName: 'Testnas', gaveUpAfterSecs: 900 },
      recovered: [
        { path: '/nas/a.jpg', keptAt: '/nas/a.jpg.cmdr-temp-1', reason: 'replaceInterrupted' },
        { path: '/nas/b.jpg', keptAt: '/nas/b.jpg.cmdr-temp-2', reason: 'replaceInterrupted' },
      ],
    },
    expected: {
      title: 'Your file is under a new name',
      message: `The connection dropped while Cmdr was replacing 2 files, so their originals are now under temporary names. Nothing was thrown away; the technical details below list every one. Cmdr waited ${fifteenMinutes} for Testnas to come back, then stopped. It was copying a.jpg.`,
      suggestion:
        'Cmdr puts them back by itself the next time it reaches the share. To check them now, see the technical details below for where each file is. Check that the server is on and your network is up, then try again. Files that finished copying are already there.',
    },
  },
  {
    // Whether the new item has the name can't be told, and Cmdr won't move the old one back.
    name: 'originals_kept_aside (one, the replacing rename unanswered)',
    error: {
      type: 'originals_kept_aside',
      cause: { type: 'source_not_found', path: '/src/thing' },
      recovered: [{ path: '/nas/thing', keptAt: '/nas/thing (recovered)', reason: 'replaceUnanswered' }],
    },
    expected: {
      title: 'Your file is under a new name',
      message:
        'The connection dropped while Cmdr was replacing /nas/thing, so what was there before is now at /nas/thing (recovered). Nothing was thrown away. The file or folder you tried to copy no longer exists.',
      suggestion:
        'Once the share is back, check whether the new item arrived. If it didn’t, you can rename /nas/thing (recovered) back. It may have been moved, renamed, or deleted. Try refreshing the file list.',
    },
  },
  {
    name: 'originals_kept_aside (many, the replacing renames unanswered)',
    error: {
      type: 'originals_kept_aside',
      cause: { type: 'source_not_found', path: '/src/thing' },
      recovered: [
        { path: '/nas/one', keptAt: '/nas/one (recovered)', reason: 'replaceUnanswered' },
        { path: '/nas/two', keptAt: '/nas/two (recovered)', reason: 'replaceUnanswered' },
      ],
    },
    expected: {
      title: 'Your file is under a new name',
      message:
        'The connection dropped while Cmdr was replacing 2 items, so what was there before is now under new names. Nothing was thrown away; the technical details below list every one. The file or folder you tried to copy no longer exists.',
      suggestion:
        'Once the share is back, check which of the new items arrived. Where one didn’t, you can rename the old one back; the technical details below say where it is. It may have been moved, renamed, or deleted. Try refreshing the file list.',
    },
  },
  {
    // The original has its name again, so why the run stopped is the news.
    name: 'originals_kept_aside (a replacement that wasn’t finished)',
    error: {
      type: 'originals_kept_aside',
      cause: { type: 'insufficient_space', required: REQUIRED, available: AVAILABLE, volumeName: null },
      recovered: [{ path: '/nas/photos', keptAt: '/nas/photos (unfinished)', reason: 'replacementUnfinished' }],
    },
    expected: {
      title: 'The destination may not have enough space',
      message: `This needs up to ${requiredSize}, and the destination has ${availableSize} free. /nas/photos is back, because its replacement wasn’t finished. The part of the folder that had arrived is now at /nas/photos (unfinished).`,
      suggestion:
        'Files already at the destination may mean the copy needs less space. If the destination fills up, Cmdr stops and tells you. To be safe, free up some space or choose a different location.',
    },
  },
  {
    // Something else has the name, a file or a folder: words that fit both.
    name: 'originals_kept_aside (a replaced entry whose name something else took)',
    error: {
      type: 'originals_kept_aside',
      cause: { type: 'insufficient_space', required: REQUIRED, available: AVAILABLE, volumeName: null },
      recovered: [{ path: '/nas/photos', keptAt: '/nas/photos (recovered)', reason: 'nameTaken' }],
    },
    expected: {
      title: 'The destination may not have enough space',
      message: `This needs up to ${requiredSize}, and the destination has ${availableSize} free. Something else has the name /nas/photos now, so what was there before is at /nas/photos (recovered).`,
      suggestion:
        'Files already at the destination may mean the copy needs less space. If the destination fills up, Cmdr stops and tells you. To be safe, free up some space or choose a different location.',
    },
  },
  {
    // One entry off its name keeps the title and the advice; the finished replacement comes last.
    name: 'originals_kept_aside (one waiting for its share, one replaced)',
    error: {
      type: 'originals_kept_aside',
      cause: { type: 'source_not_found', path: '/src/thing/b.txt' },
      recovered: [
        { path: '/nas/old', keptAt: '/nas/old (recovered)', reason: 'leftOfReplaced' },
        { path: '/nas/two', keptAt: '/nas/two.cmdr-temp-1', reason: 'replaceInterrupted' },
      ],
    },
    expected: {
      title: 'Your file is under a new name',
      message:
        'The connection dropped while Cmdr was replacing /nas/two, so your original file is now at /nas/two.cmdr-temp-1. Nothing was thrown away. The file or folder you tried to copy no longer exists. /nas/old is replaced. What stayed of the old one is now at /nas/old (recovered).',
      suggestion:
        'Cmdr puts it back by itself the next time it reaches the share. To check it now, open /nas/two.cmdr-temp-1. It may have been moved, renamed, or deleted. Try refreshing the file list.',
    },
  },
  {
    name: 'originals_kept_aside (one, still in use)',
    error: {
      type: 'originals_kept_aside',
      cause: { type: 'source_not_found', path: '/src/thing/b.txt' },
      recovered: [{ path: '/dst/a.txt', keptAt: '/dst/a.txt.cmdr-temp-1', reason: 'inUse' }],
    },
    expected: {
      title: 'Your file is under a new name',
      message:
        'Your original file was in use, maybe by another app, so Cmdr couldn’t put it back at /dst/a.txt. It’s safe at /dst/a.txt.cmdr-temp-1. The file or folder you tried to copy no longer exists.',
      suggestion:
        'Close the app that’s using it. Cmdr puts your file back by itself, at the latest the next time it starts. To check it now, open /dst/a.txt.cmdr-temp-1. It may have been moved, renamed, or deleted. Try refreshing the file list.',
    },
  },
  {
    // Each reason says its own sentences, what the person has to act on first.
    name: 'originals_kept_aside (many, one per reason)',
    error: {
      type: 'originals_kept_aside',
      cause: { type: 'source_not_found', path: '/src/thing/b.txt' },
      recovered: [
        { path: '/dst/one', keptAt: '/dst/one (recovered)', reason: 'folderTookName' },
        { path: '/dst/two', keptAt: '/dst/two.cmdr-temp-1', reason: 'replaceInterrupted' },
        { path: '/dst/three', keptAt: '/dst/three.cmdr-temp-2', reason: 'inUse' },
      ],
    },
    expected: {
      title: 'Your file is under a new name',
      message:
        'A folder took the name /dst/one, so your file is now at /dst/one (recovered). Nothing was thrown away. Your original file was in use, maybe by another app, so Cmdr couldn’t put it back at /dst/three. It’s safe at /dst/three.cmdr-temp-2. The connection dropped while Cmdr was replacing /dst/two, so your original file is now at /dst/two.cmdr-temp-1. Nothing was thrown away. The file or folder you tried to copy no longer exists.',
      suggestion:
        'Open /dst/one (recovered) to check it. Once you’ve moved the folder out of the way, you can rename your file back. Close the app that’s using it. Cmdr puts your file back by itself, at the latest the next time it starts. To check it now, open /dst/three.cmdr-temp-2. Cmdr puts it back by itself the next time it reaches the share. To check it now, open /dst/two.cmdr-temp-1. It may have been moved, renamed, or deleted. Try refreshing the file list.',
    },
  },
  {
    name: 'files_too_large_for_filesystem (many)',
    error: {
      type: 'files_too_large_for_filesystem',
      filesystem: 'fat32',
      maxSize: FAT_MAX,
      files: [
        { name: 'a.mkv', size: BIG_FILE },
        { name: 'b.mkv', size: BIG_FILE },
        { name: 'c.mkv', size: BIG_FILE },
      ],
      totalCount: 3,
    },
    expected: {
      title: 'Some files are too large for this drive',
      message: `3 files are too large for this drive, which is formatted as FAT32 and can’t store files larger than ${fatMaxSize}.`,
      suggestion: 'To store files this large, use a drive formatted as exFAT, which has no such limit.',
    },
  },
]

describe('write-error copy parity (getUserFriendlyMessage renders the English catalog byte-for-byte)', () => {
  for (const c of cases) {
    it(c.name, () => {
      // A case without `mac` pins the English a Mac shows; `mac: false` pins the other-OS branch.
      setMacOS(c.mac ?? true)
      const actual = getUserFriendlyMessage(c.error, c.op ?? 'copy')
      expect(actual.title, `${c.name} title`).toBe(c.expected.title)
      expect(actual.message, `${c.name} message`).toBe(c.expected.message)
      expect(actual.suggestion, `${c.name} suggestion`).toBe(c.expected.suggestion)
    })
  }
})

/**
 * A per-operation key nobody wrote falls through `getMessage()` as the key itself, so the
 * person reads `errors.write.writeError.title.compress`. Every failure but
 * `lands_on_its_own_archive`, which only a copy or move out of an archive can meet.
 */
describe('a failed compress reads as sentences', () => {
  const reachable = cases.filter(({ error }) => error.type !== 'lands_on_its_own_archive')
  it.each(reachable.map(({ name, error }) => ({ name, error })))('$name', ({ error }) => {
    const { title, message, suggestion } = getUserFriendlyMessage(error, 'compress')
    expect([title, message, suggestion].filter((text) => text.includes('errors.write.'))).toEqual([])
  })
})
