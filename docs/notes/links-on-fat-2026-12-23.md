# A folder with links on Linux's real FAT and exFAT drivers (2026-12-23)

The evidence behind `crates/cmdr-operations/src/transfer/DETAILS.md` § "Links a drive can't hold" (#1843), and how to
take it again.

## What the drivers answer

Ubuntu kernel 6.8.0-163 in QEMU, fresh 64 MB images from `mkfs.vfat -F32` and `mkfs.exfat`: `ln -s x probe` answers
`EPERM` ("Operation not permitted") on both, as root. An immutable folder (`chattr +i`) on any file system answers the
same number, so the engine asks the mount which one it met (`cmdr_local::refused_by_a_fat_driver`).

What the others answer: Windows' FAT and exFAT refuse a symlink and a junction with a code of their own
(`docs/notes/windows-port/real-windows-check-2026-12-09-usb.md`), and macOS makes links on both
(`crates/cmdr-operations/DETAILS.md`, `classify_link_creation_error`).

## What Cmdr does there

`crates/cmdr-operations/src/transfer/links_left_out_tests.rs`, module `real_stick`, on the same images. Six cells, all
green on vfat and on exfat:

- **A copy** of a folder with links at three depths (to a file, to a folder outside, to nowhere), a picked link, and a
  picked file: everything but the five links arrives, and the ending counts five.
- **A move** of the same, by the staging engine: the links, and the folders that hold them, stay at the source with
  their targets as they were. Every other file is on the drive, byte for byte, and gone from the source.
- **A name already taken** by a file or folder, under Overwrite, Keep both, and Ask: nobody is asked, what stood there
  stays, and no `name (1)` appears.
- **One link picked alone**: refused, and the drive is as it was.
- **An undo** of the copy and of the move: the drive is empty again, and the source is whole.

## Taking it again

Boot a kernel that has the drivers, as `docs/notes/fat-folder-names-on-linux-2026-12-23.md` § "Taking it again" says,
with the filter `links_left_out_tests::real_stick`. On a machine whose kernel has them, mount an image and run
`CMDR_STICK_MOUNT=/mnt/stick cargo nextest run -p cmdr-operations --run-ignored only links_left_out_tests::real_stick`.
Both images take about 26 s together, boot included.
