//! Predicates for "is macOS TCC what's blocking this path?"
//!
//! TCC gates access at an ANCHOR, never per subfolder. `SystemPolicyNetworkVolumes`
//! covers a whole mounted share; the per-folder services cover `~/Downloads` and its
//! siblings; a FileProvider grant covers one cloud domain's tree. Everything below an
//! anchor rides on that one grant, so an open anchor means TCC is already satisfied
//! for the entire subtree.
//!
//! Two layers, and callers should be deliberate about which one they want:
//!
//! 1. [`tcc_anchor`] (boolean shorthand: [`is_potentially_tcc_restricted`]) is a coarse
//!    FILTER answering "which gate would cover this path, if any?". USB drives, project
//!    folders, and ordinary mode-0700 directories have no anchor. Use it when there's no
//!    observed denial to reason about, for example to decide whether stat'ing a path
//!    might raise a TCC prompt.
//! 2. [`tcc_denial_is_plausible`] is the question an observed `PermissionDenied` should
//!    ask. It finds the anchor and probes whether the anchor ITSELF is shut. An anchor
//!    that opens fine means the grant is in hand and the refusal came from the
//!    filesystem's own permissions (a root-owned `lost+found` on an SMB share, say),
//!    which no amount of Full Disk Access will change.
//!
//! Classifying a denial with layer 1 alone is how a plain remote permission problem ends
//! up telling the user to open System Settings, where there is nothing to grant.
//!
//! On non-macOS platforms TCC doesn't exist, so everything here returns `false` / `None`.
//! Callers don't need to cfg-guard.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Home-relative prefixes for paths that macOS guards via TCC. A path
/// matches when, after home expansion, the input equals OR is a descendant
/// of one of these (component-wise prefix, not a string `starts_with`).
///
/// Sources:
/// - Per-folder TCC services:
///   `kTCCServiceSystemPolicy{Downloads,Documents,Desktop,Pictures,Movies,Music}Folder`
/// - FDA-gated paths: Safari/Mail/Messages history live in `~/Library/`
/// - FileProvider TCC: `~/Library/Mobile Documents/com~apple~CloudDocs` (iCloud) +
///   `~/Library/CloudStorage` (Dropbox/Drive/etc.)
/// - SystemPolicyAppData: `~/Library/Containers` + `~/Library/Group Containers`
const HOME_RELATIVE_PREFIXES: &[&str] = &[
    // Per-folder TCC services
    "Downloads",
    "Documents",
    "Desktop",
    "Pictures",
    "Movies",
    "Music",
    // Require FDA
    "Library/Safari",
    "Library/Mail",
    "Library/Messages",
    // iCloud Drive (FileProvider)
    "Library/Mobile Documents/com~apple~CloudDocs",
    // Third-party cloud storage (FileProvider)
    "Library/CloudStorage",
    // SystemPolicyAppData (third-party app containers, broad, gated by the EACCES check at the call site)
    "Library/Containers",
    "Library/Group Containers",
];

/// Home-relative prefixes whose real gate sits one component DEEPER than the prefix.
/// `~/Library/CloudStorage` lists fine with no grant at all; the FileProvider gate is
/// per DOMAIN (`.../Dropbox`, `.../GoogleDrive-you@example.com`), so the domain
/// directory is the anchor. `Library/Mobile Documents/com~apple~CloudDocs` needs no
/// entry here: that prefix already names the domain.
const FILE_PROVIDER_DOMAIN_ROOTS: &[&str] = &["Library/CloudStorage"];

/// Cached `$HOME` path. Set once at first call to [`tcc_anchor`] to avoid
/// repeated `dirs::home_dir()` syscalls.
static HOME_DIR: OnceLock<Option<PathBuf>> = OnceLock::new();

fn home_dir() -> Option<&'static Path> {
    HOME_DIR.get_or_init(dirs::home_dir).as_deref()
}

