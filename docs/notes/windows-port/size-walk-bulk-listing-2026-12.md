# The size walk's bulk listing on Windows: what to measure (2026-12)

A copy scan and "calculate size" read a local folder's sizes and file ids off each folder's own records, where they
opened every file before (#1830). How it works: `crates/cmdr-fs/DETAILS.md` § "A size walk lists in bulk". The tests
pass on GitHub's hosted Windows runner (NTFS and a loopback share, run 51213062286, 2026-12-23), but that's no machine
to time a disk on, so **the speed is unmeasured**; this note holds what to run and where the numbers go.

## Before the change

- **mami** (Windows 10, release build, 100,000 files of 15 bytes in 100 folders on `D:`, 2026-12-09). The copy scan took
  3.07 s warm and 14.33 s cold, the folder size count 2.96 s warm. Without the link count, but still with one open per
  file, they took 2.36 s, 13.55 s, and 2.24 s.
- **David's Dell Latitude 3420** (Windows 11, warm cache, 2026-12-09). Chrome's `User Data\Default` took Cmdr over 5 s
  and Total Commander under 1 s; the whole user profile took Cmdr 10–20 s and Total Commander about 4 s.

**Target**: within 1.5× of Total Commander on those two folders, on the Latitude.

## The walk alone

PowerShell, at the repo root. On mami, first read the builder hygiene in `docs/tooling/ci.md` § Windows lane.

```powershell
$env:CARGO_BUILD_JOBS = 2
cargo build --release -p cmdr-fs --example size_walk_bench
$b = "$(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' })\release\examples\size_walk_bench.exe"

# mami: the fixture from the "before" numbers, then five counted runs of each walk, warm
& $b gen D:\size-walk-fixture
& $b D:\size-walk-fixture 5

# The Latitude: the two folders with a target
& $b "$env:LOCALAPPDATA\Google\Chrome\User Data\Default" 5
& $b "$env:USERPROFILE" 5
```

It alternates "one read per file" (the walk before the change) with "size walk" (the shipped one), and prints each one's
median and totals. The totals may differ by files a program holds open for writing. For a cold number, restart Windows
and take the "run 0" line of the walk you want: "one read per file" always goes first and warms the cache for the other,
so a cold size walk needs the app.

## In the app, against Total Commander

On the Latitude, with a release build of Cmdr. Close Chrome first, so nothing is writing.

1. Put the cursor on `Default` in `%LOCALAPPDATA%\Google\Chrome\User Data`, press Space, and time it until the size
   settles. Repeat five times after the first, and take the median.
2. In Total Commander, do the same on the same folder with Space.
3. Repeat both on your folder in `C:\Users`.

## ReFS and shares

The hosted runner has neither a ReFS drive nor a real server. The tests take their volume from `TEMP`, so a ReFS drive
(a Dev Drive on Windows 11) holds them to its 128-bit ids:

```powershell
# Elevated, with R: a ReFS volume
New-Item -ItemType Directory -Force R:\tmp | Out-Null
$env:TEMP = 'R:\tmp'; $env:TMP = 'R:\tmp'
cargo nextest run -p cmdr-fs dir_read file_identity
cargo nextest run -p cmdr-local a_copy_scan
```

For a real server, point the walk at a folder on it. Near-equal times for the two walks mean that the server refuses the
query, and the walk read each file on its own:

```powershell
& $b \\testnas.local\share\folder 3
```

## Results

None yet.
