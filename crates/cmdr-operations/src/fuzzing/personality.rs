//! A side's personality: which real backend it plays, decoded from 16 input
//! bits through ONE table ([`Backend::row`]), so no bit pattern can build a
//! volume that answers the engine as no real backend does. The bit layout and
//! the table's sources: `DETAILS.md` § "Personalities".

use std::sync::Arc;

use cmdr_fs::metadata::{AttributeModel, AttributeModelAnswer, AttributesUnavailable, DosAttributes, UserFlags};
use cmdr_fs::volume::{BackendKind, ConnectionState, InMemoryVolume, Volume, VolumeError};

use super::scripted_volume::{CallTrace, ScriptedVolume, Side};
use crate::transfer::outage_volume_test_support::{ForwardingOutageVolume, OutageVolume};

/// The real backend a side plays: the personality's three low bits, in this
/// order (the order is the encoding, so it never changes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Backend {
    /// A local disk (`cmdr-local`).
    Local,
    /// An SMB share (`cmdr-smb`).
    Smb,
    /// An SFTP server (`cmdr-sftp`).
    Sftp,
    /// A WebDAV server (`cmdr-webdav`).
    Webdav,
    /// An S3-compatible bucket (`cmdr-s3`).
    S3,
    /// An NFSv3 export (`cmdr-nfs`).
    Nfs,
    /// A phone over MTP (`cmdr-mtp`).
    Mtp,
    /// A phone over ADB (`cmdr-adb`).
    Adb,
}

/// How a backend sizes its transfer window (`Volume::max_concurrent_ops`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RowWindow {
    /// A local disk: `operations_are_local`, so its cap never bounds a remote
    /// peer and a pair never has two of them (§ the pair rules).
    Local,
    /// A fixed width: MTP's single USB bulk transport.
    Fixed(usize),
    /// The backend's concurrency setting (SMB's `network.smbConcurrency`, the
    /// others' `max_concurrent_operations(BACKEND)`): one of [`WINDOWS`].
    Setting,
}

/// The instant every store's clock is frozen at (2100-01-01): past every
/// seeded date, as the wall clock is, so a file the engine writes is newer than
/// any the world started with, and a reap's age gate never meets a fresh temp.
pub(crate) const FROZEN_CLOCK: u64 = 4_102_444_800;

/// The windows a [`RowWindow::Setting`] row draws from (two bits).
pub(crate) const WINDOWS: [usize; 4] = [1, 2, 4, 10];

/// What a backend's own `Volume` overrides answer, the one table the decoder
/// reads. Every capability the engine picks a route by is here, as the
/// backend's `volume_impl.rs` says it (`DETAILS.md` § "Personalities").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    /// `backend_kind`.
    pub(crate) kind: BackendKind,
    /// `operations_are_local` is false.
    pub(crate) remote: bool,
    /// `max_concurrent_ops`.
    pub(crate) window: RowWindow,
    /// `supports_atomic_replace_rename`.
    pub(crate) atomic_replace_rename: bool,
    /// `supports_copy_within` (the same instance only).
    pub(crate) copy_within: bool,
    /// `publishes_writes_whole`.
    pub(crate) publishes_whole: bool,
    /// Renames as an object store does: a file is one call (a server copy,
    /// then a delete), a folder's `rename_work` is `CopyThenDelete`, and
    /// `renames_can_copy`.
    pub(crate) object_store_renames: bool,
    /// `cut_off_write_may_land_late`.
    pub(crate) late_landing: bool,
    /// `create_directory_errors_on_existing_dir` is false.
    pub(crate) sibling_duplicates: bool,
    /// `composes_new_names`.
    pub(crate) composed_new_names: bool,
    /// `supports_unknown_length_writes`.
    pub(crate) unknown_length_writes: bool,
    /// `continues_writes`.
    pub(crate) continuable_writes: bool,
    /// `write_is_single_shot` CAN answer true (SMB's compound write for a small
    /// file), so the personality draws it.
    pub(crate) may_write_single_shot: bool,
    /// Holds a session: reports a `connection_state` and reconnects, so the
    /// outage double is one of its personalities.
    pub(crate) has_session: bool,
    /// `attribute_model_at`, the same at every path of the backend.
    pub(crate) attributes: AttributeModelAnswer,
    /// Holds symbolic links (`create_symlink`), so a Change attributes step meets some.
    pub(crate) links: bool,
}

/// A row with every capability off: what the table's rows start from.
const BASE: Row = Row {
    kind: BackendKind::Local,
    remote: true,
    window: RowWindow::Setting,
    atomic_replace_rename: false,
    copy_within: false,
    publishes_whole: false,
    object_store_renames: false,
    late_landing: false,
    sibling_duplicates: false,
    composed_new_names: false,
    unknown_length_writes: false,
    continuable_writes: false,
    may_write_single_shot: false,
    has_session: true,
    attributes: AttributeModelAnswer::Unavailable(AttributesUnavailable::NotSupportedHere),
    links: false,
};