/// The path where the TCC gate covering `path` actually sits, or `None` when no gate
/// covers it. `path` is its own anchor when it IS the gated volume root or folder.
///
/// See the module doc for what an anchor means. `None` on non-macOS platforms and when
/// `$HOME` is unset.
pub fn tcc_anchor(path: &Path) -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    // Spellings the kernel reads as the same place: the Data volume's firmlink prefix, and a
    // name in another case or Unicode form (case-insensitive APFS, NFC vs NFD).
    let path = crate::name_fold::without_data_volume(path);
    // Network volumes are checked FIRST: a `$HOME` that itself lives on a mounted share
    // would otherwise take the home branch and miss the gate that really applies.
    if let Some(volume_root) = network_volume_root(&path) {
        return Some(volume_root);
    }
    let home = home_dir()?;
    home_relative_anchor(&strip_folded(&path, home)?, home)
}

/// Returns `true` if some TCC gate covers `path`. A coarse filter: it says nothing about
/// whether that gate is currently shut. Use [`tcc_denial_is_plausible`] to classify an
/// observed permission denial.
pub fn is_potentially_tcc_restricted(path: &Path) -> bool {
    tcc_anchor(path).is_some()
}

/// Returns `true` when macOS TCC is a plausible cause of a permission denial on `path`.
///
/// Requires a gate to cover `path` AND that gate to be shut. A denial below an anchor
/// that opens fine came from the filesystem's own permissions or, on a share, from the
/// file server, so pointing the user at System Settings would send them nowhere.
///
/// Costs one directory read on the anchor, so call it from error paths, not hot loops.
pub fn tcc_denial_is_plausible(path: &Path) -> bool {
    tcc_denial_is_plausible_with(path, read_is_denied)
}

/// [`tcc_denial_is_plausible`] with the anchor probe injected, so the decision logic is
/// testable without a real gated folder or a live network mount.
fn tcc_denial_is_plausible_with(path: &Path, anchor_is_shut: impl Fn(&Path) -> bool) -> bool {
    let Some(anchor) = tcc_anchor(path) else {
        return false;
    };
    // The caller observed a denial on `path`; when `path` IS the gate, that denial is
    // the probe. Re-reading it would only repeat what we already know.
    if anchor == path {
        return true;
    }
    anchor_is_shut(&anchor)
}

/// Whether reading `dir` is refused. Only `PermissionDenied` counts: a directory that's
/// missing or otherwise unreadable isn't a grant we're lacking.
///
/// Opening a directory can succeed where READING it doesn't, so `read_dir` alone is not
/// the probe. A `lost+found` on a mounted SMB share hands back a handle and only refuses
/// at the first `readdir`; probing with `read_dir` alone calls that folder open. So pull
/// the first entry too.
pub fn read_is_denied(dir: &Path) -> bool {
    let denied = |e: &std::io::Error| e.kind() == std::io::ErrorKind::PermissionDenied;
    match crate::dir_read::read_dir(dir) {
        Err(e) => denied(&e),
        Ok(mut entries) => matches!(entries.next(), Some(Err(e)) if denied(&e)),
    }
}

/// `path` below `base`, component by component, names compared as the filesystem does (case and
/// Unicode form folded): what remains, or `None`. The shared comparison, at TCC's folding.
fn strip_folded(path: &Path, base: &Path) -> Option<PathBuf> {
    crate::name_fold::strip_folded(path, base, crate::name_fold::Folding::Folded)
}

/// The anchor for a `$HOME`-relative path, given `rest` (the path with `$HOME` stripped)
/// and the `home` it was stripped from. Split out so tests can drive it with a fake home,
/// which the `OnceLock` cache otherwise makes impossible.
fn home_relative_anchor(rest: &Path, home: &Path) -> Option<PathBuf> {
    let prefix = HOME_RELATIVE_PREFIXES
        .iter()
        .find(|prefix| strip_folded(rest, Path::new(prefix)).is_some())?;
    let mut anchor = home.join(prefix);
    if FILE_PROVIDER_DOMAIN_ROOTS.contains(prefix) {
        // Reach one level in for the domain. A path that stops at the bare prefix has no
        // domain component, and stays its own anchor.
        if let Some(domain) =
            strip_folded(rest, Path::new(prefix)).and_then(|r| r.components().next().map(|c| c.as_os_str().to_owned()))
        {
            anchor.push(domain);
        }
    }
    Some(anchor)
}

/// Returns `true` for `/Volumes/<share>` (or descendants) where the
/// underlying filesystem is one of the network types macOS gates via the
/// `SystemPolicyNetworkVolumes` TCC service: `smbfs`, `afpfs`, `nfs`.
///
/// Reads the fs type from the kernel's mount table ([`network_share_of`]), so it
/// never waits on the server. `false` on non-macOS platforms.
pub fn is_network_volume_path(path: &Path) -> bool {
    network_share_of(path).is_some()
}

