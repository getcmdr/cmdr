//! The native boundary: an app path to the path an OS API opens, and back.
//!
//! The conversions themselves are pure and work on bytes (POSIX) and UTF-16 units
//! (Windows), so they compile everywhere and Linux CI tests the Windows arm as data. The
//! host wrappers ([`AppPath::to_native`], [`AppPathBuf::from_native`]) pick the arm this OS
//! needs and refuse the other flavor typed.
//!
//! Every refusal is typed ([`NativeRefusal`], [`NotAnAppPath`]), ❌ never an `Option` a
//! caller turns into "not found": a `None` would hide an alternate-data-stream-shaped name
//! or a POSIX path headed for Windows' current drive.

use std::borrow::Cow;

use super::escape::{self, EscapeRefusal, Namer};
use super::{AppPath, AppPathBuf, NotAnAppPath, PathFlavor, PathKind};

/// Why an app path can't go to an OS API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NativeRefusal {
    /// A scheme path: its volume talks to a server or a device, never this OS's files.
    #[error("not a path on this computer")]
    NotLocal,
    /// A path shaped for the other OS: a POSIX `/x` on Windows (Win32 would read it as the
    /// CURRENT drive's root) or a drive or UNC path on macOS or Linux.
    #[error("a path shaped for another OS")]
    WrongFlavor,
    /// A name holding a character Win32 can't store: `:` (❗ it would write an alternate
    /// data stream INSIDE another file), `*`, `?`, `"`, `<`, `>`, `|`, a control character,
    /// or NUL (on POSIX too: an MTP pick never reaches the OS).
    #[error("a name holding a character the OS can't store")]
    ForbiddenCharacter,
    /// A UNC server with a port (`//host:445/share`, `//host@445/share`): the Windows SMB
    /// client takes none in a path, so that text belongs to the app's own SMB backend.
    #[error("a UNC server with a port")]
    NoPortOnUnc,
    /// Past Win32's 32,767-unit ceiling, `\\?\` included. NTFS stops a little earlier and
    /// says so itself (`ERROR_FILENAME_EXCED_RANGE`).
    #[error("a path past the OS's length limit")]
    TooLong,
    /// A name escaped by the other alphabet: a raw byte can't become a UTF-16 unit, nor an
    /// unpaired surrogate a byte.
    #[error("a name the OS can't spell")]
    ForeignEscape,
    /// The path isn't canonical (a row-spelled value): it can't be converted
    /// faithfully, so it isn't converted at all.
    #[error("a path not in canonical form")]
    NotCanonical,
    /// [`AppPath::to_native_plain`]'s refusal: the plain form would name a different file.
    #[error("{0}")]
    NotPlainSafe(NotPlainSafe),
}

/// Why a Windows path has no plain (non-`\\?\`) form that names the same file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NotPlainSafe {
    /// A name ending in `.` or a space: Win32 strips it, so a plain `dup.` reads `dup`.
    #[error("a name ending in a dot or space, outside a long-path form")]
    TrailingDotOrSpace,
    /// A reserved device name, with or without an extension (`CON`, `con.txt`, `lpt1 .x`,
    /// `CONIN$`): the plain form opens the DEVICE (`nul.txt` writes nothing anywhere).
    #[error("a reserved device name, outside a long-path form")]
    ReservedName,
    /// Past 259 units: a shell API or a child process's working directory doesn't take the
    /// long-path opt-in.
    #[error("a path past 259 units, outside a long-path form")]
    TooLong,
}

impl From<EscapeRefusal> for NativeRefusal {
    fn from(_: EscapeRefusal) -> Self {
        NativeRefusal::ForeignEscape
    }
}

/// Win32's long-path prefix, and its UNC form.
const VERBATIM: &str = r"\\?\";
const VERBATIM_UNC: &str = r"\\?\UNC\";
/// Win32's whole-path ceiling, in UTF-16 units.
const WIN32_MAX_UNITS: usize = 32_767;
/// `MAX_PATH` less its NUL: the longest plain path every Win32 API takes.
const PLAIN_MAX_UNITS: usize = 259;

