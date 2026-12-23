# What Linux's FAT, exFAT, and NTFS drivers make of a folder named `dir.` (2026-12-23)

The evidence behind `crates/cmdr-operations/src/refused_destination.rs` (#2296), and how to take it again on a machine
whose kernel has no such driver. What the same drivers do with a FILE's name:
`docs/notes/windows-port/name-rules-on-a-mac-2026-11-18.md`.

## What the drivers answer

Ubuntu kernels 6.8.0-163 and 7.0.0-56 in QEMU, fresh 64 MB images from `mkfs.vfat -F32`, `mkfs.exfat`, and `mkfs.ntfs`,
busybox's `mkdir`, `stat`, and `mv`. Both kernels answered the same everywhere.

| Asked for                        | vfat                    | exfat                   | exfat, `keep_last_dots` | ntfs3            | ntfs3, `windows_names` |
| -------------------------------- | ----------------------- | ----------------------- | ----------------------- | ---------------- | ---------------------- |
| `mkdir alone.`, no `alone`       | succeeds, makes `alone` | succeeds, makes `alone` | `EINVAL`                | makes `alone.`   | `EINVAL`               |
| `mkdir dir.` beside `dir`        | `EEXIST`                | `EEXIST`                | `EINVAL`                | makes `dir.`     | `EINVAL`               |
| `mkdir -p dir.` beside `dir`     | succeeds, makes nothing | succeeds, makes nothing | `EINVAL`                | makes `dir.`     | `EINVAL`               |
| `stat dir.` beside `dir`         | `dir`'s inode           | `dir`'s inode           | `ENOENT`                | its own inode    | `ENOENT`               |
| a write to `dir./new.txt`        | lands in `dir`          | lands in `dir`          | refused                 | lands in `dir.`  | refused                |
| `mkdir -p dir./sub` beside `dir` | makes `dir/sub`         | makes `dir/sub`         | `EINVAL`                | makes `dir./sub` | `EINVAL`               |
| `mkdir dots...`                  | makes `dots`            | makes `dots`            | `EINVAL`                | makes `dots...`  | `EINVAL`               |
| `mkdir "space "`                 | `EINVAL`                | keeps the space         | keeps the space         | keeps the space  | `EINVAL`               |

So on the default vfat and exfat mounts no answer from the driver says that `dir.` isn't there: a create, a lookup, and
a write all answer for `dir`. Only the name rules know, or two names opening one inode. ntfs3 keeps `dir.` and `dir`
apart, which is why a refused name that opens a folder of its own takes its files.

## What a Cmdr sync did with it

`crates/cmdr-operations/src/synchronize/real_fat_tests.rs` on the same images, two new files of a `dir.` landing one by
one, a `dir` holding `a.txt` already on the stick:

- **Before the fix**, vfat and exfat: nobody was asked, and `dir` held `a.txt`, `new.txt`, and `other.txt` after the
  run. A copy or move into a typed `dir.` put its file into `dir` the same way, and one into `new.` made `new`.
- **After it**, all three: one question about `dir.`, and a Skip leaves the stick as it was. A copy or move into a typed
  one is refused before anything is made. On ntfs3, a `dir.` that's already there takes its files.

## Taking it again

A container's kernel often has none of these drivers (`grep fat /proc/filesystems`) and no KVM either. QEMU's software
emulation boots a distribution's kernel all the same, in about 3 s to a shell:

1. `apt-get install qemu-system-x86 busybox-static dosfstools exfatprogs ntfs-3g zstd cpio`, then
   `apt-get download linux-image-unsigned-<version>-generic linux-modules-<version>-generic` (for 6.8, `ntfs3` and
   `exfat` sit in `linux-modules-extra-…`) and `dpkg -x` each into a folder.
2. An initramfs (`find . | cpio -oH newc | gzip`) of busybox, the modules unpacked with `zstd -d` (`exfat`, `ntfs3`,
   `nls_utf8`, `nls_iso8859-1`; vfat is built in), and an `/init` that loads them, mounts each `/dev/vd*`, and prints
   what it sees. For Cmdr's cells, add the stripped `cmdr-operations` test binary with the libraries `ldd` names, a
   tmpfs on `/tmp`, and run it with
   `CMDR_STICK_MOUNT=<the mount> … real_fat_tests --ignored --nocapture --test-threads=1`.
3. `qemu-system-x86_64 -accel tcg -cpu max -m 1500 -nographic -no-reboot -kernel <vmlinuz> -initrd <initrd> -append "console=ttyS0 quiet panic=-1" -drive file=<image>,format=raw,if=virtio …`,
   with `poweroff -f` at the end of `/init`.
