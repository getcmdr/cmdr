//! [`forward_volume_methods!`]: the forwarding every `Volume` double builds on, so a
//! double spends its lines on what it changes and forwards the rest.
//!
//! It has an arm for every `Volume` trait method but two: `as_any` (it must return the wrapper itself)
//! and the `playwright-e2e`-gated `inject_error` (the feature is cmdr-fs', so a forward of it would be
//! cfg'd on the caller's own features). `forward_volume_tests.rs` fails the day a trait method has no arm.

/// Generates forwarding bodies for `Volume` methods, in two forms.
///
/// **A list** (`inner => name, root, …`): forwards exactly the named methods to
/// the field `inner`. A method left off the list silently takes the TRAIT
/// DEFAULT, which a double that lies about one answer sometimes wants and is a
/// trap the rest of the time, so list every method the code under test asks.
///
/// ```text
/// impl Volume for LyingDest {
///     forward_volume_methods!(inner => name, root, list_directory, get_metadata, exists, delete);
///     fn as_any(&self) -> &dyn std::any::Any { self }
///     fn is_directory<'a>(&'a self, path: &'a AppPath) -> … { /* the lie */ }
/// }
/// ```
///
/// **The full forward** (`impl Volume for T, inner => every_other_method …`): writes the whole `impl` block, so
/// no method can fall through to a trait default unseen. The `fn`s written inside the braces are the wrapper's
/// own; each `field => [..]` routes the named methods to another field; the optional `gated by check => [..]`
/// runs `self.check()?` before forwarding each named method to the rest field (async methods answering a
/// `Result` only); every other method forwards to the rest field. The optional `traced by hook` calls
/// `self.hook(method_name, paths, fallible)` as each ASYNC method that reaches the rest field ungated is
/// called, with every `&AppPath` and `&[AppPathBuf]` argument in order and whether the answer is a `Result`
/// that can carry a `VolumeError` (a sync capability getter carries no I/O and isn't traced). The hook answers
/// a `Firing`: an error to answer with instead of calling the inner volume (taken only when `fallible`), and
/// work to run once the inner call returns. One full forward per module (it defines a helper `macro_rules!`,
/// and a second one in the same module would shadow it).
///
/// ```text
/// forward_volume_methods!(impl Volume for Wrapper, inner => every_other_method,
///     session => [connection_state, attempt_reconnect];
///     gated by session_gate => [read_range]
/// {
///     fn as_any(&self) -> &dyn std::any::Any { self }
/// });
/// ```
///
/// ❗ Forwarding a DERIVED method (`list_directory_with_cancel`, whose default
/// calls `self.list_directory`) hands the call to the inner volume whole, past
/// anything the wrapper does in `list_directory`. A wrapper that intercepts a
/// call routes the methods derived from it to where the interception lives.
///
/// The server-copy pair (`may_copy_on_server_from`, `copy_on_server`) swaps a
/// `source` that IS this wrapper for its inner volume before forwarding, since
/// the engine hands every layer the outermost wrapper and the inner's
/// same-instance test would say no. Those two arms need the field to deref to
/// the inner volume (an `Arc`).
#[macro_export]
macro_rules! forward_volume_methods {
    // The full forward.
    (impl Volume for $ty:ty, $rest:ident => every_other_method
        $(, $via:ident => [$($routed:ident),* $(,)?])*
        $(; gated by $gate:ident => [$($gated:ident),* $(,)?])?
        $(; traced by $trace:ident)?
        { $($items:tt)* }
    ) => {
        $crate::forward_volume_methods! {
            @full ($) [$ty] [$rest] [$([$via $($routed)*])*] [$($gate [$($gated)*])?] [$(traced $trace)?] $($items)*
        }
    };
    (@full ($d:tt) [$ty:ty] [$rest:ident] [$([$via:ident $($routed:ident)*])*] [$($gate:ident [$($gated:ident)*])?]
        $rest_shape:tt
        $( $(#[$attr:meta])* fn $name:ident $(<$($lt:lifetime),+>)? ($($args:tt)*) $(-> $ret:ty)? $body:block )*
    ) => {
        macro_rules! __forward_volume_method {
            $( ($name) => {}; )*
            $( $( ($routed) => { $crate::forward_volume_methods!(@one $via [], $routed); }; )* )*
            $( $( ($gated) => { $crate::forward_volume_methods!(@one $rest [gated $gate], $gated); }; )* )?
            ($d method:ident) => { $crate::forward_volume_methods!(@one $rest $rest_shape, $d method); };
        }
        impl ::cmdr_fs::volume::Volume for $ty {
            $( $(#[$attr])* fn $name $(<$($lt),+>)? ($($args)*) $(-> $ret)? $body )*
            $crate::forward_volume_methods! { @every [@invoke __forward_volume_method] }
        }
    };
    (@invoke $helper:ident [$($method:ident),*]) => { $( $helper! { $method } )* };

    // Every method's name, for the coverage test.
    (@every_method_name) => { $crate::forward_volume_methods! { @every [@names] } };
    (@names [$($method:ident),*]) => { &[$(stringify!($method)),*] };

    // The list form.
    ($inner:ident => $($method:ident),* $(,)?) => {
        $( $crate::forward_volume_methods!(@one $inner [], $method); )*
    };

    // Every forwardable method, in the trait's order: the one list both the full
    // forward and the coverage test read.
    (@every [$($then:tt)*]) => {
        $crate::forward_volume_methods! { $($then)* [
            name, root, rerooted, addressed_at, note_root_mount_gone, routes_over_a_parent, as_password_locked,
            lane_key, list_directory, list_directory_with_cancel, list_directory_for_pane, list_directory_for_refresh,
            list_directory_as_source, list_directory_for_scan, max_concurrent_scan_listings, find_stored_spelling,
            index_walk, begin_scan_session, end_scan_session, get_metadata, fresh_metadata, stat_lists_the_parent,
            exists, presence, is_directory, entry_kind, tells_links_apart, undecided_folder, listings_end_early,
            read_link_target, parent_for_dot_dot, can_hold_links, links_land_last, links_among, create_symlink,
            node_identity, reached_node, resolved_path, create_file, create_directory, create_directory_all,
            apply_metadata, folder_metadata, clear_blockers, delete, delete_with_cancel, delete_directory, rename,
            rename_work, renames_can_copy, tally_subtree, delete_files, delete_batch_size, list_files_again,
            notify_mutation, connection_state, off_switch, connection_generation, backend_kind, namer, sign_in_prompt,
            retirement, on_unmount, on_superseded, rejoin_as_superseded, attempt_reconnect, reconnect_with_credentials,
            remember_sign_in, can_watch_listings, supports_local_fs_access, paths_are_os_visible, opens_by_working_copy,
            has_access_lists, supports_xattrs, read_xattr_many, list_xattrs_many, write_xattr, remove_xattr,
            uniform_attribute_model, supports_attribute_changes, attribute_model_at, read_attributes, write_attributes,
            write_owner, leads_to_another_drive, has_trash, listing_watch_coverage, watch_listing, listing_path,
            supports_export, supports_share_links, share_link, metadata_caps, supported_dates, unicode_forms,
            is_writable, mount_class, capabilities, max_concurrent_ops, operations_are_local, extraction_is_sequential,
            unknown_length_files, unlisted_files, open_sequential_extract, sequential_extract_order, scan_for_copy,
            scan_for_copy_batch, scan_for_copy_batch_with_boundary, scan_for_conflicts, get_space_info,
            get_live_space_info, get_space_info_at, write_access_at, space_poll_interval, local_path,
            stands_in_for_own_disk, local_backing_file, supports_streaming, supports_unknown_length_writes,
            supports_atomic_replace_rename, create_directory_errors_on_existing_dir, composes_new_names,
            matches_names_in_any_unicode_form, spell_new_name, open_read_stream, open_read_stream_with_hint,
            open_read_stream_for_copy, open_read_stream_for_scan, open_read_stream_at_offset, resume_read_stream,
            reads_need_a_local_copy, read_range, open_random_reader, pause_releases_read_stream, hold_for_transfer,
            hold_same_place, place_now, supports_foreground_yield, supports_foreground_yield_as_destination,
            connection_liveness, connection_bytes_received, foreground_pending, wait_until_foreground_idle,
            write_is_single_shot, publishes_writes_whole, create_file_stages_itself, cut_off_write_may_land_late, write_from_stream,
            write_and_land, write_giving_access, renew_access, publish_whole, continues_writes,
            continue_write_from_stream, flush_writes, copy_within, copy_on_server, supports_copy_within,
            may_copy_on_server_from, supports_write_at_offset, write_at_offset
        ] }
    };

    // The two shapes every arm below reduces to. `[]` forwards; `[gated check]`
    // runs `self.check()?` first, so only an async `Result` method takes it (a
    // sync arm has no gated shape, so asking for one fails to expand);
    // `[traced hook]` hands an async call's name and paths to `self.hook` as
    // it's made and does what its `Firing` says, and forwards a sync one as is.
    (@sync $i:ident [], $name:ident $(<$lt:lifetime>)? ($($arg:ident: $ty:ty),*) $(-> $out:ty)?) => {
        fn $name $(<$lt>)? (&self $(, $arg: $ty)*) $(-> $out)? {
            self.$i.$name($($arg),*)
        }
    };
    (@sync $i:ident [traced $trace:ident], $($sig:tt)*) => {
        $crate::forward_volume_methods!(@sync $i [], $($sig)*);
    };
    (@async $i:ident [traced $trace:ident], $lt:lifetime, $name:ident($($arg:ident: $ty:ty),*) -> $out:ty) => {
        fn $name<$lt>(&$lt self $(, $arg: $ty)*) -> ::std::pin::Pin<Box<dyn ::std::future::Future<Output = $out> + Send + $lt>> {
            let probe = $crate::transfer::volume::FaultProbe::<$out>::new();
            let paths = $crate::forward_volume_methods!(@paths $($arg),*);
            let firing = self.$trace(stringify!($name), paths, $crate::forward_volume_methods!(@fallible probe));
            match $crate::forward_volume_methods!(@answer probe, firing.fail) {
                Some(answer) => Box::pin(::std::future::ready(answer)),
                None => $crate::transfer::volume::then_after(self.$i.$name($($arg),*), firing.after),
            }
        }
    };
    // Whether a traced call's answer can carry a `VolumeError` (an async
    // `Result`), and that answer for one: `FaultProbe`'s two traits pick by
    // the output type, the way `TracedArg`'s do by the argument's.
    (@fallible $probe:ident) => {{
        #[allow(unused_imports, reason = "one of the two traits answers, by the output type")]
        use $crate::transfer::volume::{CannotFail as _, FailsWithError as _};
        (&$probe).fallible()
    }};
    (@answer $probe:ident, $fail:expr) => {{
        #[allow(unused_imports, reason = "one of the two traits answers, by the output type")]
        use $crate::transfer::volume::{CannotFail as _, FailsWithError as _};
        $fail.and_then(|error| (&$probe).answer(error))
    }};
    // The `&AppPath` and `&[AppPathBuf]` arguments among `args`, in order, as owned paths (`TracedArg`).
    (@paths $($arg:ident),*) => {{
        #[allow(unused_imports, reason = "a method with no arguments calls neither trait")]
        use $crate::transfer::volume::{TracesNothing as _, TracesPaths as _};
        #[allow(unused_mut, reason = "a method with no arguments pushes nothing")]
        let mut paths = ::std::vec::Vec::new();
        $( (&$crate::transfer::volume::TracedArg(&$arg)).paths_into(&mut paths); )*
        paths
    }};
    (@async $i:ident [], $lt:lifetime, $name:ident($($arg:ident: $ty:ty),*) -> $out:ty) => {
        fn $name<$lt>(&$lt self $(, $arg: $ty)*) -> ::std::pin::Pin<Box<dyn ::std::future::Future<Output = $out> + Send + $lt>> {
            self.$i.$name($($arg),*)
        }
    };
    (@async $i:ident [gated $gate:ident], $lt:lifetime, $name:ident($($arg:ident: $ty:ty),*) -> $out:ty) => {
        fn $name<$lt>(&$lt self $(, $arg: $ty)*) -> ::std::pin::Pin<Box<dyn ::std::future::Future<Output = $out> + Send + $lt>> {
            Box::pin(async move {
                self.$gate()?;
                self.$i.$name($($arg),*).await
            })
        }
    };

    // Identity, lanes, and listings.
    (@one $i:ident $w:tt, name) => { $crate::forward_volume_methods!(@sync $i $w, name() -> &str); };
    (@one $i:ident $w:tt, root) => { $crate::forward_volume_methods!(@sync $i $w, root() -> &::cmdr_fs::app_path::AppPath); };
    (@one $i:ident $w:tt, addressed_at) => {
        $crate::forward_volume_methods!(@sync $i $w, addressed_at(root: &::cmdr_fs::app_path::AppPath) -> Option<::std::sync::Arc<dyn ::cmdr_fs::volume::Volume>>);
    };
    (@one $i:ident $w:tt, rerooted) => {
        $crate::forward_volume_methods!(@sync $i $w, rerooted(new_root: &::cmdr_fs::app_path::AppPath) -> Option<::std::sync::Arc<dyn ::cmdr_fs::volume::Volume>>);
    };
    (@one $i:ident $w:tt, note_root_mount_gone) => { $crate::forward_volume_methods!(@sync $i $w, note_root_mount_gone()); };
    (@one $i:ident $w:tt, routes_over_a_parent) => { $crate::forward_volume_methods!(@sync $i $w, routes_over_a_parent() -> bool); };
    (@one $i:ident $w:tt, as_password_locked) => {
        $crate::forward_volume_methods!(@sync $i $w, as_password_locked() -> Option<&dyn ::cmdr_fs::volume::PasswordLocked>);
    };
    (@one $i:ident $w:tt, lane_key) => { $crate::forward_volume_methods!(@sync $i $w, lane_key() -> ::cmdr_fs::volume::LaneKey); };
    (@one $i:ident $w:tt, list_directory) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, list_directory(
            path: &'a ::cmdr_fs::app_path::AppPath,
            on_progress: Option<&'a (dyn Fn(::cmdr_fs::volume::ListingProgress) + Sync)>
        ) -> Result<Vec<::cmdr_fs::entry::FileEntry>, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, list_directory_with_cancel) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, list_directory_with_cancel(
            path: &'a ::cmdr_fs::app_path::AppPath,
            on_progress: Option<&'a (dyn Fn(::cmdr_fs::volume::ListingProgress) + Sync)>,
            cancel: Option<&'a ::tokio_util::sync::CancellationToken>
        ) -> Result<Vec<::cmdr_fs::entry::FileEntry>, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, list_directory_for_pane) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, list_directory_for_pane(
            path: &'a ::cmdr_fs::app_path::AppPath,
            on_progress: Option<&'a (dyn Fn(::cmdr_fs::volume::ListingProgress) + Sync)>,
            cancel: Option<&'a ::tokio_util::sync::CancellationToken>
        ) -> Result<Vec<::cmdr_fs::entry::FileEntry>, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, list_directory_for_refresh) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, list_directory_for_refresh(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<Vec<::cmdr_fs::entry::FileEntry>, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, list_directory_as_source) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, list_directory_as_source(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<Vec<::cmdr_fs::entry::FileEntry>, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, list_directory_for_scan) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, list_directory_for_scan(
            path: &'a ::cmdr_fs::app_path::AppPath,
            cancel: Option<&'a ::tokio_util::sync::CancellationToken>,
            clock: &'a ::cmdr_fs::volume::ScanListingClock
        ) -> Result<Vec<::cmdr_fs::entry::FileEntry>, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, max_concurrent_scan_listings) => { $crate::forward_volume_methods!(@sync $i $w, max_concurrent_scan_listings() -> usize); };
    (@one $i:ident $w:tt, find_stored_spelling) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, find_stored_spelling(
            path: &'a ::cmdr_fs::app_path::AppPath,
            cancel: Option<&'a ::tokio_util::sync::CancellationToken>
        ) -> Result<Option<::cmdr_fs::app_path::AppPathBuf>, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, index_walk) => {
        $crate::forward_volume_methods!(@sync $i $w, index_walk(dir: &::cmdr_fs::app_path::AppPath, is_symlink: bool) -> ::cmdr_fs::volume::IndexWalk);
    };
    (@one $i:ident $w:tt, begin_scan_session) => { $crate::forward_volume_methods!(@async $i $w, 'a, begin_scan_session() -> ()); };
    (@one $i:ident $w:tt, end_scan_session) => { $crate::forward_volume_methods!(@async $i $w, 'a, end_scan_session() -> ()); };

    // Stats and links.
    (@one $i:ident $w:tt, get_metadata) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, get_metadata(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<::cmdr_fs::entry::FileEntry, ::cmdr_fs::volume::VolumeError>);
    };
    // As the trait has it, so a double that changes `get_metadata` is asked here too: only a phone's answer differs.
    (@one $i:ident $w:tt, fresh_metadata) => {
        fn fresh_metadata<'a>(&'a self, path: &'a ::cmdr_fs::app_path::AppPath) -> ::std::pin::Pin<Box<dyn ::std::future::Future<Output = Result<::cmdr_fs::entry::FileEntry, ::cmdr_fs::volume::VolumeError>> + Send + 'a>> {
            if self.$i.stat_lists_the_parent() { self.$i.fresh_metadata(path) } else { self.get_metadata(path) }
        }
    };
    (@one $i:ident $w:tt, stat_lists_the_parent) => { $crate::forward_volume_methods!(@sync $i $w, stat_lists_the_parent() -> bool); };
    (@one $i:ident $w:tt, exists) => { $crate::forward_volume_methods!(@async $i $w, 'a, exists(path: &'a ::cmdr_fs::app_path::AppPath) -> bool); };
    (@one $i:ident $w:tt, presence) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, presence(path: &'a ::cmdr_fs::app_path::AppPath) -> ::cmdr_fs::volume::Presence);
    };
    (@one $i:ident $w:tt, is_directory) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, is_directory(path: &'a ::cmdr_fs::app_path::AppPath) -> Result<bool, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, entry_kind) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, entry_kind(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<::cmdr_fs::volume::EntryKind, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, tells_links_apart) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, tells_links_apart() -> Result<bool, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, undecided_folder) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, undecided_folder(picked: &'a [::cmdr_fs::app_path::AppPathBuf], go: ::cmdr_fs::volume::FoldersGo) -> Result<Option<::cmdr_fs::volume::FolderTwins>, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, read_link_target) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, read_link_target(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<Option<::std::path::PathBuf>, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, parent_for_dot_dot) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, parent_for_dot_dot(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<::cmdr_fs::app_path::AppPathBuf, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, listings_end_early) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, listings_end_early() -> bool);
    };
    (@one $i:ident $w:tt, can_hold_links) => { $crate::forward_volume_methods!(@sync $i $w, can_hold_links() -> bool); };
    (@one $i:ident $w:tt, links_land_last) => { $crate::forward_volume_methods!(@sync $i $w, links_land_last() -> bool); };
    (@one $i:ident $w:tt, links_among) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, links_among(paths: &'a [::cmdr_fs::app_path::AppPathBuf])
            -> Vec<::cmdr_fs::app_path::AppPathBuf>);
    };
    (@one $i:ident $w:tt, create_symlink) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, create_symlink(path: &'a ::cmdr_fs::app_path::AppPath, target: &'a ::std::path::Path)
            -> Result<(), ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, node_identity) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, node_identity(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<Option<::cmdr_fs::volume::NodeIdentity>, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, reached_node) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, reached_node(path: &'a ::cmdr_fs::app_path::AppPath) -> Option<::cmdr_fs::file_identity::FileId>);
    };
    (@one $i:ident $w:tt, resolved_path) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, resolved_path(path: &'a ::cmdr_fs::app_path::AppPath) -> ::cmdr_fs::volume::RealPath);
    };

    // Writes, metadata, deletes, renames.
    (@one $i:ident $w:tt, create_file) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, create_file(path: &'a ::cmdr_fs::app_path::AppPath, content: &'a [u8])
            -> Result<(), ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, create_directory) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, create_directory(path: &'a ::cmdr_fs::app_path::AppPath) -> Result<(), ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, create_directory_all) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, create_directory_all(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<::cmdr_fs::volume::DirectoryCreation, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, apply_metadata) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, apply_metadata(
            path: &'a ::cmdr_fs::app_path::AppPath,
            carried: &'a ::cmdr_fs::metadata::CarriedMetadata,
            modified: Option<::std::time::SystemTime>
        ) -> ::cmdr_fs::metadata::MetadataReport);
    };
    (@one $i:ident $w:tt, folder_metadata) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, folder_metadata(path: &'a ::cmdr_fs::app_path::AppPath, wanted: ::cmdr_fs::metadata::MetadataClasses)
            -> ::cmdr_fs::metadata::CarriedMetadata);
    };
    (@one $i:ident $w:tt, clear_blockers) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, clear_blockers(path: &'a ::cmdr_fs::app_path::AppPath) -> ::cmdr_fs::metadata::Unblock);
    };
    (@one $i:ident $w:tt, delete) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, delete(path: &'a ::cmdr_fs::app_path::AppPath) -> Result<(), ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, delete_with_cancel) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, delete_with_cancel(
            path: &'a ::cmdr_fs::app_path::AppPath,
            cancel: Option<&'a ::tokio_util::sync::CancellationToken>
        ) -> Result<(), ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, delete_directory) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, delete_directory(
            path: &'a ::cmdr_fs::app_path::AppPath,
            cancel: Option<&'a ::tokio_util::sync::CancellationToken>
        ) -> Result<(), ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, rename) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, rename(
            from: &'a ::cmdr_fs::app_path::AppPath,
            to: &'a ::cmdr_fs::app_path::AppPath,
            force: bool
        ) -> Result<(), ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, rename_work) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, rename_work(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<::cmdr_fs::volume::RenameWork, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, renames_can_copy) => { $crate::forward_volume_methods!(@sync $i $w, renames_can_copy() -> bool); };
    (@one $i:ident $w:tt, tally_subtree) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, tally_subtree(path: &'a ::cmdr_fs::app_path::AppPath, cap: u64)
            -> Result<::cmdr_fs::volume::SubtreeTally, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, delete_files) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, delete_files(paths: &'a [::cmdr_fs::app_path::AppPathBuf])
            -> Vec<Result<(), ::cmdr_fs::volume::VolumeError>>);
    };
    (@one $i:ident $w:tt, delete_batch_size) => {
        $crate::forward_volume_methods!(@sync $i $w, delete_batch_size() -> Option<::std::num::NonZeroUsize>);
    };
    (@one $i:ident $w:tt, list_files_again) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, list_files_again(
            dir: &'a ::cmdr_fs::app_path::AppPath,
            files: &'a [::cmdr_fs::app_path::AppPathBuf]
        ) -> Result<Vec<::cmdr_fs::entry::FileEntry>, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, notify_mutation) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, notify_mutation(
            volume_id: &'a ::cmdr_fs::volume::VolumeId,
            parent_path: &'a ::cmdr_fs::app_path::AppPath,
            mutation: ::cmdr_fs::volume::MutationEvent
        ) -> ());
    };

    // The session.
    (@one $i:ident $w:tt, connection_state) => {
        $crate::forward_volume_methods!(@sync $i $w, connection_state() -> Option<::cmdr_fs::volume::ConnectionState>);
    };
    (@one $i:ident $w:tt, off_switch) => {
        $crate::forward_volume_methods!(@sync $i $w, off_switch() -> Option<::cmdr_fs::volume::OffSwitch>);
    };
    (@one $i:ident $w:tt, connection_generation) => { $crate::forward_volume_methods!(@sync $i $w, connection_generation() -> Option<u64>); };
    (@one $i:ident $w:tt, backend_kind) => { $crate::forward_volume_methods!(@sync $i $w, backend_kind() -> ::cmdr_fs::volume::BackendKind); };
    (@one $i:ident $w:tt, namer) => { $crate::forward_volume_methods!(@sync $i $w, namer() -> ::cmdr_fs::app_path::Namer); };
    (@one $i:ident $w:tt, sign_in_prompt) => { $crate::forward_volume_methods!(@sync $i $w, sign_in_prompt() -> ::cmdr_fs::volume::SignInShape); };
    (@one $i:ident $w:tt, retirement) => { $crate::forward_volume_methods!(@sync $i $w, retirement() -> Option<&::cmdr_fs::volume::Retirement>); };
    (@one $i:ident $w:tt, on_unmount) => { $crate::forward_volume_methods!(@sync $i $w, on_unmount()); };
    (@one $i:ident $w:tt, on_superseded) => { $crate::forward_volume_methods!(@sync $i $w, on_superseded()); };
    (@one $i:ident $w:tt, rejoin_as_superseded) => {
        $crate::forward_volume_methods!(@sync $i $w, rejoin_as_superseded(successor: &dyn ::cmdr_fs::volume::Volume) -> bool);
    };
    (@one $i:ident $w:tt, attempt_reconnect) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, attempt_reconnect() -> Result<(), ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, reconnect_with_credentials) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, reconnect_with_credentials(sign_in: ::cmdr_fs::volume::secret_store::SignIn)
            -> Result<::cmdr_fs::volume::secret_store::SignedIn, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, remember_sign_in) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, remember_sign_in(sign_in: ::cmdr_fs::volume::secret_store::SignIn)
            -> Result<::cmdr_fs::volume::secret_store::SignedIn, ::cmdr_fs::volume::VolumeError>);
    };

    // What the backend offers.
    (@one $i:ident $w:tt, can_watch_listings) => { $crate::forward_volume_methods!(@sync $i $w, can_watch_listings() -> bool); };
    (@one $i:ident $w:tt, supports_local_fs_access) => { $crate::forward_volume_methods!(@sync $i $w, supports_local_fs_access() -> bool); };
    (@one $i:ident $w:tt, paths_are_os_visible) => { $crate::forward_volume_methods!(@sync $i $w, paths_are_os_visible() -> bool); };
    (@one $i:ident $w:tt, opens_by_working_copy) => { $crate::forward_volume_methods!(@sync $i $w, opens_by_working_copy() -> bool); };
    (@one $i:ident $w:tt, has_access_lists) => { $crate::forward_volume_methods!(@sync $i $w, has_access_lists() -> bool); };
    (@one $i:ident $w:tt, supports_xattrs) => { $crate::forward_volume_methods!(@sync $i $w, supports_xattrs() -> bool); };
    (@one $i:ident $w:tt, read_xattr_many) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, read_xattr_many(
            paths: &'a [::cmdr_fs::app_path::AppPathBuf],
            name: &'a str,
            mode: ::cmdr_fs::volume::XattrReadMode
        ) -> Vec<::cmdr_fs::volume::XattrAnswer>);
    };
    (@one $i:ident $w:tt, list_xattrs_many) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, list_xattrs_many(paths: &'a [::cmdr_fs::app_path::AppPathBuf])
            -> Vec<::cmdr_fs::volume::XattrNames>);
    };
    (@one $i:ident $w:tt, write_xattr) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, write_xattr(path: &'a ::cmdr_fs::app_path::AppPath, name: &'a str, value: &'a [u8])
            -> Result<(), ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, remove_xattr) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, remove_xattr(path: &'a ::cmdr_fs::app_path::AppPath, name: &'a str)
            -> Result<(), ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, uniform_attribute_model) => {
        $crate::forward_volume_methods!(@sync $i $w, uniform_attribute_model() -> Option<::cmdr_fs::metadata::AttributeModel>);
    };
    (@one $i:ident $w:tt, supports_attribute_changes) => {
        $crate::forward_volume_methods!(@sync $i $w, supports_attribute_changes() -> bool);
    };
    (@one $i:ident $w:tt, attribute_model_at) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, attribute_model_at(path: &'a ::cmdr_fs::app_path::AppPath)
            -> ::cmdr_fs::metadata::AttributeModelAnswer);
    };
    (@one $i:ident $w:tt, read_attributes) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, read_attributes(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<::cmdr_fs::metadata::AttributeState, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, write_owner) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, write_owner(
            path: &'a ::cmdr_fs::app_path::AppPath,
            owner: ::cmdr_fs::metadata::OwnerIds
        ) -> Result<::cmdr_fs::metadata::AttributeState, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, write_attributes) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, write_attributes(
            path: &'a ::cmdr_fs::app_path::AppPath,
            target: &'a ::cmdr_fs::metadata::AttributeState
        ) -> Result<::cmdr_fs::metadata::AttributeState, ::cmdr_fs::metadata::AttributeWriteError>);
    };
    (@one $i:ident $w:tt, leads_to_another_drive) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, leads_to_another_drive(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<bool, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, has_trash) => { $crate::forward_volume_methods!(@sync $i $w, has_trash() -> bool); };
    (@one $i:ident $w:tt, listing_watch_coverage) => {
        $crate::forward_volume_methods!(@sync $i $w, listing_watch_coverage(path: &::cmdr_fs::app_path::AppPath) -> ::cmdr_fs::volume::WatchCoverage);
    };
    (@one $i:ident $w:tt, watch_listing) => {
        $crate::forward_volume_methods!(@sync $i $w, watch_listing(path: &::cmdr_fs::app_path::AppPath) -> Option<::cmdr_fs::volume::ListingWatch>);
    };
    (@one $i:ident $w:tt, listing_path) => {
        $crate::forward_volume_methods!(@sync $i $w, listing_path(path: &::cmdr_fs::app_path::AppPath) -> ::cmdr_fs::app_path::AppPathBuf);
    };
    (@one $i:ident $w:tt, supports_export) => { $crate::forward_volume_methods!(@sync $i $w, supports_export() -> bool); };
    (@one $i:ident $w:tt, supports_share_links) => { $crate::forward_volume_methods!(@sync $i $w, supports_share_links() -> bool); };
    (@one $i:ident $w:tt, share_link) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, share_link(path: &'a ::cmdr_fs::app_path::AppPath, expires_in: ::cmdr_fs::volume::ShareLinkExpiry)
            -> Result<::cmdr_fs::volume::ShareLink, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, metadata_caps) => { $crate::forward_volume_methods!(@sync $i $w, metadata_caps() -> ::cmdr_fs::metadata::MetadataCaps); };
    (@one $i:ident $w:tt, unicode_forms) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, unicode_forms(path: &'a ::cmdr_fs::app_path::AppPath) -> ::cmdr_fs::volume::UnicodeForms);
    };
    (@one $i:ident $w:tt, supported_dates) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, supported_dates(path: &'a ::cmdr_fs::app_path::AppPath) -> ::cmdr_fs::volume::SupportedDates);
    };
    (@one $i:ident $w:tt, is_writable) => { $crate::forward_volume_methods!(@sync $i $w, is_writable() -> bool); };
    (@one $i:ident $w:tt, mount_class) => { $crate::forward_volume_methods!(@sync $i $w, mount_class() -> Option<::cmdr_fs::volume::MountClass>); };
    (@one $i:ident $w:tt, capabilities) => { $crate::forward_volume_methods!(@sync $i $w, capabilities() -> ::cmdr_fs::volume::VolumeCapabilities); };
    (@one $i:ident $w:tt, max_concurrent_ops) => { $crate::forward_volume_methods!(@sync $i $w, max_concurrent_ops() -> usize); };
    (@one $i:ident $w:tt, operations_are_local) => { $crate::forward_volume_methods!(@sync $i $w, operations_are_local() -> bool); };

    // Scans, space, and extraction.
    (@one $i:ident $w:tt, extraction_is_sequential) => {
        $crate::forward_volume_methods!(@sync $i $w, extraction_is_sequential(path: &::cmdr_fs::app_path::AppPath) -> bool);
    };
    (@one $i:ident $w:tt, unknown_length_files) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, unknown_length_files(path: &'a ::cmdr_fs::app_path::AppPath) -> usize);
    };
    (@one $i:ident $w:tt, unlisted_files) => { $crate::forward_volume_methods!(@sync $i $w, unlisted_files() -> usize); };
    (@one $i:ident $w:tt, open_sequential_extract) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, open_sequential_extract(paths: &'a [::cmdr_fs::app_path::AppPathBuf])
            -> Result<Box<dyn ::cmdr_fs::volume::SequentialExtract>, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, sequential_extract_order) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, sequential_extract_order(paths: &'a [::cmdr_fs::app_path::AppPathBuf])
            -> Vec<::cmdr_fs::app_path::AppPathBuf>);
    };
    (@one $i:ident $w:tt, scan_for_copy) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, scan_for_copy(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<::cmdr_fs::volume::CopyScanResult, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, scan_for_copy_batch) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, scan_for_copy_batch(paths: &'a [::cmdr_fs::app_path::AppPathBuf])
            -> Result<::cmdr_fs::volume::BatchScanResult, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, scan_for_copy_batch_with_boundary) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, scan_for_copy_batch_with_boundary(
            paths: &'a [::cmdr_fs::app_path::AppPathBuf],
            boundary: &'a ::cmdr_fs::volume::ScanBoundary<'a>
        ) -> Result<::cmdr_fs::volume::BatchScanResult, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, scan_for_conflicts) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, scan_for_conflicts(
            source_items: &'a [::cmdr_fs::volume::SourceItemInfo],
            dest_path: &'a ::cmdr_fs::app_path::AppPath
        ) -> Result<Vec<::cmdr_fs::volume::ScanConflict>, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, get_space_info) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, get_space_info() -> Result<::cmdr_fs::volume::SpaceInfo, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, get_live_space_info) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, get_live_space_info() -> Result<::cmdr_fs::volume::SpaceInfo, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, get_space_info_at) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, get_space_info_at(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<::cmdr_fs::volume::SpaceInfo, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, write_access_at) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, write_access_at(path: &'a ::cmdr_fs::app_path::AppPath) -> ::cmdr_fs::volume::WriteAccess);
    };
    (@one $i:ident $w:tt, space_poll_interval) => {
        $crate::forward_volume_methods!(@sync $i $w, space_poll_interval() -> Option<::std::time::Duration>);
    };
    (@one $i:ident $w:tt, local_path) => { $crate::forward_volume_methods!(@sync $i $w, local_path() -> Option<::cmdr_fs::app_path::AppPathBuf>); };
    (@one $i:ident $w:tt, stands_in_for_own_disk) => {
        $crate::forward_volume_methods!(@sync $i $w, stands_in_for_own_disk() -> Option<&::cmdr_fs::app_path::AppPath>);
    };
    (@one $i:ident $w:tt, local_backing_file) => {
        $crate::forward_volume_methods!(@sync $i $w, local_backing_file() -> Option<&::cmdr_fs::app_path::AppPath>);
    };

    // How writes and names land.
    (@one $i:ident $w:tt, supports_streaming) => { $crate::forward_volume_methods!(@sync $i $w, supports_streaming() -> bool); };
    (@one $i:ident $w:tt, supports_unknown_length_writes) => { $crate::forward_volume_methods!(@sync $i $w, supports_unknown_length_writes() -> bool); };
    (@one $i:ident $w:tt, supports_atomic_replace_rename) => { $crate::forward_volume_methods!(@sync $i $w, supports_atomic_replace_rename() -> bool); };
    (@one $i:ident $w:tt, create_directory_errors_on_existing_dir) => {
        $crate::forward_volume_methods!(@sync $i $w, create_directory_errors_on_existing_dir() -> bool);
    };
    (@one $i:ident $w:tt, composes_new_names) => { $crate::forward_volume_methods!(@sync $i $w, composes_new_names() -> bool); };
    (@one $i:ident $w:tt, matches_names_in_any_unicode_form) => {
        $crate::forward_volume_methods!(@sync $i $w, matches_names_in_any_unicode_form() -> bool);
    };
    (@one $i:ident $w:tt, spell_new_name) => {
        $crate::forward_volume_methods!(@sync $i $w, spell_new_name<'n>(name: &'n str) -> ::std::borrow::Cow<'n, str>);
    };

    // Reads.
    (@one $i:ident $w:tt, open_read_stream) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, open_read_stream(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<Box<dyn ::cmdr_fs::volume::VolumeReadStream>, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, open_read_stream_with_hint) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, open_read_stream_with_hint(path: &'a ::cmdr_fs::app_path::AppPath, size_hint: Option<u64>)
            -> Result<Box<dyn ::cmdr_fs::volume::VolumeReadStream>, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, open_read_stream_for_copy) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, open_read_stream_for_copy(
            path: &'a ::cmdr_fs::app_path::AppPath,
            size_hint: Option<u64>,
            ask: ::cmdr_fs::metadata::MetadataAsk
        ) -> Result<Box<dyn ::cmdr_fs::volume::VolumeReadStream>, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, open_read_stream_for_scan) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, open_read_stream_for_scan(path: &'a ::cmdr_fs::app_path::AppPath, size_hint: Option<u64>)
            -> Result<Box<dyn ::cmdr_fs::volume::VolumeReadStream>, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, open_read_stream_at_offset) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, open_read_stream_at_offset(path: &'a ::cmdr_fs::app_path::AppPath, offset: u64)
            -> Result<Box<dyn ::cmdr_fs::volume::VolumeReadStream>, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, resume_read_stream) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, resume_read_stream(
            path: &'a ::cmdr_fs::app_path::AppPath,
            version: &'a ::cmdr_fs::volume::SourceVersion,
            offset: u64
        ) -> Result<Box<dyn ::cmdr_fs::volume::VolumeReadStream>, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, reads_need_a_local_copy) => { $crate::forward_volume_methods!(@sync $i $w, reads_need_a_local_copy() -> bool); };
    (@one $i:ident $w:tt, read_range) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, read_range(path: &'a ::cmdr_fs::app_path::AppPath, offset: u64, len: usize)
            -> Result<Vec<u8>, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, open_random_reader) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, open_random_reader(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<Box<dyn ::cmdr_fs::volume::VolumeRandomReader>, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, pause_releases_read_stream) => { $crate::forward_volume_methods!(@sync $i $w, pause_releases_read_stream() -> bool); };
    (@one $i:ident $w:tt, hold_for_transfer) => {
        $crate::forward_volume_methods!(@sync $i $w, hold_for_transfer() -> Option<::cmdr_fs::volume::TransferHold>);
    };
    (@one $i:ident $w:tt, hold_same_place) => {
        $crate::forward_volume_methods!(@sync $i $w, hold_same_place() -> Option<::cmdr_fs::volume::TransferHold>);
    };
    (@one $i:ident $w:tt, place_now) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, place_now(was: Option<&'a ::cmdr_fs::volume::host::same_place::PlaceLook>)
            -> Result<::cmdr_fs::volume::host::same_place::PlaceNow, ::cmdr_fs::volume::VolumeError>);
    };

    // Foreground yield and liveness.
    (@one $i:ident $w:tt, supports_foreground_yield) => { $crate::forward_volume_methods!(@sync $i $w, supports_foreground_yield() -> bool); };
    (@one $i:ident $w:tt, supports_foreground_yield_as_destination) => { $crate::forward_volume_methods!(@sync $i $w, supports_foreground_yield_as_destination() -> bool); };
    (@one $i:ident $w:tt, connection_liveness) => {
        $crate::forward_volume_methods!(@sync $i $w, connection_liveness() -> Option<::cmdr_fs::volume::ConnectionLiveness>);
    };
    (@one $i:ident $w:tt, connection_bytes_received) => { $crate::forward_volume_methods!(@sync $i $w, connection_bytes_received() -> Option<u64>); };
    (@one $i:ident $w:tt, foreground_pending) => { $crate::forward_volume_methods!(@async $i $w, 'a, foreground_pending() -> bool); };
    (@one $i:ident $w:tt, wait_until_foreground_idle) => { $crate::forward_volume_methods!(@async $i $w, 'a, wait_until_foreground_idle() -> ()); };

    // Writes.
    (@one $i:ident $w:tt, write_is_single_shot) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, write_is_single_shot(length: ::cmdr_fs::volume::StreamLength) -> bool);
    };
    (@one $i:ident $w:tt, publishes_writes_whole) => { $crate::forward_volume_methods!(@sync $i $w, publishes_writes_whole() -> bool); };
    (@one $i:ident $w:tt, create_file_stages_itself) => { $crate::forward_volume_methods!(@sync $i $w, create_file_stages_itself() -> bool); };
    (@one $i:ident $w:tt, cut_off_write_may_land_late) => { $crate::forward_volume_methods!(@sync $i $w, cut_off_write_may_land_late() -> bool); };
    (@one $i:ident $w:tt, write_and_land) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, write_and_land(
            temp: &'a ::cmdr_fs::app_path::AppPath,
            final_path: &'a ::cmdr_fs::app_path::AppPath,
            length: ::cmdr_fs::volume::StreamLength,
            stream: Box<dyn ::cmdr_fs::volume::VolumeReadStream>,
            on_progress: &'a (dyn Fn(::cmdr_fs::volume::StreamWriteProgress) -> ::std::ops::ControlFlow<()> + Sync)
        ) -> Result<::cmdr_fs::volume::LandedWrite, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, write_from_stream) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, write_from_stream(
            dest: &'a ::cmdr_fs::app_path::AppPath,
            mode: ::cmdr_fs::volume::WriteMode,
            length: ::cmdr_fs::volume::StreamLength,
            stream: Box<dyn ::cmdr_fs::volume::VolumeReadStream>,
            on_progress: &'a (dyn Fn(::cmdr_fs::volume::StreamWriteProgress) -> ::std::ops::ControlFlow<()> + Sync)
        ) -> Result<::cmdr_fs::volume::StreamWritten, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, write_giving_access) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, write_giving_access(
            temp: &'a ::cmdr_fs::app_path::AppPath,
            mode: ::cmdr_fs::volume::WriteMode,
            access_of: &'a ::cmdr_fs::app_path::AppPath,
            length: ::cmdr_fs::volume::StreamLength,
            stream: Box<dyn ::cmdr_fs::volume::VolumeReadStream>,
            on_progress: &'a (dyn Fn(::cmdr_fs::volume::StreamWriteProgress) -> ::std::ops::ControlFlow<()> + Sync)
        ) -> Result<::cmdr_fs::volume::GivenAccess, ::cmdr_fs::volume::NotPublished>);
    };
    (@one $i:ident $w:tt, renew_access) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, renew_access(temp: &'a ::cmdr_fs::app_path::AppPath, access_of: &'a ::cmdr_fs::app_path::AppPath) -> Result<::cmdr_fs::volume::GivenAccess, ::cmdr_fs::volume::NotPublished>);
    };
    (@one $i:ident $w:tt, publish_whole) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, publish_whole(
            path: &'a ::cmdr_fs::app_path::AppPath,
            onto: ::cmdr_fs::volume::PublishOnto<'a>,
            length: ::cmdr_fs::volume::StreamLength,
            stream: Box<dyn ::cmdr_fs::volume::VolumeReadStream>,
            on_progress: &'a (dyn Fn(::cmdr_fs::volume::StreamWriteProgress) -> ::std::ops::ControlFlow<()> + Sync)
        ) -> Result<::cmdr_fs::volume::PublishedFile, ::cmdr_fs::volume::NotPublished>);
    };
    (@one $i:ident $w:tt, continues_writes) => { $crate::forward_volume_methods!(@sync $i $w, continues_writes() -> bool); };
    (@one $i:ident $w:tt, continue_write_from_stream) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, continue_write_from_stream(
            target: &'a ::cmdr_fs::app_path::AppPath,
            at: u64,
            length: ::cmdr_fs::volume::StreamLength,
            stream: Box<dyn ::cmdr_fs::volume::VolumeReadStream>,
            on_progress: &'a (dyn Fn(::cmdr_fs::volume::StreamWriteProgress) -> ::std::ops::ControlFlow<()> + Sync)
        ) -> Result<::cmdr_fs::volume::StreamWritten, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident [], flush_writes) => {
        fn flush_writes(&self) -> ::std::pin::Pin<Box<dyn ::std::future::Future<Output = Result<::cmdr_fs::volume::Flushed, ::cmdr_fs::volume::VolumeError>> + Send + '_>> {
            self.$i.flush_writes()
        }
    };
    (@one $i:ident [traced $trace:ident], flush_writes) => {
        fn flush_writes(&self) -> ::std::pin::Pin<Box<dyn ::std::future::Future<Output = Result<::cmdr_fs::volume::Flushed, ::cmdr_fs::volume::VolumeError>> + Send + '_>> {
            let firing = self.$trace("flush_writes", ::std::vec::Vec::new(), true);
            $crate::transfer::volume::fire_on_result(firing, || self.$i.flush_writes())
        }
    };
    (@one $i:ident [gated $gate:ident], flush_writes) => {
        fn flush_writes(&self) -> ::std::pin::Pin<Box<dyn ::std::future::Future<Output = Result<::cmdr_fs::volume::Flushed, ::cmdr_fs::volume::VolumeError>> + Send + '_>> {
            Box::pin(async move {
                self.$gate()?;
                self.$i.flush_writes().await
            })
        }
    };

    // Copies on the server. A `source` that is this wrapper reaches the inner
    // volume as the inner volume, so its same-instance test still says yes.
    (@one $i:ident $w:tt, copy_within) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, copy_within(
            from: &'a ::cmdr_fs::app_path::AppPath,
            to: &'a ::cmdr_fs::app_path::AppPath,
            on_progress: &'a (dyn Fn(u64, u64) -> ::std::ops::ControlFlow<()> + Sync)
        ) -> Result<u64, ::cmdr_fs::volume::VolumeError>);
    };
    (@one $i:ident $w:tt, supports_copy_within) => { $crate::forward_volume_methods!(@sync $i $w, supports_copy_within() -> bool); };
    (@one $i:ident [traced $trace:ident], may_copy_on_server_from) => {
        $crate::forward_volume_methods!(@one $i [], may_copy_on_server_from);
    };
    (@one $i:ident [], may_copy_on_server_from) => {
        fn may_copy_on_server_from(&self, source: &dyn ::cmdr_fs::volume::Volume) -> bool {
            let source: &dyn ::cmdr_fs::volume::Volume =
                if ::std::ptr::addr_eq(source as *const dyn ::cmdr_fs::volume::Volume, self as *const Self) { &*self.$i } else { source };
            self.$i.may_copy_on_server_from(source)
        }
    };
    (@one $i:ident [], copy_on_server) => {
        fn copy_on_server<'a>(
            &'a self,
            source: &'a dyn ::cmdr_fs::volume::Volume,
            from: &'a ::cmdr_fs::app_path::AppPath,
            to: &'a ::cmdr_fs::app_path::AppPath,
            mode: ::cmdr_fs::volume::WriteMode,
            progress: &'a dyn ::cmdr_fs::volume::ServerCopyProgress,
        ) -> ::std::pin::Pin<Box<dyn ::std::future::Future<Output = Result<::cmdr_fs::volume::StreamWritten, ::cmdr_fs::volume::VolumeError>> + Send + 'a>> {
            let source: &'a dyn ::cmdr_fs::volume::Volume =
                if ::std::ptr::addr_eq(source as *const dyn ::cmdr_fs::volume::Volume, self as *const Self) { &*self.$i } else { source };
            self.$i.copy_on_server(source, from, to, mode, progress)
        }
    };
    (@one $i:ident [traced $trace:ident], copy_on_server) => {
        fn copy_on_server<'a>(
            &'a self,
            source: &'a dyn ::cmdr_fs::volume::Volume,
            from: &'a ::cmdr_fs::app_path::AppPath,
            to: &'a ::cmdr_fs::app_path::AppPath,
            mode: ::cmdr_fs::volume::WriteMode,
            progress: &'a dyn ::cmdr_fs::volume::ServerCopyProgress,
        ) -> ::std::pin::Pin<Box<dyn ::std::future::Future<Output = Result<::cmdr_fs::volume::StreamWritten, ::cmdr_fs::volume::VolumeError>> + Send + 'a>> {
            let firing = self.$trace("copy_on_server", $crate::forward_volume_methods!(@paths from, to), true);
            let source: &'a dyn ::cmdr_fs::volume::Volume =
                if ::std::ptr::addr_eq(source as *const dyn ::cmdr_fs::volume::Volume, self as *const Self) { &*self.$i } else { source };
            $crate::transfer::volume::fire_on_result(firing, || self.$i.copy_on_server(source, from, to, mode, progress))
        }
    };
    (@one $i:ident [gated $gate:ident], copy_on_server) => {
        fn copy_on_server<'a>(
            &'a self,
            source: &'a dyn ::cmdr_fs::volume::Volume,
            from: &'a ::cmdr_fs::app_path::AppPath,
            to: &'a ::cmdr_fs::app_path::AppPath,
            mode: ::cmdr_fs::volume::WriteMode,
            progress: &'a dyn ::cmdr_fs::volume::ServerCopyProgress,
        ) -> ::std::pin::Pin<Box<dyn ::std::future::Future<Output = Result<::cmdr_fs::volume::StreamWritten, ::cmdr_fs::volume::VolumeError>> + Send + 'a>> {
            let source: &'a dyn ::cmdr_fs::volume::Volume =
                if ::std::ptr::addr_eq(source as *const dyn ::cmdr_fs::volume::Volume, self as *const Self) { &*self.$i } else { source };
            Box::pin(async move {
                self.$gate()?;
                self.$i.copy_on_server(source, from, to, mode, progress).await
            })
        }
    };

    // A tail written in place, after a server copy (a remote zip edit's lean commit).
    (@one $i:ident $w:tt, supports_write_at_offset) => { $crate::forward_volume_methods!(@sync $i $w, supports_write_at_offset() -> bool); };
    (@one $i:ident $w:tt, write_at_offset) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, write_at_offset(
            target: &'a ::cmdr_fs::app_path::AppPath,
            at: u64,
            stream: Box<dyn ::cmdr_fs::volume::VolumeReadStream>,
            on_progress: &'a (dyn Fn(u64) -> ::std::ops::ControlFlow<()> + Sync)
        ) -> Result<u64, ::cmdr_fs::volume::VolumeError>);
    };
}