/// A character a Win32 name can't hold.
fn forbidden_on_windows(c: char) -> bool {
    matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|') || (c as u32) < 0x20
}

/// Whether `name` is a reserved device name, with or without an extension, as Win32 reads it:
/// the part before the first `.`, trailing spaces dropped, compared without case.
fn is_reserved_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"]
        .iter()
        .any(|device| stem.eq_ignore_ascii_case(device))
    {
        return true;
    }
    let Some((port, tail)) = stem.split_at_checked(3) else {
        return false;
    };
    if !port.eq_ignore_ascii_case("COM") && !port.eq_ignore_ascii_case("LPT") {
        return false;
    }
    let mut chars = tail.chars();
    matches!((chars.next(), chars.next()), (Some('0'..='9' | '¹' | '²' | '³'), None))
}

/// Whether a UNC server names a port: a `:` outside an IPv6 literal's brackets, or the WebDAV
/// redirector's `@` spellings.
fn server_has_port(server: &str) -> bool {
    let outside = match (server.starts_with('['), server.find(']')) {
        (true, Some(end)) => &server[end + 1..],
        _ => server,
    };
    outside.contains(':') || server.contains('@')
}

/// Which spelling of a Windows path [`AppPath::windows_units`] writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowsForm {
    /// `\\?\C:\x`: opens exactly the item it spells.
    Verbatim,
    /// `C:\x`, only where Win32 opens that very item.
    Plain,
    /// `C:\x` whatever its names are: what a listing under a plain folder reports.
    Reported,
}

/// Whether the plain native Windows path `native` (its `OsStr` encoding: UTF-8, plus WTF-8 for an
/// unpaired surrogate) holds a name Win32 reads as another: one ending in a period or a space, or
/// a device name. `false` for a verbatim path (`\\?\`, `\??\`, backslashes only), which Win32
/// takes as it is.
///
/// ❗ `\\.\C:\x\notes.` and `//?/C:/x/notes.` look verbatim and aren't: Win32 rewrites their names
/// like a plain path's (`GetFullPathNameW`; .NET's "File path formats on Windows systems", § "Skip
/// normalization"). Only their device names stand, since they're device paths already.
///
/// Asked per file call on Windows (`crate::disk`), so it allocates nothing.
pub fn plain_form_names_another(native: &[u8]) -> bool {
    if native.starts_with(br"\\?\") || native.starts_with(br"\??\") {
        return false;
    }
    let is_separator = |byte: &u8| matches!(byte, b'\\' | b'/');
    let is_device_path = matches!(native, [a, b, b'?' | b'.', c, ..] if [a, b, c].into_iter().all(is_separator));
    // A share's server is a host, no file name: `nas.local.` is a full DNS name, and a PC can be `con`.
    let is_unc = !is_device_path && matches!(native, [a, b, ..] if is_separator(a) && is_separator(b));
    let mut names = native.split(is_separator).skip(if is_unc { 3 } else { 0 });
    names.any(|name| {
        if matches!(name, b"" | b"." | b"..") {
            return false;
        }
        if name.ends_with(b".") || name.ends_with(b" ") {
            return true;
        }
        // A device name is ASCII up to its first period (or holds a superscript digit), so a name
        // that isn't text up to there is none.
        let stem = name.split(|&byte| byte == b'.').next().unwrap_or(name);
        !is_device_path && std::str::from_utf8(stem).is_ok_and(is_reserved_device_name)
    })
}

/// Whether `name` means itself in a plain Win32 path: no trailing dot or space (Win32 strips
/// one), and no device name (Win32 opens the device).
fn plain_safe(name: &str) -> Result<(), NativeRefusal> {
    if name.ends_with(['.', ' ']) {
        return Err(NativeRefusal::NotPlainSafe(NotPlainSafe::TrailingDotOrSpace));
    }
    if is_reserved_device_name(name) {
        return Err(NativeRefusal::NotPlainSafe(NotPlainSafe::ReservedName));
    }
    Ok(())
}