/// macOS's local disk (`cmdr-local/src/attributes.rs` on APFS): the mode, Locked, and Hidden.
const LOCAL_ATTRIBUTES: AttributeModel = AttributeModel {
    mode: true,
    flags: UserFlags::LOCKED.union(UserFlags::HIDDEN),
    dos: DosAttributes::NONE,
};

impl Backend {
    /// Every row, in encoding order.
    pub(crate) const ALL: [Self; 8] = [
        Self::Local,
        Self::Smb,
        Self::Sftp,
        Self::Webdav,
        Self::S3,
        Self::Nfs,
        Self::Mtp,
        Self::Adb,
    ];

    /// The table. Each row's source is the file whose overrides it copies.
    pub(crate) const fn row(self) -> Row {
        match self {
            // cmdr-local/src/platform/local_posix.rs
            Self::Local => Row {
                kind: BackendKind::Local,
                remote: false,
                window: RowWindow::Local,
                atomic_replace_rename: true,
                unknown_length_writes: true,
                continuable_writes: true,
                has_session: false,
                attributes: AttributeModelAnswer::Available(LOCAL_ATTRIBUTES),
                links: true,
                ..BASE
            },
            // cmdr-smb/src/volume/volume_impl.rs
            Self::Smb => Row {
                kind: BackendKind::Smb,
                atomic_replace_rename: true,
                copy_within: true,
                composed_new_names: true,
                unknown_length_writes: true,
                continuable_writes: true,
                may_write_single_shot: true,
                // The four DOS attributes, no mode (`volume_impl.rs::attribute_model_at`).
                attributes: AttributeModelAnswer::Available(AttributeModel::DOS),
                ..BASE
            },
            // cmdr-sftp/src/volume/volume_impl.rs
            Self::Sftp => Row {
                kind: BackendKind::Sftp,
                copy_within: true,
                composed_new_names: true,
                unknown_length_writes: true,
                attributes: AttributeModelAnswer::Available(AttributeModel::POSIX),
                links: true,
                ..BASE
            },
            // cmdr-webdav/src/volume/volume_impl.rs
            Self::Webdav => Row {
                kind: BackendKind::Webdav,
                copy_within: true,
                late_landing: true,
                composed_new_names: true,
                // Until its server shows it needs the length (`LengthRequired`).
                unknown_length_writes: true,
                ..BASE
            },
            // cmdr-s3/src/volume/volume_impl.rs (`rename` of an object under
            // the part floor is a copy then a delete, as every world file is;
            // a folder's `rename_work` is copy-then-delete: `mutation.rs`)
            Self::S3 => Row {
                kind: BackendKind::S3,
                publishes_whole: true,
                object_store_renames: true,
                composed_new_names: true,
                unknown_length_writes: true,
                ..BASE
            },
            // cmdr-nfs/src/volume/volume_impl.rs
            Self::Nfs => Row {
                kind: BackendKind::Nfs,
                atomic_replace_rename: true,
                composed_new_names: true,
                unknown_length_writes: true,
                attributes: AttributeModelAnswer::Available(AttributeModel::POSIX),
                links: true,
                ..BASE
            },
            // cmdr-mtp/src/volume/volume_impl.rs (no session: no connection
            // state and no reconnect; an unplug is `DeviceDisconnected`)
            Self::Mtp => Row {
                kind: BackendKind::Mtp,
                window: RowWindow::Fixed(1),
                sibling_duplicates: true,
                has_session: false,
                ..BASE
            },
            // cmdr-adb/src/volume/volume_impl.rs
            Self::Adb => Row {
                kind: BackendKind::Adb,
                copy_within: true,
                sibling_duplicates: true,
                unknown_length_writes: true,
                links: true,
                ..BASE
            },
        }
    }
}

/// A session-holding side's session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Session {
    /// The bare double: the session stays up.
    Plain,
    /// `OutageVolume::forwarding` over the double, so an interrupt can drop
    /// the session; `starts_down` begins with it dropped and the server
    /// reachable, so the first reconnect succeeds (a share idle long enough to
    /// lose its session).
    Outage {
        /// The session is down when the program starts.
        starts_down: bool,
    },
}

// The bits of a side's u16, low to high. 10–15 are free and ignored.
const BACKEND_BITS: u16 = 0b111;
const WINDOW_SHIFT: u16 = 3;
const SINGLE_SHOT_BIT: u16 = 1 << 5;
/// Bit 6: the outage double, on a row that holds a session.
pub(crate) const OUTAGE_BIT: u16 = 1 << 6;
const STARTS_DOWN_BIT: u16 = 1 << 7;
const DELETES_FAIL_BIT: u16 = 1 << 8;
const RENAMES_FAIL_BIT: u16 = 1 << 9;

