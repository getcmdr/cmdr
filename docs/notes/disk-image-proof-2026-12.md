# Do the pure-Rust libraries read disk images as macOS does? (#1563, 2026-12-28)

**Verdict: go**, with the six rules below. In 28 makers' images and 18 made ones, every file's bytes match the mount or
the library says it can't read the file. One wrong value came without an error: an APFS date before 1970. Plan:
`docs/specs/disk-image-plan.md`.

## Method

- `atlas-dmg`, `atlas-partition`, `atlas-hfsplus`, and `atlas-apfs`, all `=26.2.0-a`, on macOS 27.0.1, Apple silicon.
  `atlas-hfsplus` 26.2.0-b was under three days old; its changelog names one change, to an allocator.
- Each image attached read-only with `hdiutil`. For every entry, both directions: path, kind, size, SHA-256, link
  target, mode, modified date (ns), link count, extended attributes with the resource fork and Finder info, and the ACL.
- Not compared: owner and group (such a mount shows your own), and the inside of `.Trashes` in three images, which macOS
  refuses to open.
- Downloads: 47,622 entries, 35,053 files, 11.3 GB unpacked. None holds a hard link, resource fork, or ADC, so only the
  made images cover those.
- Made images: one edge-case set on HFS+, HFSX, APFS, and case-sensitive APFS, with HFS+ and APFS each as raw, ADC,
  zlib, bzip2, LZFSE, and LZMA; one APFS container with three volumes; one disk with three partitions; two from
  `-srcfolder`. The set: hard links, resource forks, every file-system compression type from 3 to 14 that macOS reads
  back, attributes up to 1 MB, odd Unicode, 5,000 files in a folder, sparse, empty, and fragmented files, clones, ACLs,
  a pipe, and odd dates.

## Downloads

"List" is every entry with its metadata; "Full" also hashes all data and attributes. One run each on a shared machine.
Memory is the peak.

| Image                   | Kind                                | MB  | Entries | Unpacked MB | List          | Full          |
| ----------------------- | ----------------------------------- | --- | ------- | ----------- | ------------- | ------------- |
| Obsidian 1.16.2         | HFS+, zlib                          | 234 | 637     | 529         | 0.02 s, 10 MB | 2.1 s, 26 MB  |
| Rectangle 2.0.7         | HFS+, zlib                          | 5   | 285     | 12          | 0.00 s, 6 MB  | 0.0 s, 16 MB  |
| IINA 1.5.2              | HFS+, zlib                          | 112 | 576     | 201         | 0.01 s, 7 MB  | 0.7 s, 20 MB  |
| Stats 3.1.6             | HFS+, zlib                          | 9   | 364     | 23          | 0.05 s, 14 MB | 0.1 s, 18 MB  |
| Alacritty 0.17.0        | HFS+, zlib                          | 6   | 22      | 15          | 0.02 s, 5 MB  | 0.1 s, 19 MB  |
| UTM 5.0.9-2             | HFS+, zlib                          | 305 | 1,275   | 1,394       | 0.38 s, 14 MB | 3.6 s, 25 MB  |
| VeraCrypt 1.26.7        | HFS+, zlib, Apple map               | 14  | 63      | 14          | 0.00 s, 6 MB  | 0.0 s, 14 MB  |
| CMake 3.20.0            | HFS+, zlib, license text            | 67  | 6,668   | 176         | 0.07 s, 15 MB | 0.9 s, 20 MB  |
| Oracle JDK 25           | HFS+, mostly raw                    | 209 | 4       | 209         | 0.00 s, 4 MB  | 0.1 s, 15 MB  |
| VLC 0.7.0               | HFS+, zlib, no map                  | 8   | 337     | 20          | 0.01 s, 5 MB  | 0.1 s, 9 MB   |
| VLC 0.8.6               | HFS+, zlib, Apple map               | 14  | 828     | 51          | 0.02 s, 6 MB  | 0.2 s, 9 MB   |
| Firefox 3.0             | HFS+, zlib, Apple map, license text | 18  | 459     | 47          | 0.00 s, 4 MB  | 0.2 s, 9 MB   |
| KeePassXC 2.8.0         | HFS+, bzip2                         | 47  | 175     | 124         | 0.12 s, 15 MB | 5.1 s, 25 MB  |
| Audacity 4.0.2          | HFS+, bzip2                         | 50  | 949     | 133         | 0.93 s, 21 MB | 5.8 s, 29 MB  |
| HandBrake 1.12.0        | HFS+, bzip2                         | 51  | 833     | 137         | 0.06 s, 13 MB | 3.1 s, 21 MB  |
| Transmission 4.1.5      | HFS+, bzip2                         | 12  | 723     | 24          | 0.05 s, 12 MB | 1.5 s, 24 MB  |
| VLC 3.0.21              | HFS+, bzip2                         | 49  | 1,844   | 138         | 0.14 s, 17 MB | 11.7 s, 24 MB |
| OBS Studio 33.0.3       | HFS+, LZFSE                         | 210 | 2,921   | 508         | 0.04 s, 15 MB | 1.0 s, 27 MB  |
| GIMP 3.0.0              | HFS+, LZFSE                         | 232 | 22,667  | 787         | 1.15 s, 18 MB | 3.7 s, 29 MB  |
| Brave 1.101.68          | HFS+, LZMA, Apple map               | 259 | 1,987   | 647         | 0.32 s, 31 MB | 18.3 s, 55 MB |
| Chrome, current         | HFS+, LZMA, Apple map               | 291 | 748     | 792         | 0.29 s, 25 MB | 16.6 s, 54 MB |
| Docker Desktop, current | HFS+, LZMA                          | 577 | 279     | 2,282       | 0.21 s, 30 MB | 34.3 s, 55 MB |
| Firefox, current        | HFSX, LZMA, Apple map               | 169 | 169     | 558         | 0.01 s, 6 MB  | 11.5 s, 36 MB |
| Zed 1.33.0              | APFS, zlib, license text            | 96  | 16      | 201         | 0.00 s, 5 MB  | 0.8 s, 22 MB  |
| Upscayl 2.15.0          | APFS, zlib                          | 385 | 303     | 799         | 0.01 s, 8 MB  | 2.6 s, 21 MB  |
| VirtualBox 7.1.0        | APFS, bzip2                         | 137 | 9       | 136         | 0.01 s, 5 MB  | 5.1 s, 22 MB  |
| kitty 0.51.1            | APFS, LZMA                          | 81  | 767     | 257         | 0.02 s, 7 MB  | 3.8 s, 23 MB  |
| calibre 8.0.0           | APFS, LZMA                          | 329 | 1,714   | 1,077       | 0.09 s, 12 MB | 17.3 s, 35 MB |