impl AppPath {
    /// The bytes a POSIX OS call takes for this path: the text with each byte escape
    /// decoded. Borrowed when there's none.
    ///
    /// # Errors
    ///
    /// [`NativeRefusal::NotLocal`] for a scheme path, `WrongFlavor` for a drive or UNC path,
    /// `ForbiddenCharacter` for a NUL (an MTP pick), `ForeignEscape` for a unit escape, and
    /// `NotCanonical` for a row-spelled value.
    pub fn to_native_posix(&self) -> Result<Cow<'_, [u8]>, NativeRefusal> {
        self.check_canonical()?;
        match self.text_kind() {
            PathKind::Posix => {}
            PathKind::Scheme => return Err(NativeRefusal::NotLocal),
            PathKind::Drive | PathKind::Unc => return Err(NativeRefusal::WrongFlavor),
        }
        if self.spelling().contains('\0') {
            return Err(NativeRefusal::ForbiddenCharacter);
        }
        Ok(escape::unescape_bytes(self.spelling())?)
    }

    /// The UTF-16 units of the verbatim path Win32 opens: `\\?\C:\x\y`, `\\?\UNC\server\share\x`.
    /// Verbatim on purpose: Win32 then neither strips a trailing dot or space nor reads a
    /// device name, so the path names exactly this file.
    ///
    /// # Errors
    ///
    /// `NotLocal`, `WrongFlavor` (a POSIX path), `ForbiddenCharacter`, `NoPortOnUnc`,
    /// `TooLong`, `ForeignEscape` (a byte escape), and `NotCanonical`.
    pub fn to_native_windows(&self) -> Result<Vec<u16>, NativeRefusal> {
        self.windows_units(WindowsForm::Verbatim)
    }

    /// The UTF-16 units of the plain path (no `\\?\`), for an API that can't take a verbatim
    /// one: the shell, a child process's working directory or arguments, a third-party crate.
    ///
    /// # Errors
    ///
    /// Everything [`Self::to_native_windows`] refuses, plus [`NativeRefusal::NotPlainSafe`]
    /// for every path whose plain form wouldn't name the same file. ❌ Never fall back to
    /// stripping `\\?\` by hand: that's exactly the wrong-file hazard.
    pub fn to_native_windows_plain(&self) -> Result<Vec<u16>, NativeRefusal> {
        self.windows_units(WindowsForm::Plain)
    }

    /// The UTF-16 units of the path as Windows itself reports it: plain, each name as it is, one
    /// Win32 would rewrite included (`C:\x\notes.`), as a folder listing under a plain root or a
    /// watcher hands it over. The spelling to HOLD, join, and compare a native path by.
    ///
    /// ❗ Not to open: `C:\x\notes.` opens `C:\x\notes`. A held path opens through
    /// [`crate::disk`], which goes verbatim where a name needs it.
    ///
    /// # Errors
    ///
    /// Everything [`Self::to_native_windows`] refuses. A path past 259 units is fine: `std` opens a
    /// plain one, and only the Shell and a child process need [`Self::to_native_windows_plain`]'s limit.
    pub fn to_native_windows_reported(&self) -> Result<Vec<u16>, NativeRefusal> {
        self.windows_units(WindowsForm::Reported)
    }

    /// The root's shape as the text spells it, whatever this host is: each native crossing
    /// names its own flavor, so `//server/share/x` crosses as UNC to Windows (and is refused
    /// by POSIX) on every host, where [`AppPath::kind`] reads it as this host does.
    fn text_kind(&self) -> PathKind {
        super::shape::root_of(self.spelling()).0
    }

    fn check_canonical(&self) -> Result<(), NativeRefusal> {
        super::parse::validate_canonical_any(self.spelling()).map_err(|_| NativeRefusal::NotCanonical)
    }

    fn windows_units(&self, form: WindowsForm) -> Result<Vec<u16>, NativeRefusal> {
        let verbatim = form == WindowsForm::Verbatim;
        self.check_canonical()?;
        let text = self.spelling();
        let (prefix, after_prefix) = match self.text_kind() {
            PathKind::Drive => (if verbatim { VERBATIM } else { "" }, text),
            PathKind::Unc => {
                let after = &text[2..];
                let server = after.split('/').next().unwrap_or(after);
                if server_has_port(server) {
                    return Err(NativeRefusal::NoPortOnUnc);
                }
                (if verbatim { VERBATIM_UNC } else { r"\\" }, after)
            }
            PathKind::Posix => return Err(NativeRefusal::WrongFlavor),
            PathKind::Scheme => return Err(NativeRefusal::NotLocal),
        };
        let mut out: Vec<u16> = prefix.encode_utf16().collect();
        let (root_part, names) = match self.text_kind() {
            // `C:` then the names.
            PathKind::Drive => (&after_prefix[..2], &after_prefix[3..]),
            // `server/share` then the names; the server keeps its characters (`[::1]`).
            _ => {
                let mut split = after_prefix.splitn(3, '/');
                let server = split.next().unwrap_or("");
                let share = split.next().unwrap_or("");
                if share.chars().any(forbidden_on_windows) {
                    return Err(NativeRefusal::ForbiddenCharacter);
                }
                if form == WindowsForm::Plain {
                    plain_safe(share)?;
                }
                escape::push_unescaped_units(server, &mut out)?;
                out.push(u16::from(b'\\'));
                (share, split.next().unwrap_or(""))
            }
        };
        escape::push_unescaped_units(root_part, &mut out)?;
        out.push(u16::from(b'\\'));
        for (i, name) in names.split('/').filter(|name| !name.is_empty()).enumerate() {
            if name.chars().any(forbidden_on_windows) {
                return Err(NativeRefusal::ForbiddenCharacter);
            }
            if form == WindowsForm::Plain {
                plain_safe(name)?;
            }
            if i > 0 {
                out.push(u16::from(b'\\'));
            }
            escape::push_unescaped_units(name, &mut out)?;
        }
        if out.len() > WIN32_MAX_UNITS {
            return Err(NativeRefusal::TooLong);
        }
        if form == WindowsForm::Plain && out.len() > PLAIN_MAX_UNITS {
            return Err(NativeRefusal::NotPlainSafe(NotPlainSafe::TooLong));
        }
        Ok(out)
    }
}