/// One side's personality: a [`Backend`] row plus the knobs that backend
/// really varies. Built only by [`Personality::normalize`], so every value is
/// one a real backend presents.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Personality {
    backend: Backend,
    /// An index into [`WINDOWS`]; zero on a row whose window doesn't vary.
    window_choice: u8,
    single_shot_writes: bool,
    session: Session,
    deletes_fail: bool,
    renames_fail: bool,
}

impl Personality {
    /// Decodes a side's 16 bits. Total: every pattern is a personality, and a
    /// knob the row's backend doesn't vary reads as off.
    pub(crate) fn normalize(bits: u16) -> Self {
        let backend = Backend::ALL[usize::from(bits & BACKEND_BITS)];
        let row = backend.row();
        let window_choice = match row.window {
            RowWindow::Setting => ((bits >> WINDOW_SHIFT) & 0b11) as u8,
            RowWindow::Local | RowWindow::Fixed(_) => 0,
        };
        let session = if row.has_session && bits & OUTAGE_BIT != 0 {
            Session::Outage {
                starts_down: bits & STARTS_DOWN_BIT != 0,
            }
        } else {
            Session::Plain
        };
        Self {
            backend,
            window_choice,
            single_shot_writes: row.may_write_single_shot && bits & SINGLE_SHOT_BIT != 0,
            session,
            deletes_fail: bits & DELETES_FAIL_BIT != 0,
            // An object store has no rename of its own to refuse: its rename
            // is a copy and a delete, which the delete knob already fails.
            renames_fail: !row.object_store_renames && bits & RENAMES_FAIL_BIT != 0,
        }
    }

    /// The bits [`normalize`](Self::normalize) reads back as this personality,
    /// with every ignored bit clear.
    pub(crate) fn encode(self) -> u16 {
        let mut bits = self.backend as u16 | u16::from(self.window_choice) << WINDOW_SHIFT;
        if self.single_shot_writes {
            bits |= SINGLE_SHOT_BIT;
        }
        if let Session::Outage { starts_down } = self.session {
            bits |= OUTAGE_BIT;
            if starts_down {
                bits |= STARTS_DOWN_BIT;
            }
        }
        if self.deletes_fail {
            bits |= DELETES_FAIL_BIT;
        }
        if self.renames_fail {
            bits |= RENAMES_FAIL_BIT;
        }
        bits
    }

    /// This personality on another backend, every knob bit kept (and then
    /// normalized for that backend).
    fn on(self, backend: Backend) -> Self {
        Self::normalize((self.encode() & !BACKEND_BITS) | backend as u16)
    }

    /// The backend it plays.
    pub(crate) fn backend(self) -> Backend {
        self.backend
    }

    /// Its session.
    pub(crate) fn session(self) -> Session {
        self.session
    }

    /// Whether `write_is_single_shot` answers true for a known length.
    pub(crate) fn single_shot_writes(self) -> bool {
        self.single_shot_writes
    }

    /// Whether every delete is refused.
    pub(crate) fn deletes_fail(self) -> bool {
        self.deletes_fail
    }

    /// Whether every rename is refused.
    pub(crate) fn renames_fail(self) -> bool {
        self.renames_fail
    }

    /// `max_concurrent_ops`, for a remote side; `None` for a local disk.
    pub(crate) fn remote_window(self) -> Option<usize> {
        match self.backend.row().window {
            RowWindow::Local => None,
            RowWindow::Fixed(window) => Some(window),
            RowWindow::Setting => Some(WINDOWS[usize::from(self.window_choice)]),
        }
    }

