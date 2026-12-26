//! GVFS's mount tracker on the session bus: how `gvfsd` is addressed, and which process serves a
//! share.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use zbus::proxy::MethodFlags;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

/// Who answers for GVFS's mounts: `gvfsd`, on the session bus.
pub(crate) const TRACKER_NAME: &str = "org.gtk.vfs.Daemon";
/// The tracker's object there.
pub(crate) const TRACKER_PATH: &str = "/org/gtk/vfs/mounttracker";
/// The interface the tracker answers on.
pub(crate) const TRACKER_IFACE: &str = "org.gtk.vfs.MountTracker";

/// One mount as `ListMounts2` answers it (`common/org.gtk.vfs.xml`): the bus name of the process
/// serving it, its object there, four names and icons, a filename encoding, whether people see it,
/// its folder in the FUSE mount, what's mounted, and where it opens.
type TrackedMount = (
    String,
    OwnedObjectPath,
    String,
    String,
    String,
    String,
    String,
    String,
    bool,
    Vec<u8>,
    (Vec<u8>, HashMap<String, OwnedValue>),
    Vec<u8>,
);

/// The process serving the share GVFS has at `share_root` (`gvfsd-smb`, one per share), or `None`
/// when `gvfsd` lists no such share or isn't running. Asks `gvfsd` and the bus, ❌ never the server.
///
/// Unbounded: a frozen `gvfsd` never answers, so the caller brings the limit.
pub(crate) async fn serving_process(share_root: &Path) -> zbus::Result<Option<u32>> {
    let bus = zbus::Connection::session().await?;
    let tracker = zbus::Proxy::new(&bus, TRACKER_NAME, TRACKER_PATH, TRACKER_IFACE).await?;
    let only_visible = false;
    // ❗ Looking must not start a `gvfsd` that isn't there.
    let mounts: Option<Vec<TrackedMount>> = tracker
        .call_with_flags("ListMounts2", MethodFlags::NoAutoStart.into(), &(only_visible,))
        .await?;
    let Some(served_by) = bus_name_at(&mounts.unwrap_or_default(), share_root) else {
        return Ok(None);
    };
    let process = zbus::fdo::DBusProxy::new(&bus)
        .await?
        .get_connection_unix_process_id(served_by.as_str().try_into()?)
        .await?;
    Ok(Some(process))
}

/// The bus name of whoever serves the mount whose folder is `share_root`.
fn bus_name_at(mounts: &[TrackedMount], share_root: &Path) -> Option<String> {
    mounts
        .iter()
        .find(|mount| folder(&mount.9) == share_root)
        .map(|mount| mount.0.clone())
}

/// A path as GVFS sends one: its bytes, with the zero that ends a C string.
fn folder(sent: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(sent.strip_suffix(&[0]).unwrap_or(sent)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mount(bus_name: &str, folder: &str) -> TrackedMount {
        let none = String::new;
        let path = OwnedObjectPath::try_from("/org/gtk/vfs/mount/1").unwrap();
        let mut sent = folder.as_bytes().to_vec();
        sent.push(0);
        let spec = (b"/\0".to_vec(), HashMap::new());
        (
            bus_name.to_string(),
            path,
            none(),
            none(),
            none(),
            none(),
            none(),
            none(),
            true,
            sent,
            spec,
            b"/\0".to_vec(),
        )
    }

    /// The same share as a guest and with an account is two mounts, served by two processes.
    #[test]
    fn a_share_is_served_by_the_process_of_its_own_folder() {
        const GVFS: &str = "/run/user/1000/gvfs";
        let as_guest = format!("{GVFS}/smb-share:server=testnas.local,share=public");
        let with_an_account = format!("{as_guest},user=test_user_1");
        let mounts = [
            // A mount GVFS keeps out of the FUSE folder has none.
            mount(":1.7", ""),
            mount(":1.8", &with_an_account),
            mount(":1.9", &as_guest),
        ];
        let served_by = |path: &str| bus_name_at(&mounts, folder(path.as_bytes()));
        assert_eq!(served_by(&as_guest).as_deref(), Some(":1.9"));
        assert_eq!(served_by(&with_an_account).as_deref(), Some(":1.8"));
        assert_eq!(
            served_by(&format!("{GVFS}/smb-share:server=testnas.local,share=gone")),
            None
        );
    }
}