impl AppPathBuf {
    /// The app path for native POSIX `bytes` the OS reported, read with `flavor`: each name
    /// spelled losslessly (byte escapes for what isn't UTF-8).
    ///
    /// # Errors
    ///
    /// As [`Self::parse`]: a relative path, a `..` name (only the OS resolves one), and
    /// under the Windows flavor everything [`Self::from_native_windows`] refuses.
    pub fn from_native_posix(bytes: &[u8], flavor: PathFlavor) -> Result<AppPathBuf, NotAnAppPath> {
        from_escaped(&escape::escape_bytes(bytes), flavor)
    }

    /// The app path for a native Windows path's UTF-16 `units`, read with `flavor`: each
    /// unpaired surrogate as a unit escape.
    ///
    /// Takes the verbatim forms (`\\?\C:\x`, `\\?\UNC\server\share\x`) and the plain ones
    /// (`C:\x`, `\\server\share\x`, either separator). A plain path's `.` and `..` resolve
    /// lexically, as Win32 itself resolves them before the filesystem sees the path.
    ///
    /// # Errors
    ///
    /// Typed [`NotAnAppPath`]: a relative path, a drive-relative `C:foo` and a bare `C:`
    /// (both that drive's CURRENT directory to Win32), the device namespaces (`\\.\…`,
    /// `\\?\Volume{…}`, `\\?\GLOBALROOT\…`, a server of `?` or `.`), and an empty, `.`, or
    /// `..` name inside a verbatim path, which NTFS refuses.
    pub fn from_native_windows(units: &[u16], flavor: PathFlavor) -> Result<AppPathBuf, NotAnAppPath> {
        from_escaped(&escape::escape_units(units), flavor)
    }
}

impl AppPathBuf {
    /// A row path for an OS path, as the local reader spells one it can't spell canonically (a
    /// row-spelled value's place: a trailing `/`, a `//`) and as a watcher's native path
    /// is matched against rows: the OS path's text kept AS SPELLED, each name spelled losslessly through
    /// this host's alphabet (a name that isn't Unicode text, or holds an escape-range code
    /// point, escaped), ❌ never lossy. [`AppPath::from_listed_row`]'s reading of that text.
    ///
    /// # Errors
    ///
    /// As [`AppPath::from_listed_row`]: an empty path or one holding a `..` name.
    pub fn from_native_row(path: &std::path::Path) -> Result<AppPathBuf, NotAnAppPath> {
        let text = super::platform::os_name_to_app(path.as_os_str());
        AppPath::from_listed_row(&text).map(|row| row.into_owned())
    }
}