    /// The double this personality's capabilities live on, named `name` (also
    /// its lane, so two sides never share one). Seed it, then [`stack`](Self::stack) it.
    pub(crate) fn store(self, name: &str) -> InMemoryVolume {
        let row = self.backend.row();
        // The frozen clock isn't a capability: it's what makes a replay stamp
        // the same dates (`DETAILS.md` § "Determinism"), on every row alike.
        let mut store = InMemoryVolume::new(name)
            .with_lane_key(name)
            .with_backend_kind(row.kind)
            .with_frozen_clock(FROZEN_CLOCK)
            .with_attribute_model_under("/", row.attributes);
        if let Some(window) = self.remote_window() {
            store = store.with_remote_window(window);
        }
        let knobs: [(bool, Knob); 10] = [
            // The servers that replace in one step (SMB, NFS) name their nodes too, which is what
            // a same-share Overwrite needs to use it (`one_step_replace.rs`).
            (row.atomic_replace_rename, |store| {
                store.with_atomic_replace_rename().with_named_nodes()
            }),
            (row.copy_within, InMemoryVolume::with_copy_within),
            (row.publishes_whole, InMemoryVolume::with_whole_publish),
            (row.object_store_renames, InMemoryVolume::with_object_store_renames),
            (row.late_landing, InMemoryVolume::with_cut_off_writes_landing_late),
            (row.sibling_duplicates, InMemoryVolume::with_sibling_duplicates_allowed),
            (row.composed_new_names, InMemoryVolume::with_composed_new_names),
            (row.unknown_length_writes, InMemoryVolume::with_unknown_length_writes),
            (row.continuable_writes, InMemoryVolume::with_continuable_writes),
            (self.single_shot_writes, InMemoryVolume::with_single_shot_writes),
        ];
        for (on, knob) in knobs {
            if on {
                store = knob(store);
            }
        }
        // A session-holding backend always reports its state; under the outage
        // double the session's own answer is the one that shows.
        if row.has_session && self.session == Session::Plain {
            store = store.with_connection_state(ConnectionState::Direct);
        }
        if self.deletes_fail {
            store = store.with_delete_failing();
        }
        if self.renames_fail {
            store = store.with_rename_failing(VolumeError::PermissionDenied {
                path: name.to_owned(),
                raw_os_error: None,
            });
        }
        store
    }

    /// The wrapper stack the engine gets for `store` (built by
    /// [`store`](Self::store) from this personality): the outage double when
    /// the session is one, and the [`ScriptedVolume`] outermost.
    pub(crate) fn stack(self, store: InMemoryVolume, side: Side, trace: &Arc<CallTrace>) -> SideStack {
        let store = Arc::new(store);
        let outage = match self.session {
            Session::Plain => None,
            Session::Outage { starts_down } => {
                let outage = OutageVolume::forwarding(Arc::clone(&store), store.name());
                if starts_down {
                    outage.go_away();
                    outage.become_reachable();
                }
                Some(outage)
            }
        };
        let inner: Arc<dyn Volume> = match &outage {
            Some(outage) => Arc::clone(outage) as Arc<dyn Volume>,
            None => Arc::clone(&store) as Arc<dyn Volume>,
        };
        SideStack {
            volume: ScriptedVolume::wrap(inner, side, Arc::clone(trace)),
            store,
            outage,
        }
    }
}

/// An `InMemoryVolume` builder knob.
type Knob = fn(InMemoryVolume) -> InMemoryVolume;

/// One side as the harness holds it.
pub(crate) struct SideStack {
    /// What the engine gets: the outermost wrapper.
    pub(crate) volume: Arc<ScriptedVolume>,
    /// The double underneath, for seeding and snapshots.
    pub(crate) store: Arc<InMemoryVolume>,
    /// The outage double, when the personality draws one.
    pub(crate) outage: Option<Arc<ForwardingOutageVolume>>,
}

/// Both sides' personalities, after the pair rules: at most one side is a
/// local disk, and a same-volume pair is never one. In the app, a pair whose
/// both sides have a `local_path` takes the local engine, so neither shape
/// ever reaches the volume engine, and a finding there is no user's bug.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Pair {
    /// Two volumes.
    Two(Personality, Personality),
    /// One volume as both source and destination.
    Same(Personality),
}

impl Pair {
    /// The personality `side` plays: side A's for a same-volume pair.
    pub(crate) fn personality(self, side: Side) -> Personality {
        match (self, side) {
            (Self::Two(_, b), Side::B) => b,
            (Self::Two(a, _), Side::A) | (Self::Same(a), _) => a,
        }
    }

    /// Decodes both sides' bits and the world's same-volume bit. Total: a
    /// second local disk plays SMB instead (its knob bits kept), and so does a
    /// same-volume local disk. Side B's bits are ignored for a same-volume pair.
    pub(crate) fn normalize(a: u16, b: u16, same_volume: bool) -> Self {
        let a = Personality::normalize(a);
        if same_volume {
            return Self::Same(if a.backend == Backend::Local {
                a.on(Backend::Smb)
            } else {
                a
            });
        }
        let b = Personality::normalize(b);
        if a.backend == Backend::Local && b.backend == Backend::Local {
            return Self::Two(a, b.on(Backend::Smb));
        }
        Self::Two(a, b)
    }

    /// Whether one volume plays both ends.
    pub(crate) fn is_same_volume(self) -> bool {
        matches!(self, Self::Same(_))
    }

    /// The bits [`normalize`](Self::normalize) reads back as this pair: side
    /// A's, side B's (zero for a same-volume pair), and the same-volume bit.
    pub(crate) fn encode(self) -> (u16, u16, bool) {
        match self {
            Self::Two(a, b) => (a.encode(), b.encode(), false),
            Self::Same(a) => (a.encode(), 0, true),
        }
    }
}

#[cfg(test)]
#[path = "personality_tests.rs"]
mod tests;
