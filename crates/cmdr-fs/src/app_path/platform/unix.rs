//! macOS and Linux: an `OsStr` is raw bytes, so names escape through the byte alphabet.

use std::borrow::Cow;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use super::super::escape::{self, Namer};
use super::super::{AppName, AppPath, AppPathBuf, NativeRefusal, NotAnAppPath, PathFlavor};

pub(crate) const HOST_FLAVOR: PathFlavor = PathFlavor::Posix;
pub(crate) const HOST_NAMER: Namer = Namer::Bytes;

pub(crate) fn os_name_to_app(os: &OsStr) -> Cow<'_, str> {
    escape::escape_bytes(os.as_bytes())
}

pub(crate) fn app_to_os(text: &str) -> Cow<'_, OsStr> {
    if !escape::has_escape(text) {
        return Cow::Borrowed(OsStr::new(text));
    }
    Cow::Owned(OsString::from_vec(os_bytes(text)))
}

impl AppPath {
    /// The path this OS's file APIs open: the POSIX bytes, each byte escape decoded. The one
    /// way down to the OS.
    ///
    /// # Errors
    ///
    /// As [`AppPath::to_native_posix`]: a scheme path, a drive or UNC path, a NUL, a unit
    /// escape, a row-spelled value.
    pub fn to_native(&self) -> Result<PathBuf, NativeRefusal> {
        Ok(PathBuf::from(OsStr::from_bytes(&self.to_native_posix()?)))
    }

    /// The OS path a NATIVE ROW came from: [`AppPathBuf::from_native_row`]'s exact inverse,
    /// the spelling kept as given (a trailing `/`, a POSIX fixture root on Windows), each
    /// escape decoded through this host's alphabet. For a path the OS spelled and the app
    /// holds at the row door (a mount point the registry keys a volume by), handed back to
    /// the OS or the mount table that spelled it. ❌ Never for app text a person, a row, or a
    /// server spelled: that crosses at [`AppPath::to_native`], which refuses what this host
    /// can't open.
    ///
    /// # Errors
    ///
    /// [`NativeRefusal`] for an escape of the other alphabet or a NUL, which no OS path holds.
    pub fn to_native_row(&self) -> Result<PathBuf, NativeRefusal> {
        if self.spelling().contains('\0') {
            return Err(NativeRefusal::ForbiddenCharacter);
        }
        Ok(PathBuf::from(OsString::from_vec(
            escape::unescape_bytes(self.spelling())?.into_owned(),
        )))
    }

    /// [`AppPath::to_native`]: macOS and Linux have no second, plain form.
    ///
    /// # Errors
    ///
    /// As [`AppPath::to_native`].
    pub fn to_native_plain(&self) -> Result<PathBuf, NativeRefusal> {
        self.to_native()
    }

    /// [`AppPath::to_native`]: macOS and Linux report a path as they open it.
    ///
    /// # Errors
    ///
    /// As [`AppPath::to_native`].
    pub fn to_native_reported(&self) -> Result<PathBuf, NativeRefusal> {
        self.to_native()
    }

    /// [`AppPath::to_native`], or `None` where there's no native path: for a caller
    /// that also builds for the browser, where no path has one.
    pub fn native_if_any(&self) -> Option<PathBuf> {
        self.to_native().ok()
    }
}

impl AppName {
    /// The name this OS's file APIs take: its POSIX bytes, each byte escape decoded. The one
    /// way down for a single name (a listed row's name joined under a native folder).
    ///
    /// # Errors
    ///
    /// As [`AppName::to_native_posix`]: a NUL, a unit escape.
    pub fn to_native(&self) -> Result<OsString, NativeRefusal> {
        Ok(OsString::from_vec(self.to_native_posix()?.into_owned()))
    }
}

impl AppPathBuf {
    /// The app path for a path this OS reported. Lossless: a name that isn't valid Unicode
    /// text is escaped, ❌ never spelled lossily. The one way up from the OS.
    ///
    /// # Errors
    ///
    /// As [`AppPathBuf::from_native_as`] with this host's flavor.
    pub fn from_native(path: &Path) -> Result<AppPathBuf, NotAnAppPath> {
        Self::from_native_as(path, PathFlavor::HOST)
    }

    /// [`AppPathBuf::from_native`] read with `flavor`'s grammar, for a test of the other one.
    ///
    /// # Errors
    ///
    /// As [`AppPathBuf::from_native_posix`] and [`AppPathBuf::from_native_windows`].
    pub fn from_native_as(path: &Path, flavor: PathFlavor) -> Result<AppPathBuf, NotAnAppPath> {
        Self::from_native_posix(path.as_os_str().as_bytes(), flavor)
    }
}

/// See the re-export in `mod.rs`: any bytes are an `OsStr` here.
pub fn path_of_server_bytes(bytes: Vec<u8>) -> Option<PathBuf> {
    Some(PathBuf::from(OsString::from_vec(bytes)))
}

/// No short names on a POSIX filesystem: `path` as is.
pub fn expand_short_names(path: &Path) -> std::io::Result<PathBuf> {
    Ok(path.to_path_buf())
}

/// The bytes the OS gets for `text`: each byte escape as its byte,
/// everything else (a unit escape included, which no byte can spell) as its UTF-8.
fn os_bytes(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars() {
        match escape::byte_of(c) {
            Some(b) => out.push(b),
            None => out.extend_from_slice(c.encode_utf8(&mut [0u8; 4]).as_bytes()),
        }
    }
    out
}

/// See the re-export in `mod.rs`: nothing here rewrites a name.
#[inline]
pub fn openable(path: &Path) -> std::io::Result<Cow<'_, Path>> {
    Ok(Cow::Borrowed(path))
}
