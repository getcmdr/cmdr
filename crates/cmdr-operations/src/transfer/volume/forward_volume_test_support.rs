//! [`forward_volume_methods!`](crate::forward_volume_methods): the forwarding every `Volume` double builds on, so a
//! double spends its lines on what it changes and forwards the rest.
//!
//! `forward_volume_arm!` (`forward_volume_arms_test_support.rs`) has an arm for every
//! `Volume` trait method but two: `as_any` (it must return the wrapper itself) and the
//! `playwright-e2e`-gated `inject_error` (the feature is cmdr-fs', so a forward of it
//! would be cfg'd on the caller's own features). `forward_volume_tests.rs` reads the
//! trait's source and fails the day a trait method has no arm.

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
            $( $( ($routed) => { $crate::forward_volume_arm!($via [], $routed); }; )* )*
            $( $( ($gated) => { $crate::forward_volume_arm!($rest [gated $gate], $gated); }; )* )?
            ($d method:ident) => { $crate::forward_volume_arm!($rest $rest_shape, $d method); };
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
        $( $crate::forward_volume_arm!($inner [], $method); )*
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
            rename_as_listed, rename_work, renames_can_copy, tally_subtree, delete_files, delete_batch_size, max_concurrent_deletes, list_files_again,
            notify_mutation, connection_state, off_switch, connection_generation, backend_kind, namer, sign_in_prompt,
            retirement, on_unmount, on_superseded, rejoin_as_superseded, attempt_reconnect, reconnect_with_credentials,
            remember_sign_in, can_watch_listings, supports_local_fs_access, paths_are_os_visible, opens_by_working_copy,
            has_access_lists, supports_xattrs, read_xattr_many, list_xattrs_many, write_xattr, remove_xattr,
            uniform_attribute_model, supports_attribute_changes, attribute_model_at, read_attributes, write_attributes,
            write_owner, leads_to_another_drive, has_trash, listing_watch_coverage, watch_listing, listing_path,
            supports_export, supports_share_links, share_link, metadata_caps, supported_dates, unicode_forms,
            is_writable, mount_class, capabilities, max_concurrent_ops, operations_are_local, extraction_is_sequential,
            unknown_length_files, unlisted_files, check_before_copying_out, copies_go_unchecked, open_sequential_extract, sequential_extract_order, scan_for_copy,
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
            write_and_land, write_giving_access, renew_access, publish_whole, sync_app_at, continues_writes,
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
    // The `&AppPath` and `&[AppPathBuf]` arguments among `args`, in order, as
    // owned paths (`TracedArg`'s two traits pick by type).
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
}