impl super::AppName {
    /// The bytes a POSIX OS call takes for this one name: each byte escape decoded.
    /// Borrowed when there's none.
    ///
    /// # Errors
    ///
    /// [`NativeRefusal::ForbiddenCharacter`] for a NUL (an MTP pick), `ForeignEscape` for a
    /// unit escape.
    pub fn to_native_posix(&self) -> Result<Cow<'_, [u8]>, NativeRefusal> {
        if self.spelling().contains('\0') {
            return Err(NativeRefusal::ForbiddenCharacter);
        }
        Ok(escape::unescape_bytes(self.spelling())?)
    }

    /// The UTF-16 units Win32 takes for this one name: each unit escape decoded.
    ///
    /// # Errors
    ///
    /// [`NativeRefusal::ForbiddenCharacter`] for a character Win32 can't store in a name (❗ a
    /// `:` would write an alternate data stream of another file), `ForeignEscape` for a byte
    /// escape.
    pub fn to_native_windows(&self) -> Result<Vec<u16>, NativeRefusal> {
        if self.spelling().chars().any(forbidden_on_windows) {
            return Err(NativeRefusal::ForbiddenCharacter);
        }
        Ok(escape::unescape_units(self.spelling())?)
    }
}

// ---- A remote or device backend's own alphabet (#1310) ----
//
// A backend names things in raw bytes (SFTP, NFS, ADB, WebDAV, S3: `Namer::Bytes`) or UTF-16
// units (SMB, MTP: `Namer::Units`), whatever the host's own disks use. A listed name enters
// through that alphabet's door (`AppNameBuf::from_native_bytes` / `from_native_units`, or
// `from_native_text` for a protocol that hands over Unicode text) and goes back through the
// exact inverse below, so a name holding a literal escape-range code point spells one way on
// every host and reaches its server as listed. ❌ Never the host's alphabet for a backend's
// name: an SFTP name holding U+10FEE9 would spell as unit escapes on Windows and byte escapes
// on Linux, two spellings of one server name.

impl super::AppName {
    /// The raw bytes a byte-named backend (SFTP, NFS, ADB, WebDAV, S3) holds for this name:
    /// each byte escape decoded. The exact inverse of [`super::AppNameBuf::from_native_bytes`].
    /// Borrowed when there's no escape.
    ///
    /// # Errors
    ///
    /// [`NativeRefusal::ForbiddenCharacter`] for a NUL (an MTP pick, never a server's name),
    /// `ForeignEscape` for a unit escape.
    pub fn to_native_bytes(&self) -> Result<Cow<'_, [u8]>, NativeRefusal> {
        if self.spelling().contains('\0') {
            return Err(NativeRefusal::ForbiddenCharacter);
        }
        Ok(escape::unescape_bytes(self.spelling())?)
    }

    /// The UTF-16 units a unit-named backend (SMB, MTP) holds for this name: each unit escape
    /// decoded. The exact inverse of [`super::AppNameBuf::from_native_units`].
    ///
    /// # Errors
    ///
    /// [`NativeRefusal::ForbiddenCharacter`] for a NUL (an MTP pick), `ForeignEscape` for a
    /// byte escape.
    pub fn to_native_units(&self) -> Result<Vec<u16>, NativeRefusal> {
        if self.spelling().contains('\0') {
            return Err(NativeRefusal::ForbiddenCharacter);
        }
        Ok(escape::unescape_units(self.spelling())?)
    }

    /// The Unicode text a backend naming things in `namer`'s units holds for this name (a
    /// protocol whose names are text: smb2's `String`, an MTP object's name, a WebDAV `href`,
    /// an S3 key). `None` for a name that isn't Unicode text in that alphabet (a raw byte, an
    /// unpaired surrogate) or holds the other alphabet's escapes: the caller refuses it, ❌
    /// never sends a lossy look-alike. The exact inverse of
    /// [`super::AppNameBuf::from_native_text`].
    pub fn native_text_in(&self, namer: Namer) -> Option<Cow<'_, str>> {
        escape::native_text_in(self.spelling(), namer)
    }

    /// This name as a volume naming things in `to`'s units spells it: what a copy to another
    /// kind of volume names its new entry, and what it asks the destination about. A name
    /// holding an escape-range code point as text crosses into `to`'s alphabet; a name that
    /// isn't Unicode text stays as it is, and the destination refuses it typed. Borrowed for
    /// nearly every name. [`respelled_text`](super::respelled_text) has the rule.
    pub fn respelled_for(&self, to: Namer) -> Cow<'_, super::AppName> {
        match escape::respelled_text(self.spelling(), to) {
            Cow::Borrowed(_) => Cow::Borrowed(self),
            Cow::Owned(text) => Cow::Owned(super::AppNameBuf(text)),
        }
    }
}