/// Whether an observed permission denial on `path` came from a mounted share's file
/// server: the path is on one, and TCC isn't what's shut. The answer the pane's
/// `remote_permission_denied` reason gives, for callers that word their own advice.
pub fn mounted_share_refused(path: &Path) -> bool {
    is_network_volume_path(path) && !tcc_denial_is_plausible(path)
}

/// The network filesystem a mounted share speaks, as the mount table names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkFilesystem {
    /// `smbfs`, or `cifs`.
    Smb,
    /// `afpfs`.
    Afp,
    /// `nfs`.
    Nfs,
}

impl NetworkFilesystem {
    /// The network filesystem behind a `f_fstypename`, or `None` for anything else.
    pub fn from_fs_type(fs_type: &str) -> Option<Self> {
        match fs_type {
            "smbfs" | "cifs" => Some(Self::Smb),
            "afpfs" => Some(Self::Afp),
            "nfs" => Some(Self::Nfs),
            _ => None,
        }
    }
}

/// A mounted network share: where it's mounted, and what it speaks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkShare {
    /// The mount point, `/Volumes/<share>`.
    pub root: PathBuf,
    /// The share's filesystem.
    pub filesystem: NetworkFilesystem,
    /// What the kernel's mount table says it was mounted from (`f_mntfromname`):
    /// `host:/export` for NFS, `//user@host/share` for SMB.
    pub mounted_from: String,
}

/// The mounted network share `path` sits on, as `/Volumes/<share>`. See
/// [`is_network_volume_path`] for the filesystem types this recognizes.
///
/// ❗ The fs type comes from `getfsstat(MNT_NOWAIT)`, ❌ never a `statfs` on the share:
/// `statfs` asks the server, so an NFS server refusing this Mac answers it with the
/// same `EPERM` the listing got, and the share stopped looking like one. That sent the
/// refusal to the local "No permission" advice (getcmdr/cmdr#1651). A hung server
/// blocks a `statfs` too.
pub fn network_share_of(path: &Path) -> Option<NetworkShare> {
    #[cfg(target_os = "macos")]
    {
        let s = path.to_string_lossy();
        if !s.starts_with("/Volumes/") {
            return None;
        }
        let mut comps = path.components();
        // skip leading `/`
        let _ = comps.next();
        // `/Volumes`
        let _ = comps.next();
        // `<share>`
        let share = comps.next()?.as_os_str();
        let spelled = PathBuf::from("/Volumes").join(share);
        let (root, fs_type, mounted_from) = mount_at(&spelled)?;
        let filesystem = NetworkFilesystem::from_fs_type(&fs_type)?;
        Some(NetworkShare {
            root,
            filesystem,
            mounted_from,
        })
    }
    #[cfg(any(target_os = "linux", target_os = "windows", target_family = "wasm"))]
    {
        let _ = path;
        None
    }
}

/// The mounted network share `path` sits on, as its mount point.
fn network_volume_root(path: &Path) -> Option<PathBuf> {
    network_share_of(path).map(|share| share.root)
}

