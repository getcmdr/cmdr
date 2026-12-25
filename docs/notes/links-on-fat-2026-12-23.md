# A folder with links on Linux's real FAT and exFAT drivers (2026-12-23)

The evidence behind `crates/cmdr-operations/src/transfer/DETAILS.md` § "Links a drive can't hold" (#1843), and how to
take it again.

## What the drivers answer

Ubuntu kernel 6.8.0-163 in QEMU, fresh 64 MB images from `mkfs.vfat -F32` and `mkfs.exfat`: `ln -s x probe` answers
`EPERM` ("Operation not permitted") on both, as root. An immutable folder (`chattr +i`) on any file system answers the
same number, so the engine asks the mount which one it met (`cmdr_local::refused_by_a_fat_driver`).

What the others answer: Windows' FAT and exFAT refuse a symlink and a junction with a code of their own
(`docs/notes/windows-port/real-windows-check-2026-12-09-usb.md`).

macOS holds links on both: on 27.0.1, with its FSKit `msdos` and `exfat` drivers and fresh `hdiutil` images, `ln -s` to
a file, to a folder, and to nowhere works, and the links are still there after a detach and a second attach. Only a hard
link is refused. So Cmdr on a Mac leaves nothing out on such a stick: a copy, a move, and a mirror land the links.

## What Cmdr does there

`crates/cmdr-operations/src/transfer/links_left_out_tests.rs`, module `real_stick`. Eight cells. The first six are green
on vfat and exfat under Linux; all eight are green on macOS's FAT32 and exFAT, where the test refuses the links itself,
since the driver wouldn't:

- **A copy** of a folder with links at three depths (to a file, to a folder outside, to nowhere), a picked link, and a
  picked file: everything but the five links arrives, and the ending counts five.
- **A move** of the same, by the staging engine: the links, and the folders that hold them, stay at the source with
  their targets as they were. Every other file is on the drive, byte for byte, and gone from the source.
- **A name already taken** by a file or folder, under Overwrite, Keep both, and Ask: nobody is asked, what stood there
  stays, and no `name (1)` appears.
- **One link picked alone**: refused, and the drive is as it was.
- **An undo** of the copy and of the move: the drive is empty again, and the source is whole.
- **A move stopped** at every fifth moment it reports: each file is at the source or on the drive, whole.
- **Look-alike names** (`NOTE.txt` beside `note.txt`, `café` in two spellings) that meet on the drive: each file is in
  one of the two places with its own bytes. Needs a source that tells such names apart, and passes unrun without one.

`macos_stick` repeats the copy, the move with its undo, and the look-alike names with the driver's own answer: the links
land. An undo of that move brings the files home and can't bring the links (they stay on the stick, and the ending
counts them), because the way back crosses drives.

`crates/cmdr-operations/src/synchronize/broken_link_tests.rs`,
`a_mirror_onto_a_real_stick_keeps_what_an_earlier_run_copied_through_a_link`: where links are refused, a mirror neither
deletes nor touches the files an earlier run copied through a link, and reports the links as left out. Where the drive
holds them, the link takes that copy's place.

## Taking it again

Boot a kernel that has the drivers, as `docs/notes/fat-folder-names-on-linux-2026-12-23.md` § "Taking it again" says,
with the filter `links_left_out_tests::real_stick`. On a machine whose kernel has them, mount an image and run
`CMDR_STICK_MOUNT=/mnt/stick cargo nextest run -p cmdr-operations --run-ignored only links_left_out_tests::real_stick`.
Both images take about 26 s together, boot included.

On a Mac: `hdiutil create -size 64m -fs ExFAT -volname CMDREX ex.dmg` (and `-fs "MS-DOS FAT32"`), attach it, and run the
same command with `CMDR_STICK_MOUNT=/Volumes/CMDREX` and the filter `real_stick macos_stick`. For the look-alike names,
point `TMPDIR` at a folder on a "Case-sensitive APFS" image. Detach once, with nothing open on it.