impl super::RelativeAppPath {
    /// [`super::AppName::respelled_for`], name by name, so one name that isn't text doesn't
    /// hold back the others.
    pub fn respelled_for(&self, to: Namer) -> Cow<'_, super::RelativeAppPath> {
        if !escape::has_escape(self.spelling()) {
            return Cow::Borrowed(self);
        }
        let names: Vec<_> = self.names().map(|name| escape::respelled_text(name, to)).collect();
        Cow::Owned(super::RelativeAppPathBuf(names.join("/")))
    }
}

impl AppPath {
    /// [`super::AppName::native_text_in`] for a whole path: every name's escapes of `namer`'s
    /// alphabet decoded, the root and separators as they are (an escape is never a `/`). What
    /// a backend's own path translation reads an app path through (`RemoteRoot::to_remote`,
    /// SMB's `to_smb_path`, MTP's `to_mtp_path`). The exact inverse of
    /// [`AppPathBuf::from_native_text`].
    pub fn native_text_in(&self, namer: Namer) -> Option<Cow<'_, str>> {
        escape::native_text_in(self.spelling(), namer)
    }

    /// The raw bytes a byte-named backend holds for this path: every byte escape decoded.
    /// Borrowed when there's no escape.
    ///
    /// # Errors
    ///
    /// `ForeignEscape` for a unit escape.
    pub fn to_native_bytes(&self) -> Result<Cow<'_, [u8]>, NativeRefusal> {
        Ok(escape::unescape_bytes(self.spelling())?)
    }

    /// The UTF-16 units a unit-named backend holds for this path: every unit escape decoded
    /// (SMB hands these to smb2's `name::from_utf16`, which spells an unpaired surrogate its
    /// own way).
    ///
    /// # Errors
    ///
    /// `ForeignEscape` for a byte escape.
    pub fn to_native_units(&self) -> Result<Vec<u16>, NativeRefusal> {
        Ok(escape::unescape_units(self.spelling())?)
    }
}

impl AppPathBuf {
    /// The app path for a backend's own path TEXT (a server's `/`-separated path under its
    /// scheme root, a device's storage path under its URL), read with `flavor`: every name
    /// spelled through `namer`, the backend's alphabet, so an escape-range code point the
    /// backend lists is literal. [`AppPath::native_text_in`] gives the text back.
    ///
    /// # Errors
    ///
    /// As [`Self::parse`].
    pub fn from_native_text(text: &str, namer: Namer, flavor: PathFlavor) -> Result<AppPathBuf, NotAnAppPath> {
        AppPathBuf::parse(&escape::literal(text, namer), flavor)
    }
}

impl super::AppNameBuf {
    /// The app spelling of a name a backend lists as Unicode `text`, in `namer`'s alphabet:
    /// [`Self::from_native_bytes`] of its UTF-8 or [`Self::from_native_units`] of its UTF-16,
    /// without the copy. [`super::AppName::native_text_in`] gives the text back.
    ///
    /// # Errors
    ///
    /// As [`super::AppName::from_app_spelling`].
    pub fn from_native_text(text: &str, namer: Namer) -> Result<super::AppNameBuf, super::NotAChildName> {
        let spelled = escape::literal(text, namer);
        super::AppName::from_app_spelling(&spelled).map(|name| super::AppNameBuf(name.spelling().to_owned()))
    }
}