/// What is mounted exactly at `mount_point`, from the kernel's mount table: its
/// `(f_fstypename, f_mntfromname)`, like `("nfs", "host:/export")`.
/// `getfsstat(MNT_NOWAIT)` returns the cached table and never round-trips to a
/// filesystem, so a refusing or wedged server can't change or stall the answer.
/// `None` when nothing is mounted there or the table won't read.
#[cfg(target_os = "macos")]
fn mount_at(mount_point: &Path) -> Option<(PathBuf, String, String)> {
    use std::os::unix::ffi::OsStrExt;

    // SAFETY: the documented count query: a null buffer and zero size write nothing.
    let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    if count <= 0 {
        return None;
    }
    // Headroom for a mount that lands between the two calls.
    let capacity = count as usize + 4;
    let mut table: Vec<libc::statfs> = Vec::with_capacity(capacity);
    let bytes = libc::c_int::try_from(capacity * size_of::<libc::statfs>()).ok()?;
    // SAFETY: `table` has room for `capacity` records and `bytes` is exactly their length.
    let filled = unsafe { libc::getfsstat(table.as_mut_ptr(), bytes, libc::MNT_NOWAIT) };
    if filled <= 0 {
        return None;
    }
    // SAFETY: the kernel initialized `filled` records, clamped to the capacity.
    unsafe { table.set_len((filled as usize).min(capacity)) };
    // The kernel reads `/Volumes/share` and `/Volumes/Share` as one place on case-insensitive
    // APFS, so the mount point is matched folded, and answered as the table spells it.
    let wanted = crate::name_fold::fold_name(&mount_point.to_string_lossy()).into_owned();
    table.iter().find_map(|stat| {
        // SAFETY: both names are NUL-terminated inside their fixed arrays, and `stat`
        // outlives the borrows.
        let on = unsafe { std::ffi::CStr::from_ptr(stat.f_mntonname.as_ptr()) };
        (crate::name_fold::fold_name(&on.to_string_lossy()) == wanted.as_str()).then(|| {
            // SAFETY: as above.
            let fs_type = unsafe { std::ffi::CStr::from_ptr(stat.f_fstypename.as_ptr()) };
            // SAFETY: as above.
            let mounted_from = unsafe { std::ffi::CStr::from_ptr(stat.f_mntfromname.as_ptr()) };
            (
                PathBuf::from(std::ffi::OsStr::from_bytes(on.to_bytes())),
                fs_type.to_string_lossy().into_owned(),
                mounted_from.to_string_lossy().into_owned(),
            )
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestDir;
    use std::path::PathBuf;

    fn home() -> PathBuf {
        dirs::home_dir().unwrap_or_else(|| PathBuf::from("/Users/test"))
    }

    /// Bypass the OnceLock cache for tests by calling the anchor lookup directly
    /// with a known home. Required because OnceLock only initializes once
    /// per process.
    fn anchor_under_home(path: &Path, home: &Path) -> Option<PathBuf> {
        home_relative_anchor(path.strip_prefix(home).ok()?, home)
    }

    fn match_under_home(path: &Path, home: &Path) -> bool {
        anchor_under_home(path, home).is_some()
    }

    #[test]
    fn matches_known_per_folder_tcc_paths() {
        let h = home();
        for name in ["Downloads", "Documents", "Desktop", "Pictures", "Movies", "Music"] {
            assert!(match_under_home(&h.join(name), &h), "{name}");
            assert!(match_under_home(&h.join(name).join("sub/file.txt"), &h), "{name}/sub");
        }
    }

    #[test]
    fn matches_fda_paths() {
        let h = home();
        assert!(match_under_home(&h.join("Library/Safari"), &h));
        assert!(match_under_home(&h.join("Library/Safari/History.db"), &h));
        assert!(match_under_home(&h.join("Library/Mail/V10/MailData"), &h));
        assert!(match_under_home(&h.join("Library/Messages/chat.db"), &h));
    }

    #[test]
    fn matches_cloud_paths() {
        let h = home();
        assert!(match_under_home(
            &h.join("Library/Mobile Documents/com~apple~CloudDocs"),
            &h
        ));
        assert!(match_under_home(
            &h.join("Library/Mobile Documents/com~apple~CloudDocs/Photos/IMG_0001.HEIC"),
            &h
        ));
        assert!(match_under_home(&h.join("Library/CloudStorage"), &h));
        assert!(match_under_home(&h.join("Library/CloudStorage/Dropbox/file.txt"), &h));
        assert!(match_under_home(
            &h.join("Library/CloudStorage/GoogleDrive-foo@bar/x"),
            &h
        ));
    }

    #[test]
    fn matches_app_data_paths() {
        let h = home();
        assert!(match_under_home(
            &h.join("Library/Containers/com.apple.Safari/Data"),
            &h
        ));
        assert!(match_under_home(
            &h.join("Library/Group Containers/group.com.example"),
            &h
        ));
    }

    #[test]
    fn rejects_partial_name_siblings() {
        let h = home();
        // Path with a sibling-like prefix should NOT match (it's not a real subpath of `Downloads`).
        assert!(!match_under_home(&h.join("DownloadsDecoy"), &h));
        assert!(!match_under_home(&h.join("DocumentsBackup"), &h));
        assert!(!match_under_home(&h.join("Library/SafariBackup"), &h));
    }

    #[test]
    fn rejects_unrelated_paths() {
        let h = home();
        assert!(!match_under_home(&h.join("Projects"), &h));
        assert!(!match_under_home(&h.join("Code/foo.rs"), &h));
        assert!(!match_under_home(&h.join(".config"), &h));
        assert!(!match_under_home(&h.join("Library/Caches"), &h));
        assert!(!match_under_home(&h.join("Library/Logs"), &h));
        assert!(!match_under_home(
            &h.join("Library/Application Support/com.example.app"),
            &h
        ));
    }

    #[test]
    fn rejects_paths_outside_home() {
        let h = home();
        assert!(!match_under_home(Path::new("/"), &h));
        assert!(!match_under_home(Path::new("/tmp"), &h));
        assert!(!match_under_home(Path::new("/Applications"), &h));
        assert!(!match_under_home(Path::new("/System/Library/Mail"), &h));
        // Non-network /Volumes paths (USB drives) don't match per-home rules
        assert!(!match_under_home(Path::new("/Volumes/USB-stick/Downloads"), &h));
    }

    #[test]
    fn empty_path_doesnt_match() {
        let h = home();
        assert!(!match_under_home(Path::new(""), &h));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn non_macos_always_false() {
        // The public predicate short-circuits to false on non-macOS regardless of path.
        let h = home();
        assert!(!is_potentially_tcc_restricted(&h.join("Downloads")));
        assert!(!is_network_volume_path(Path::new("/Volumes/share")));
    }

    // ── anchors ──────────────────────────────────────────────────────────

    #[test]
    fn per_folder_anchor_is_the_gated_folder_itself() {
        let h = home();
        assert_eq!(anchor_under_home(&h.join("Downloads"), &h), Some(h.join("Downloads")));
        assert_eq!(
            anchor_under_home(&h.join("Documents/taxes/2025/receipt.pdf"), &h),
            Some(h.join("Documents")),
            "a descendant anchors on the gated folder, not on itself"
        );
    }

    #[test]
    fn cloud_storage_anchor_reaches_the_provider_domain() {
        let h = home();
        // `~/Library/CloudStorage` itself needs no grant; each FileProvider domain
        // under it does, so the domain directory is the anchor.
        assert_eq!(
            anchor_under_home(&h.join("Library/CloudStorage/Dropbox/notes/todo.md"), &h),
            Some(h.join("Library/CloudStorage/Dropbox"))
        );
        assert_eq!(
            anchor_under_home(&h.join("Library/CloudStorage/GoogleDrive-x@y.com/f"), &h),
            Some(h.join("Library/CloudStorage/GoogleDrive-x@y.com"))
        );
        assert_eq!(
            anchor_under_home(&h.join("Library/CloudStorage"), &h),
            Some(h.join("Library/CloudStorage")),
            "the bare prefix has no domain to reach into"
        );
        // iCloud's prefix already names the domain, so it anchors on the prefix.
        assert_eq!(
            anchor_under_home(
                &h.join("Library/Mobile Documents/com~apple~CloudDocs/Photos/x.heic"),
                &h
            ),
            Some(h.join("Library/Mobile Documents/com~apple~CloudDocs"))
        );
    }

    // ── the anchor probe ─────────────────────────────────────────────────

    /// A directory that reads fine, and one that isn't there at all, are both "not
    /// refused". Only an actual refusal counts as a gate we're locked out of.
    ///
    /// The refusal case worth guarding can't be built here: a `lost+found` on an SMB
    /// share opens fine and only refuses at the first `readdir`, which is why
    /// `read_is_denied` pulls an entry. Reproducing it needs a live mount, so it's
    /// covered by `scripts/soak-smb.sh` and by the mode-0000 case below (which refuses
    /// at open, the other half of the same contract).
    #[test]
    fn read_is_denied_only_on_a_real_refusal() {
        let scratch = TestDir::new("tcc_probe_open");
        assert!(!read_is_denied(&scratch), "a readable dir is not refused");
        assert!(
            !read_is_denied(&scratch.join("no-such-child")),
            "a missing dir is not a grant we're lacking"
        );
    }

    #[cfg(unix)]
    #[test]
    fn read_is_denied_on_a_mode_0000_dir() {
        use std::os::unix::fs::PermissionsExt as _;

        let scratch = TestDir::new("tcc_probe_shut");
        let dir = scratch.join("shut");
        std::fs::create_dir(&dir).expect("create probe dir");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).expect("chmod 000");

        // Root bypasses mode bits entirely, and some filesystems ignore them outright,
        // so there'd be nothing to assert. Probing the dir directly answers "can this
        // process still read it?" for both cases at once, where an euid test only covers
        // the first (and would drag `libc`, a macOS-only dependency here, onto Linux).
        if crate::dir_read::read_dir(&dir).is_ok() {
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).expect("restore mode");
            return;
        }

        let denied = read_is_denied(&dir);

        // Restore before asserting: `TestDir`'s Drop can't remove a mode-0000 child, and
        // a failed assertion would otherwise leak the scratch tree.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).expect("restore mode");
        assert!(denied, "a mode-0000 dir must read as refused");
    }

    // ── denial plausibility ──────────────────────────────────────────────

    /// The bug this guards: TCC gates a whole tree, so a denial below an anchor that
    /// opens fine came from the filesystem, not from macOS. Telling the user to grant
    /// Full Disk Access would send them after a permission that's already theirs.
    // `tcc_anchor` short-circuits to `None` off macOS, where TCC doesn't exist.
    #[cfg(target_os = "macos")]
    #[test]
    fn denial_below_an_open_anchor_is_not_tcc() {
        let h = home();
        let path = h.join("Documents/root-owned-dir");
        assert!(
            match_under_home(&path, &h),
            "the path must be TCC-classified for this test to be meaningful"
        );
        assert!(!tcc_denial_is_plausible_with(&path, |_| false));
    }

    // `tcc_anchor` short-circuits to `None` off macOS, where TCC doesn't exist.
    #[cfg(target_os = "macos")]
    #[test]
    fn denial_below_a_shut_anchor_is_tcc() {
        let h = home();
        assert!(tcc_denial_is_plausible_with(&h.join("Documents/taxes"), |_| true));
    }

    /// A denial ON the gate needs no probe: the denial we're classifying IS the probe.
    // `tcc_anchor` short-circuits to `None` off macOS, where TCC doesn't exist.
    #[cfg(target_os = "macos")]
    #[test]
    fn denial_on_the_anchor_itself_skips_the_probe() {
        let h = home();
        assert!(tcc_denial_is_plausible_with(&h.join("Documents"), |_| {
            panic!("the anchor must not be re-probed when it is the denied path")
        }));
    }

    // `tcc_anchor` short-circuits to `None` off macOS, where TCC doesn't exist.
    #[cfg(target_os = "macos")]
    #[test]
    fn denial_on_an_ungated_path_is_never_tcc() {
        // No anchor, so the probe never runs however permissive it is.
        assert!(!tcc_denial_is_plausible_with(Path::new("/tmp/cmdr-plain/x"), |_| true));
    }

    #[test]
    fn network_volume_path_form_checks() {
        // We can't easily mount a real network share in unit tests, so just
        // verify the path-form rejection (the mount table is never read).
        // The positive case is covered by manual + integration testing.
        assert!(!is_network_volume_path(Path::new("/")));
        assert!(!is_network_volume_path(Path::new("/Users/test")));
        assert!(!is_network_volume_path(Path::new("/Volumes")));
        assert!(!mounted_share_refused(Path::new("/Users/test")));
        // Real path may or may not exist on the test machine; we only verify
        // it doesn't panic and returns a bool.
        let _: bool = is_network_volume_path(Path::new("/Volumes/Macintosh HD"));
    }

    #[test]
    fn network_filesystems_are_named_by_their_fs_type() {
        assert_eq!(NetworkFilesystem::from_fs_type("nfs"), Some(NetworkFilesystem::Nfs));
        assert_eq!(NetworkFilesystem::from_fs_type("smbfs"), Some(NetworkFilesystem::Smb));
        assert_eq!(NetworkFilesystem::from_fs_type("cifs"), Some(NetworkFilesystem::Smb));
        assert_eq!(NetworkFilesystem::from_fs_type("afpfs"), Some(NetworkFilesystem::Afp));
        assert_eq!(NetworkFilesystem::from_fs_type("apfs"), None);
        assert_eq!(NetworkFilesystem::from_fs_type("webdav"), None);
    }

    /// The mount table answers for a mount point without touching it: `/` is always in
    /// it, with what it was mounted from (a disk), and a folder that isn't a mount
    /// point isn't.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_mount_table_names_the_root_filesystem_and_nothing_below_it() {
        let (_, fs_type, mounted_from) = mount_at(Path::new("/")).expect("`/` is mounted");
        assert_eq!(fs_type, "apfs");
        assert!(mounted_from.starts_with("/dev/disk"), "{mounted_from}");
        assert!(mount_at(Path::new("/usr")).is_none());
    }

    /// A mount point spelled in another case is the same mount, answered as the table spells it
    /// (a share named `Share` is `/Volumes/share` to the kernel too).
    #[cfg(target_os = "macos")]
    #[test]
    fn a_mount_point_in_another_case_is_the_same_mount() {
        let (root, _, _) = mount_at(Path::new("/system/VOLUMES/data")).expect("the Data volume is mounted");
        assert_eq!(root, PathBuf::from("/System/Volumes/Data"));
    }
}

#[cfg(test)]
mod spelling_tests {
    use super::*;

    #[test]
    fn a_name_in_another_case_or_unicode_form_is_the_same_place() {
        let home = Path::new("/Users/test_user_1");
        for rest in ["documents/x", "DOWNLOADS", "Library/MESSAGES/chat.db", "library/safari"] {
            assert!(home_relative_anchor(Path::new(rest), home).is_some(), "{rest}");
        }
        let composed = Path::new("/h/Caf\u{e9}/x");
        assert_eq!(
            strip_folded(composed, Path::new("/h/Cafe\u{301}")),
            Some(PathBuf::from("x"))
        );
        assert_eq!(strip_folded(Path::new("/h/other"), Path::new("/h/Cafe\u{301}")), None);
    }
}

/// The evidence behind the Home folder row of an agent's grant: with `~/Library`, the Trash, and the
/// folders macOS asks about one by one left out, nothing in home is held back from a program without
/// Full Disk Access. The app's `grants::scope` leaves out what `LEFT_OUT` lists.
#[cfg(all(test, target_os = "macos"))]
mod home_row_probe {
    use super::*;

    const LEFT_OUT: &[&str] = &[
        "Library",
        ".Trash",
        "Desktop",
        "Documents",
        "Downloads",
        "Pictures",
        "Movies",
        "Music",
    ];
    /// Deep enough for what macOS guards by name, which sits near the top of a home folder.
    const LEVELS: usize = 4;

    /// macOS's own refusal is `EPERM`; a folder's permission bits answer `EACCES`.
    fn held_back(dir: &Path) -> bool {
        let refused = |error: &std::io::Error| error.raw_os_error() == Some(1);
        match crate::dir_read::read_dir(dir) {
            Err(error) => refused(&error),
            Ok(mut entries) => matches!(entries.next(), Some(Err(error)) if refused(&error)),
        }
    }

    fn folders_in(dir: &Path) -> Vec<PathBuf> {
        let Ok(entries) = crate::dir_read::read_dir(dir) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.path())
            .collect()
    }

    /// How to run it, and what came out: `docs/notes/agent-access/home-row-without-full-disk-access.md`.
    #[test]
    #[ignore = "reads the real home folder, from a terminal without Full Disk Access"]
    fn nothing_in_the_home_row_is_held_back_without_full_disk_access() {
        let home = home_dir().expect("a home folder");
        // The Mac's own, which is always there: an account nobody ever opened a window in has none in its home.
        assert!(
            held_back(Path::new("/Library/Application Support/com.apple.TCC")),
            "this terminal has Full Disk Access, so the probe can't tell: run it from one without"
        );
        let mut level: Vec<PathBuf> = folders_in(home)
            .into_iter()
            .filter(|dir| {
                !LEFT_OUT
                    .iter()
                    .any(|name| strip_folded(dir, &home.join(name)).is_some())
            })
            .collect();
        let mut shut = Vec::new();
        for _ in 0..LEVELS {
            shut.extend(level.iter().filter(|dir| held_back(dir)).cloned());
            level = level.iter().flat_map(|dir| folders_in(dir)).collect();
        }
        assert!(shut.is_empty(), "the Home row has to leave these out too: {shut:?}");
    }
}