## Differences, all explained, and the rule each one gives us

1. **HFS+ Finder info has private fields.** The library returns all 32 bytes as stored; macOS blanks bytes 16–23 and
   28–31, and a link's type and creator (0–7). ❗ Copied as stored, Obsidian and OBS fail `codesign` ("Finder
   information, or similar detritus not allowed"). Blank them, and drop the attribute if nothing is left. With that, six
   copied apps (Obsidian, Firefox, OBS, VLC, calibre, Zed) pass `codesign --verify --deep --strict`.
2. **An APFS date before 1970 comes back as the year 2262, without an error.** The disk holds a signed number;
   `timestamp()` in `atlas-apfs` `volume.rs` reads it as unsigned and saturates to `i64::MAX`. Treat that value as "no
   date" until it's fixed upstream.
3. **HFS+ names** come composed (NFC), and with `/` where macOS shows `:`. `unicode::decompose` gives the stored name
   back exactly. Swap `/` for `:` before a name becomes a path.
4. **HFS+ odds and ends**: `.journal` and `.journal_info_block` are listed, macOS hides them; an unset mode is `None`,
   macOS shows 0755; a stored date before 1970 comes through, macOS shows 1970; an ACL is listed as
   `com.apple.system.Security`, macOS gives the same bytes through its ACL calls.
5. **LZBITMAP files (compression types 13 and 14) are refused** with a clear "not supported". No download has one.
6. **Damage can go unnoticed.** The library documents that it doesn't verify the image's checksums. With one byte
   flipped, zlib, bzip2, and LZMA chunks gave an error, but OBS (LZFSE) gave one wrong file silently, and so do raw
   chunks. macOS refused every damaged image. Damage under a link gives a target of `None`: treat it as an error.

## Not covered

Encrypted images, a journal that needs replay, folder hard links, HFS wrappers, snapshots, and Gatekeeper.

## Does Cmdr's own check call a good image damaged?

No. `check.rs` is stricter than the libraries (every sector covered once, each partition's CRC-32, the master one), so
13 downloads were read whole through `ArchiveIndex` with it on: Alacritty, Firefox, HandBrake, IINA, KeePassXC, kitty,
OBS Studio, Rectangle, Stats, Transmission, VLC 3.0.21 and 0.8.6, and Zed, all but the VLC ones the version current on
2026-12-28. All 7,223 files came out at their listed size and none was refused (release build, macOS 27.0.1).

## Discs (`.iso`, 2026-12-30)

`atlas-iso9660` and `atlas-udf` `=26.2.0-a` behind Cmdr's own reader (`disc.rs`), macOS 27.0.1. One made folder (2,501
files, 253 folders, one link, 153 MB; names up to 60 characters, accents, Japanese; sizes around the 2,048-byte block)
put on a disc five ways. Every path, size, SHA-256, and date compared, both directions.

- `hdiutil makehybrid -iso -joliet`, `-udf`, and both at once; `bsdtar --format iso9660` with Rock Ridge, and with
  Joliet too: 2,755 items each, nothing missing or extra, no size, hash, or date off, against the mount and the folder.
- `bsdtar` as the second reader agrees on four; it can't read a UDF-only disc.
- The one link: a Joliet disc from `hdiutil` holds it as a 7-byte file, which macOS and Cmdr both show. On its UDF discs
  the target is missing; macOS answers an error, Cmdr says it can't be read.
- Listing took 15–41 ms, listing and hashing everything 0.3–0.35 s (one run each).
- Modes: macOS invents 0755 on a disc that records none, Cmdr gives none.

## Packages (`.pkg`, 2026-12-30)

Compared on macOS 27.0.1, by script: our one-pass extract against `pkgutil --expand-full`, for a folder of about 2,755
items (153 MB, names in several scripts, links, empty files, deep folders) packed in each way Apple's tools have.

- `pkgbuild` with gzip, with `--compression latest` (pbzx), and with `--large-payload`: 2,758 to 2,760 items each, none
  missing, none extra, every file's size and SHA-256 the same. Against the folder they were made from: the same.
- `productbuild` with two of them: 5,521 items, the same.
- An 8,300 MiB file in a `--large-payload` package, in pieces of 1 GiB: the same SHA-256.
- Different on purpose: we list no mode for folders, as in every archive, and none for the few files whose package
  records none. Dates differ where `pkgutil` puts its own (links, and the folders it makes).
- Time on an M1, listing plus hashing every file: 0.35 s for the gzip one, 2.1 s for the pbzx one.