/// The grammar half of `from_native`, over text whose names are already escaped. An escape
/// is a plane-16 code point, never a separator, so reading the escaped text is safe.
fn from_escaped(text: &str, flavor: PathFlavor) -> Result<AppPathBuf, NotAnAppPath> {
    match flavor {
        PathFlavor::Posix => AppPathBuf::parse(text, PathFlavor::Posix),
        PathFlavor::Windows => windows_from_native(text),
    }
}

fn windows_from_native(text: &str) -> Result<AppPathBuf, NotAnAppPath> {
    if text.is_empty() {
        return Err(NotAnAppPath::Empty);
    }
    // NT reads the `UNC` of `\\?\UNC\` without case.
    let verbatim_unc = text
        .get(..VERBATIM_UNC.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(VERBATIM_UNC));
    if verbatim_unc {
        let unc = &text[VERBATIM_UNC.len()..];
        let mut parts = unc.splitn(3, '\\');
        let server = parts.next().unwrap_or("");
        let share = parts.next().unwrap_or("");
        if share.is_empty() && !server.is_empty() && server != "?" && server != "." {
            return Err(NotAnAppPath::MissingShare);
        }
        return verbatim_names(&format!("//{server}/{share}/"), parts.next().unwrap_or(""));
    }
    if let Some(local) = text.strip_prefix(VERBATIM) {
        let upper = local.get(..10).map(str::to_ascii_uppercase);
        if local.get(..7).is_some_and(|head| head.eq_ignore_ascii_case("Volume{"))
            || upper.as_deref() == Some("GLOBALROOT")
        {
            return Err(NotAnAppPath::DevicePath);
        }
        let bytes = local.as_bytes();
        if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
            if bytes.len() == 2 {
                return Err(NotAnAppPath::BareDrive);
            }
            if bytes[2] != b'\\' {
                return Err(NotAnAppPath::DriveRelative);
            }
            let letter = char::from(bytes[0].to_ascii_uppercase());
            return verbatim_names(&format!("{letter}:/"), &local[3..]);
        }
        return Err(NotAnAppPath::DevicePath);
    }
    // A plain path the OS reported holds each name as stored: a `read_dir` under a plain root
    // joins `dup.` verbatim, so every trailing dot and space stays (❌ never Win32's strip of a
    // path PASSED IN, which would name `dup` beside `dup.`). Only `.` and `..` resolve by text,
    // which no stored name is.
    let slashed = text.replace('\\', "/");
    if slashed.starts_with("//./") || slashed.starts_with("//?/") {
        return Err(NotAnAppPath::DevicePath);
    }
    let bytes = slashed.as_bytes();
    if bytes.len() == 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Err(NotAnAppPath::BareDrive);
    }
    let resolved = crate::volume::path_grammar::normalize_local(&slashed, PathFlavor::Windows).ok_or_else(|| {
        AppPathBuf::parse(&slashed, PathFlavor::Windows)
            .err()
            .unwrap_or(NotAnAppPath::Relative)
    })?;
    AppPathBuf::parse(&resolved, PathFlavor::Windows)
}

/// `root` plus the `\`-separated `names` of a verbatim path, where Win32 does no
/// normalization: an empty, `.`, or `..` name is refused (one trailing `\` is fine), and `/`
/// is no separator.
fn verbatim_names(root: &str, names: &str) -> Result<AppPathBuf, NotAnAppPath> {
    let names = names.strip_suffix('\\').unwrap_or(names);
    let mut text = String::with_capacity(root.len() + names.len());
    text.push_str(root);
    if !names.is_empty() {
        for (i, name) in names.split('\\').enumerate() {
            if matches!(name, "" | "." | "..") || name.contains('/') {
                return Err(NotAnAppPath::VerbatimName);
            }
            if i > 0 {
                text.push('/');
            }
            text.push_str(name);
        }
    }
    AppPathBuf::parse(&text, PathFlavor::Windows)
}
