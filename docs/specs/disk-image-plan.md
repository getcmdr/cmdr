# Disk images (`.dmg`), `.pkg`, and `.iso` as folders

Plan for [#1563](https://github.com/getcmdr/cmdr/issues/1563), written 2026-12-28. David said go that day, and piece 0
is done: `docs/notes/disk-image-proof-2026-12.md` has the verdict and the rules the reader follows. Pieces 1 and 2
(`.dmg`, HFS+ and APFS), `.iso`, and the outer level of a `.pkg` (piece 4) are built:
`crates/cmdr-archive/src/read/DETAILS.md` § "Disk images" and § "Installer packages".

## The short answer

- **Pure-Rust libraries now cover the whole stack**, both filesystems included. What's left for us is mostly glue.
- **They work on real images.** A throwaway program listed 10 makers' images over HTTP ranges with two unrelated library
  stacks. Nine gave the same file count in both; on the tenth (Brave, LZMA) one stack ran past 50 s. One file read from
  each of eight images came out byte-identical in both.
- **A listing is cheap, even from a server**: 0.1–0.3 MB for most HFS+ images, 0.7–1.2 MB for APFS, 2.9 MB for Brave, in
  two to seven range reads, from images of 48–367 MB.
- **The catch is age.** The best-fitting family is five weeks old, has one author, and says itself that it has only been
  tested on generated images.

## What real downloads contain

24 current images, from the makers' GitHub releases and Oracle's site. Only the trailer, its property list, and the
first chunk were read. All 24 are UDIF; 23 use GPT, and Brave an Apple partition map.

- **HFS+, 20 images**: Obsidian, Rectangle, IINA, KeePassXC, Audacity, OBS, HandBrake, LocalSend, Podman Desktop, Brave,
  Ollama, Alacritty, DBeaver, Bruno, draw.io, UTM, Stats, balenaEtcher, Transmission, and Oracle's JDK 25.
- **APFS, four images**: Zed, kitty, Joplin, and Upscayl.
- Compression: zlib 17, bzip2 4 (KeePassXC, Audacity, HandBrake, Transmission), LZMA 2 (Brave, kitty), LZFSE 1 (OBS). No
  ADC. Chunks unpack to at most 1 MiB, Brave's to 4 MiB.
- **HFS+ alone would do today, but not for long**: electron-builder, the usual packager for Electron apps, made
  [APFS its default in v27](https://www.electron.build/docs/dmg).
- The sample leans to open source: this environment blocks Google's, Mozilla's, Docker's, Slack's, and Zoom's download
  hosts. Published: Firefox [moved from bzip2 to LZMA](https://bugzilla.mozilla.org/show_bug.cgi?id=1880009).
- Oracle's image holds a `.pkg`. AWS CLI's and Node's `.pkg` files are xar around a gzipped payload, with a separate
  file list (`Bom`) of 0.1–0.7 MB beside it. No pbzx in those two.

## The crates

"Ranges" means it reads only what it needs, through offsets or seeks. "Fuzzed" means its repository has fuzz targets,
not how long they ran. Every license here can sit beside our BSL: `deny.toml` already allows MIT, Apache-2.0, and
MPL-2.0. MPL asks us to publish changes to its own files, not ours. No crate below links C unless noted.

| Layer      | Crate, version, last release                                           | License                     | Covers, and what it lacks                                                                          | Ranges         | `unsafe`   | Fuzzed                  |
| ---------- | ---------------------------------------------------------------------- | --------------------------- | -------------------------------------------------------------------------------------------------- | -------------- | ---------- | ----------------------- |
| UDIF       | `atlas-dmg` 26.2.0-a, 2026-12-24                                       | MPL-2.0                     | All five compressions, a 32 MiB chunk cache; no encryption                                         | yes, `&self`   | none       | yes, three targets      |
|            | `dmg-core` 0.1.5, 2026-08-06                                           | Apache-2.0                  | All five; the slow one on Brave                                                                    | yes            | none       | yes, two targets        |
|            | `udif` 0.7.1, 2026-12-27                                               | MIT                         | All five, checksums, writing; unpacks a whole partition at a time                                  | **no**         | none       | none                    |
|            | `dmgwiz` 1.1.1, `apple-dmg` 0.5.0 (2024)                               | MIT; MIT/Apache             | `dmgwiz` uses C `lzfse` and OpenSSL; `apple-dmg` has zlib only                                     | no             | none       | none                    |
| Codecs     | `compcol` 0.8.3, 2026-12-08 (**we ship it**)                           | MIT                         | Has ADC, bzip2, LZFSE, xz, and zlib features                                                       | streams        | none       | yes, a target per codec |
|            | `lzfse_rust` 0.2.1, 2026-04-14                                         | MIT/Apache                  | LZFSE and LZVN; pulled in by most filesystem crates here                                           | blocks         | **429**    | no targets              |
| Partitions | `atlas-partition` 26.2.0-a, 2026-12-24                                 | MIT/Apache                  | GPT, MBR, and Apple maps in one call                                                               | yes            | none       | yes, one target         |
|            | `gpt` 4.1.0 (2025), `gptman` 3.1.1, `apm-partition-core` 0.6.2         | MIT; MIT/Apache; Apache-2.0 | One map each                                                                                       | yes            | 1; 2; none | none                    |
| HFS+, HFSX | `atlas-hfsplus` 26.2.0-b, 2026-12-26                                   | MPL-2.0                     | Hard links, resource forks, xattrs, compressed files (zlib, LZVN, LZFSE), journal replay in memory | yes, `&self`   | none       | yes, five targets       |
|            | `hfsplus` 0.7.0, 2026-12-27                                            | MIT                         | Same, but **doesn't resolve hard links**, and unpacks a compressed file whole in memory            | yes, `&mut`    | none       | none                    |
|            | `hfsplus-core` 0.2.0, 2026-11-12                                       | Apache-2.0                  | The basics, for forensics                                                                          | yes            | none       | yes, seven targets      |
| APFS       | `atlas-apfs` 26.2.0-a, 2026-12-24                                      | MPL-2.0                     | Several volumes, snapshots, clones, sparse and compressed files                                    | yes, `&self`   | none       | yes, four targets       |
|            | `apfs` 0.6.0, 2026-12-27                                               | MIT                         | Several volumes, sealed volumes, compressed files; no snapshots                                    | yes, `&mut`    | none       | none                    |
|            | `apfs-core` 0.3.0, 2026-11-12; `hadris-apfs` 3.0.0-rc.5                | Apache-2.0; MIT             | Both read encrypted volumes too; `hadris-apfs` calls itself experimental                           | yes            | none       | yes, both               |
| `.pkg`     | `xara` 0.5.0, `pbzx` 0.5.4, both 2026-12                               | MIT                         | xar and packages; pbzx with cpio inside                                                            | yes; streams   | none       | none                    |
|            | `apple-xar` 0.20.0, `cpio-archive` 0.10.0 (2024)                       | MPL-2.0                     | Good formats, heavy: `apple-xar` brings signing and an HTTP client, and links C `xz2`              | yes; streams   | 1; none    | none                    |
|            | `cpio` 0.5.0, 2026-12-21; `apple-bom` 0.3.0 (2024)                     | MIT; MIT/Apache             | cpio streams; the `Bom` file list                                                                  | streams; whole | none       | none                    |
| ISO 9660   | `atlas-iso9660` 26.2.0-a; `lamfold-iso` 0.2.0; `hadris-iso` 3.0.0-rc.5 | MPL-2.0; MIT/Apache; MIT    | Joliet and Rock Ridge in all three                                                                 | yes            | none       | yes, all three          |
|            | `cdfs` 0.2.3 (2023)                                                    | MIT/Apache                  | Joliet and Rock Ridge, dormant                                                                     | yes            | 2          | none                    |
| UDF        | `atlas-udf` 26.2.0-a; `hadris-udf` 3.0.0-rc.5; `lamfold-udf` 0.2.0     | MPL-2.0; MIT; MIT/Apache    | `atlas` reads every partition kind; `lamfold` only plain ones                                      | yes            | none       | yes, all three          |

- **`atlas-*`**: 45 commits since 2026-11-25 on `atlas-hfsplus`, one author. Every filesystem in it answers one
  `FileSystem` trait over one `BlockSource`, which is nearly our `ArchiveByteSource`. So `.iso` and UDF come through the
  same glue as `.dmg`. Costs: letter-suffixed versions (pin each with `=`), and its write code compiles in too.
- **`Dil4rd/dpp`** (`udif`, `hfsplus`, `apfs`, `xara`, `pbzx`): 360 commits since 2026-02, about five contributors, MIT.
  No hard links on HFS+ and no range reads in `udif`, so better as the second reader in our tests.

## What carries over from `cmdr-archive`

- **As is**: `ArchiveByteSource` with its remote handle, read-ahead, and tail cache (256 KiB covers the trailer and
  every property list seen, at most 115 KB); the index cache; streaming reads off the executor; the copy scan; links,
  modes, and xattrs on an extract; quarantine from the image onto what's copied out; the pane, search, and viewer paths.
- **With changes**: formats are confirmed by a file's FIRST 512 bytes, and a `.dmg` says what it is in its LAST 512. The
  tree caps apply after a parser hands over its list, so our walk has to count as it goes. The name sanitizer splits at
  `\`, which is a legal character in Mac names.
- **Not at all**: the format parsers, the codecs around them, and everything on the write side.

## What we'd write

| Piece                                                                                         | Size | Lines, est. (code + tests) | What a person gets                                                                   |
| --------------------------------------------------------------------------------------------- | ---- | -------------------------- | ------------------------------------------------------------------------------------ |
| 0. Proof on a Mac: our read against the mounted image, for about 20 images                    | S    | 300                        | Nothing yet. It decides whether the libraries are good enough                        |
| 1. `.dmg` with HFS+: adapter, trailer check, walk, reads, xattrs, routing, texts, fuzz target | M    | 1,000 + 900                | Browse, view, search, and copy an app out of 20 of the 24 images, also from a server |
| 2. APFS behind the same seam, with a folder per volume if there are several                   | S    | 200 + 400                  | The other four, and most new Electron apps                                           |
| 3. `.iso`: ISO 9660, then UDF                                                                 | S    | 250 + 400                  | Linux and Windows installer discs, on every platform                                 |
| 4. `.pkg` as its outer xar                                                                    | S    | 350 + 300                  | See the parts, scripts, and packages inside an installer                             |
| 5. `.pkg` payload as a folder: gzip or pbzx, then cpio                                        | M    | 600 + 600                  | See and copy the files an installer would install                                    |

- Piece 5 reads front to back like a `.tar.gz`: opening one file unpacks everything before it. The `Bom` could give the
  list alone from under 1 MB, which matters on a server.
- **Writing the parsers ourselves instead**: UDIF and partitions M (about 900 lines), HFS+ L (3,000), APFS XL (5,000),
  plus as much again in tests. Judged by the libraries' own size.
- **Stays out**: encrypted images, `.sparseimage`, `.sparsebundle`, ASIF, writing, snapshots, and classic HFS. Each gets
  a clear message and "Open in app".

## Risks

- **Wrong bytes without a sign.** The worst case, since a copy would look fine. Hence piece 0, the second reader in
  tests, and checking the size we got against the size listed.
- **A broken app after copying.** A Mac has to show that a copied `.app` passes `codesign --verify --deep --strict`,
  which needs links, modes, and xattrs right, and that Gatekeeper still asks about it.
- **Hostile sizes.** `atlas-dmg` allows a 256 MiB property list and 64 MiB chunks. Check the trailer first and cap the
  list at 8 MiB. A few bytes can claim a huge empty file: it streams, but the free-space check must see the claim.
- **Loops and depth.** Folder hard links on HFS+ and crafted APFS records can make a folder contain itself. Our walk
  needs a visited set and the depth and node caps while walking, and it's where cancel stops a library call.
- **Hard links** list and copy as separate files, as a tar's do. **Resource forks** travel as xattrs. **Compressed
  files** must be recognized, or they read as empty; a type we don't know is refused.
- **`lzfse_rust`'s `unsafe`** would face hostile bytes. Ask upstream for a switch to a safe decoder, or patch it.
- **Fuzzing**: one `disk_image` target over the whole image and over the bare volume, so mutations get past the
  compression, seeded with small `hdiutil` images of each kind. An hour before piece 1 ships, then the nightly lane.
- **The crate goes quiet.** All use sits behind one module, as RAR's decoder does, and MPL lets us carry a copy.

## Recommendation

**(b), on libraries instead of our own parsers, starting with pieces 0 to 2.** The hard part exists and read every real
image we tried, and unlike (a) it works on servers and off macOS for about the size of a normal archive format. If piece
0 finds one wrong byte in the `atlas` crates that upstream can't explain, stop and take (a), through `diskutil image`
since [`hdiutil` is deprecated in macOS 27](https://www.iru.com/blog/apple-is-deprecating-hdiutil).
