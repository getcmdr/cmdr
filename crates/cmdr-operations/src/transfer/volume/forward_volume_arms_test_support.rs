//! One arm per `Volume` method, with its signature: what [`forward_volume_methods!`](crate::forward_volume_methods)
//! (`forward_volume_test_support.rs`) forwards a method by. ❌ Never called from
//! anywhere else.

/// `(field shape, method)` writes that method's forward to `field`, in one of the
/// shapes `forward_volume_methods!`'s `@sync` and `@async` define.
#[macro_export]
macro_rules! forward_volume_arm {
    // Identity, lanes, and listings.
    ($i:ident $w:tt, name) => { $crate::forward_volume_methods!(@sync $i $w, name() -> &str); };
    ($i:ident $w:tt, root) => { $crate::forward_volume_methods!(@sync $i $w, root() -> &::cmdr_fs::app_path::AppPath); };
    ($i:ident $w:tt, addressed_at) => {
        $crate::forward_volume_methods!(@sync $i $w, addressed_at(root: &::cmdr_fs::app_path::AppPath) -> Option<::std::sync::Arc<dyn ::cmdr_fs::volume::Volume>>);
    };
    ($i:ident $w:tt, rerooted) => {
        $crate::forward_volume_methods!(@sync $i $w, rerooted(new_root: &::cmdr_fs::app_path::AppPath) -> Option<::std::sync::Arc<dyn ::cmdr_fs::volume::Volume>>);
    };
    ($i:ident $w:tt, note_root_mount_gone) => { $crate::forward_volume_methods!(@sync $i $w, note_root_mount_gone()); };
    ($i:ident $w:tt, routes_over_a_parent) => { $crate::forward_volume_methods!(@sync $i $w, routes_over_a_parent() -> bool); };
    ($i:ident $w:tt, as_password_locked) => {
        $crate::forward_volume_methods!(@sync $i $w, as_password_locked() -> Option<&dyn ::cmdr_fs::volume::PasswordLocked>);
    };
    ($i:ident $w:tt, lane_key) => { $crate::forward_volume_methods!(@sync $i $w, lane_key() -> ::cmdr_fs::volume::LaneKey); };
    ($i:ident $w:tt, list_directory) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, list_directory(
            path: &'a ::cmdr_fs::app_path::AppPath,
            on_progress: Option<&'a (dyn Fn(::cmdr_fs::volume::ListingProgress) + Sync)>
        ) -> Result<Vec<::cmdr_fs::entry::FileEntry>, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, list_directory_with_cancel) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, list_directory_with_cancel(
            path: &'a ::cmdr_fs::app_path::AppPath,
            on_progress: Option<&'a (dyn Fn(::cmdr_fs::volume::ListingProgress) + Sync)>,
            cancel: Option<&'a ::tokio_util::sync::CancellationToken>
        ) -> Result<Vec<::cmdr_fs::entry::FileEntry>, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, list_directory_for_pane) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, list_directory_for_pane(
            path: &'a ::cmdr_fs::app_path::AppPath,
            on_progress: Option<&'a (dyn Fn(::cmdr_fs::volume::ListingProgress) + Sync)>,
            cancel: Option<&'a ::tokio_util::sync::CancellationToken>
        ) -> Result<Vec<::cmdr_fs::entry::FileEntry>, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, list_directory_for_refresh) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, list_directory_for_refresh(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<Vec<::cmdr_fs::entry::FileEntry>, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, list_directory_as_source) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, list_directory_as_source(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<Vec<::cmdr_fs::entry::FileEntry>, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, list_directory_for_scan) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, list_directory_for_scan(
            path: &'a ::cmdr_fs::app_path::AppPath,
            cancel: Option<&'a ::tokio_util::sync::CancellationToken>,
            clock: &'a ::cmdr_fs::volume::ScanListingClock
        ) -> Result<Vec<::cmdr_fs::entry::FileEntry>, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, max_concurrent_scan_listings) => { $crate::forward_volume_methods!(@sync $i $w, max_concurrent_scan_listings() -> usize); };
    ($i:ident $w:tt, find_stored_spelling) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, find_stored_spelling(
            path: &'a ::cmdr_fs::app_path::AppPath,
            cancel: Option<&'a ::tokio_util::sync::CancellationToken>
        ) -> Result<Option<::cmdr_fs::app_path::AppPathBuf>, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, index_walk) => {
        $crate::forward_volume_methods!(@sync $i $w, index_walk(dir: &::cmdr_fs::app_path::AppPath, is_symlink: bool) -> ::cmdr_fs::volume::IndexWalk);
    };
    ($i:ident $w:tt, begin_scan_session) => { $crate::forward_volume_methods!(@async $i $w, 'a, begin_scan_session() -> ()); };
    ($i:ident $w:tt, end_scan_session) => { $crate::forward_volume_methods!(@async $i $w, 'a, end_scan_session() -> ()); };

    // Stats and links.
    ($i:ident $w:tt, get_metadata) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, get_metadata(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<::cmdr_fs::entry::FileEntry, ::cmdr_fs::volume::VolumeError>);
    };
    // As the trait has it, so a double that changes `get_metadata` is asked here too: only a phone's answer differs.
    ($i:ident $w:tt, fresh_metadata) => {
        fn fresh_metadata<'a>(&'a self, path: &'a ::cmdr_fs::app_path::AppPath) -> ::std::pin::Pin<Box<dyn ::std::future::Future<Output = Result<::cmdr_fs::entry::FileEntry, ::cmdr_fs::volume::VolumeError>> + Send + 'a>> {
            if self.$i.stat_lists_the_parent() { self.$i.fresh_metadata(path) } else { self.get_metadata(path) }
        }
    };
    ($i:ident $w:tt, stat_lists_the_parent) => { $crate::forward_volume_methods!(@sync $i $w, stat_lists_the_parent() -> bool); };
    ($i:ident $w:tt, exists) => { $crate::forward_volume_methods!(@async $i $w, 'a, exists(path: &'a ::cmdr_fs::app_path::AppPath) -> bool); };
    ($i:ident $w:tt, presence) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, presence(path: &'a ::cmdr_fs::app_path::AppPath) -> ::cmdr_fs::volume::Presence);
    };
    ($i:ident $w:tt, is_directory) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, is_directory(path: &'a ::cmdr_fs::app_path::AppPath) -> Result<bool, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, entry_kind) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, entry_kind(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<::cmdr_fs::volume::EntryKind, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, tells_links_apart) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, tells_links_apart() -> Result<bool, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, undecided_folder) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, undecided_folder(picked: &'a [::cmdr_fs::app_path::AppPathBuf], go: ::cmdr_fs::volume::FoldersGo) -> Result<Option<::cmdr_fs::volume::FolderTwins>, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, read_link_target) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, read_link_target(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<Option<::std::path::PathBuf>, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, parent_for_dot_dot) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, parent_for_dot_dot(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<::cmdr_fs::app_path::AppPathBuf, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, listings_end_early) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, listings_end_early() -> bool);
    };
    ($i:ident $w:tt, can_hold_links) => { $crate::forward_volume_methods!(@sync $i $w, can_hold_links() -> bool); };
    ($i:ident $w:tt, links_land_last) => { $crate::forward_volume_methods!(@sync $i $w, links_land_last() -> bool); };
    ($i:ident $w:tt, links_among) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, links_among(paths: &'a [::cmdr_fs::app_path::AppPathBuf])
            -> Vec<::cmdr_fs::app_path::AppPathBuf>);
    };
    ($i:ident $w:tt, create_symlink) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, create_symlink(path: &'a ::cmdr_fs::app_path::AppPath, target: &'a ::std::path::Path)
            -> Result<(), ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, node_identity) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, node_identity(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<Option<::cmdr_fs::volume::NodeIdentity>, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, reached_node) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, reached_node(path: &'a ::cmdr_fs::app_path::AppPath) -> Option<::cmdr_fs::file_identity::FileId>);
    };
    ($i:ident $w:tt, resolved_path) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, resolved_path(path: &'a ::cmdr_fs::app_path::AppPath) -> ::cmdr_fs::volume::RealPath);
    };

    // Writes, metadata, deletes, renames.
    ($i:ident $w:tt, create_file) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, create_file(path: &'a ::cmdr_fs::app_path::AppPath, content: &'a [u8])
            -> Result<(), ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, create_directory) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, create_directory(path: &'a ::cmdr_fs::app_path::AppPath) -> Result<(), ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, create_directory_all) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, create_directory_all(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<::cmdr_fs::volume::DirectoryCreation, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, apply_metadata) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, apply_metadata(
            path: &'a ::cmdr_fs::app_path::AppPath,
            carried: &'a ::cmdr_fs::metadata::CarriedMetadata,
            modified: Option<::std::time::SystemTime>
        ) -> ::cmdr_fs::metadata::MetadataReport);
    };
    ($i:ident $w:tt, folder_metadata) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, folder_metadata(path: &'a ::cmdr_fs::app_path::AppPath, wanted: ::cmdr_fs::metadata::MetadataClasses)
            -> ::cmdr_fs::metadata::CarriedMetadata);
    };
    ($i:ident $w:tt, clear_blockers) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, clear_blockers(path: &'a ::cmdr_fs::app_path::AppPath) -> ::cmdr_fs::metadata::Unblock);
    };
    ($i:ident $w:tt, delete) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, delete(path: &'a ::cmdr_fs::app_path::AppPath) -> Result<(), ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, delete_with_cancel) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, delete_with_cancel(
            path: &'a ::cmdr_fs::app_path::AppPath,
            cancel: Option<&'a ::tokio_util::sync::CancellationToken>
        ) -> Result<(), ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, delete_directory) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, delete_directory(
            path: &'a ::cmdr_fs::app_path::AppPath,
            cancel: Option<&'a ::tokio_util::sync::CancellationToken>
        ) -> Result<(), ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, rename) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, rename(
            from: &'a ::cmdr_fs::app_path::AppPath,
            to: &'a ::cmdr_fs::app_path::AppPath,
            force: bool
        ) -> Result<(), ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, rename_as_listed) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, rename_as_listed(
            from: &'a ::cmdr_fs::app_path::AppPath,
            to: &'a ::cmdr_fs::app_path::AppPath,
            row: &'a ::cmdr_fs::entry::FileEntry
        ) -> Result<::cmdr_fs::volume::AsListed, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, rename_work) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, rename_work(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<::cmdr_fs::volume::RenameWork, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, renames_can_copy) => { $crate::forward_volume_methods!(@sync $i $w, renames_can_copy() -> bool); };
    ($i:ident $w:tt, tally_subtree) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, tally_subtree(path: &'a ::cmdr_fs::app_path::AppPath, cap: u64)
            -> Result<::cmdr_fs::volume::SubtreeTally, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, delete_files) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, delete_files(paths: &'a [::cmdr_fs::app_path::AppPathBuf])
            -> Vec<Result<(), ::cmdr_fs::volume::VolumeError>>);
    };
    ($i:ident $w:tt, delete_batch_size) => {
        $crate::forward_volume_methods!(@sync $i $w, delete_batch_size() -> Option<::std::num::NonZeroUsize>);
    };
    ($i:ident $w:tt, list_files_again) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, list_files_again(
            dir: &'a ::cmdr_fs::app_path::AppPath,
            files: &'a [::cmdr_fs::app_path::AppPathBuf]
        ) -> Result<Vec<::cmdr_fs::entry::FileEntry>, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, notify_mutation) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, notify_mutation(
            volume_id: &'a ::cmdr_fs::volume::VolumeId,
            parent_path: &'a ::cmdr_fs::app_path::AppPath,
            mutation: ::cmdr_fs::volume::MutationEvent
        ) -> ());
    };

    // The session.
    ($i:ident $w:tt, connection_state) => {
        $crate::forward_volume_methods!(@sync $i $w, connection_state() -> Option<::cmdr_fs::volume::ConnectionState>);
    };
    ($i:ident $w:tt, off_switch) => {
        $crate::forward_volume_methods!(@sync $i $w, off_switch() -> Option<::cmdr_fs::volume::OffSwitch>);
    };
    ($i:ident $w:tt, connection_generation) => { $crate::forward_volume_methods!(@sync $i $w, connection_generation() -> Option<u64>); };
    ($i:ident $w:tt, backend_kind) => { $crate::forward_volume_methods!(@sync $i $w, backend_kind() -> ::cmdr_fs::volume::BackendKind); };
    ($i:ident $w:tt, namer) => { $crate::forward_volume_methods!(@sync $i $w, namer() -> ::cmdr_fs::app_path::Namer); };
    ($i:ident $w:tt, sign_in_prompt) => { $crate::forward_volume_methods!(@sync $i $w, sign_in_prompt() -> ::cmdr_fs::volume::SignInShape); };
    ($i:ident $w:tt, retirement) => { $crate::forward_volume_methods!(@sync $i $w, retirement() -> Option<&::cmdr_fs::volume::Retirement>); };
    ($i:ident $w:tt, on_unmount) => { $crate::forward_volume_methods!(@sync $i $w, on_unmount()); };
    ($i:ident $w:tt, on_superseded) => { $crate::forward_volume_methods!(@sync $i $w, on_superseded()); };
    ($i:ident $w:tt, rejoin_as_superseded) => {
        $crate::forward_volume_methods!(@sync $i $w, rejoin_as_superseded(successor: &dyn ::cmdr_fs::volume::Volume) -> bool);
    };
    ($i:ident $w:tt, attempt_reconnect) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, attempt_reconnect() -> Result<(), ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, reconnect_with_credentials) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, reconnect_with_credentials(sign_in: ::cmdr_fs::volume::secret_store::SignIn)
            -> Result<::cmdr_fs::volume::secret_store::SignedIn, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, remember_sign_in) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, remember_sign_in(sign_in: ::cmdr_fs::volume::secret_store::SignIn)
            -> Result<::cmdr_fs::volume::secret_store::SignedIn, ::cmdr_fs::volume::VolumeError>);
    };

    // What the backend offers.
    ($i:ident $w:tt, can_watch_listings) => { $crate::forward_volume_methods!(@sync $i $w, can_watch_listings() -> bool); };
    ($i:ident $w:tt, supports_local_fs_access) => { $crate::forward_volume_methods!(@sync $i $w, supports_local_fs_access() -> bool); };
    ($i:ident $w:tt, paths_are_os_visible) => { $crate::forward_volume_methods!(@sync $i $w, paths_are_os_visible() -> bool); };
    ($i:ident $w:tt, opens_by_working_copy) => { $crate::forward_volume_methods!(@sync $i $w, opens_by_working_copy() -> bool); };
    ($i:ident $w:tt, has_access_lists) => { $crate::forward_volume_methods!(@sync $i $w, has_access_lists() -> bool); };
    ($i:ident $w:tt, supports_xattrs) => { $crate::forward_volume_methods!(@sync $i $w, supports_xattrs() -> bool); };
    ($i:ident $w:tt, read_xattr_many) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, read_xattr_many(
            paths: &'a [::cmdr_fs::app_path::AppPathBuf],
            name: &'a str,
            mode: ::cmdr_fs::volume::XattrReadMode
        ) -> Vec<::cmdr_fs::volume::XattrAnswer>);
    };
    ($i:ident $w:tt, list_xattrs_many) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, list_xattrs_many(paths: &'a [::cmdr_fs::app_path::AppPathBuf])
            -> Vec<::cmdr_fs::volume::XattrNames>);
    };
    ($i:ident $w:tt, write_xattr) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, write_xattr(path: &'a ::cmdr_fs::app_path::AppPath, name: &'a str, value: &'a [u8])
            -> Result<(), ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, remove_xattr) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, remove_xattr(path: &'a ::cmdr_fs::app_path::AppPath, name: &'a str)
            -> Result<(), ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, uniform_attribute_model) => {
        $crate::forward_volume_methods!(@sync $i $w, uniform_attribute_model() -> Option<::cmdr_fs::metadata::AttributeModel>);
    };
    ($i:ident $w:tt, supports_attribute_changes) => {
        $crate::forward_volume_methods!(@sync $i $w, supports_attribute_changes() -> bool);
    };
    ($i:ident $w:tt, attribute_model_at) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, attribute_model_at(path: &'a ::cmdr_fs::app_path::AppPath)
            -> ::cmdr_fs::metadata::AttributeModelAnswer);
    };
    ($i:ident $w:tt, read_attributes) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, read_attributes(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<::cmdr_fs::metadata::AttributeState, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, write_owner) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, write_owner(
            path: &'a ::cmdr_fs::app_path::AppPath,
            owner: ::cmdr_fs::metadata::OwnerIds
        ) -> Result<::cmdr_fs::metadata::AttributeState, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, write_attributes) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, write_attributes(
            path: &'a ::cmdr_fs::app_path::AppPath,
            target: &'a ::cmdr_fs::metadata::AttributeState
        ) -> Result<::cmdr_fs::metadata::AttributeState, ::cmdr_fs::metadata::AttributeWriteError>);
    };
    ($i:ident $w:tt, leads_to_another_drive) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, leads_to_another_drive(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<bool, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, has_trash) => { $crate::forward_volume_methods!(@sync $i $w, has_trash() -> bool); };
    ($i:ident $w:tt, listing_watch_coverage) => {
        $crate::forward_volume_methods!(@sync $i $w, listing_watch_coverage(path: &::cmdr_fs::app_path::AppPath) -> ::cmdr_fs::volume::WatchCoverage);
    };
    ($i:ident $w:tt, watch_listing) => {
        $crate::forward_volume_methods!(@sync $i $w, watch_listing(path: &::cmdr_fs::app_path::AppPath) -> Option<::cmdr_fs::volume::ListingWatch>);
    };
    ($i:ident $w:tt, listing_path) => {
        $crate::forward_volume_methods!(@sync $i $w, listing_path(path: &::cmdr_fs::app_path::AppPath) -> ::cmdr_fs::app_path::AppPathBuf);
    };
    ($i:ident $w:tt, supports_export) => { $crate::forward_volume_methods!(@sync $i $w, supports_export() -> bool); };
    ($i:ident $w:tt, supports_share_links) => { $crate::forward_volume_methods!(@sync $i $w, supports_share_links() -> bool); };
    ($i:ident $w:tt, share_link) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, share_link(path: &'a ::cmdr_fs::app_path::AppPath, expires_in: ::cmdr_fs::volume::ShareLinkExpiry)
            -> Result<::cmdr_fs::volume::ShareLink, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, metadata_caps) => { $crate::forward_volume_methods!(@sync $i $w, metadata_caps() -> ::cmdr_fs::metadata::MetadataCaps); };
    ($i:ident $w:tt, unicode_forms) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, unicode_forms(path: &'a ::cmdr_fs::app_path::AppPath) -> ::cmdr_fs::volume::UnicodeForms);
    };
    ($i:ident $w:tt, supported_dates) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, supported_dates(path: &'a ::cmdr_fs::app_path::AppPath) -> ::cmdr_fs::volume::SupportedDates);
    };
    ($i:ident $w:tt, is_writable) => { $crate::forward_volume_methods!(@sync $i $w, is_writable() -> bool); };
    ($i:ident $w:tt, mount_class) => { $crate::forward_volume_methods!(@sync $i $w, mount_class() -> Option<::cmdr_fs::volume::MountClass>); };
    ($i:ident $w:tt, capabilities) => { $crate::forward_volume_methods!(@sync $i $w, capabilities() -> ::cmdr_fs::volume::VolumeCapabilities); };
    ($i:ident $w:tt, max_concurrent_deletes) => {
        $crate::forward_volume_methods!(@sync $i $w, max_concurrent_deletes() -> ::std::num::NonZeroUsize);
    };
    ($i:ident $w:tt, max_concurrent_ops) => { $crate::forward_volume_methods!(@sync $i $w, max_concurrent_ops() -> usize); };
    ($i:ident $w:tt, operations_are_local) => { $crate::forward_volume_methods!(@sync $i $w, operations_are_local() -> bool); };

    // Scans, space, and extraction.
    ($i:ident $w:tt, extraction_is_sequential) => {
        $crate::forward_volume_methods!(@sync $i $w, extraction_is_sequential(path: &::cmdr_fs::app_path::AppPath) -> bool);
    };
    ($i:ident $w:tt, unknown_length_files) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, unknown_length_files(path: &'a ::cmdr_fs::app_path::AppPath) -> usize);
    };
    ($i:ident $w:tt, unlisted_files) => { $crate::forward_volume_methods!(@sync $i $w, unlisted_files() -> usize); };
    ($i:ident $w:tt, check_before_copying_out) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, check_before_copying_out(
            on_progress: &'a (dyn Fn(::cmdr_fs::volume::SourceCheckProgress) + Sync)
        ) -> Result<(), ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, copies_go_unchecked) => { $crate::forward_volume_methods!(@sync $i $w, copies_go_unchecked() -> bool); };
    ($i:ident $w:tt, open_sequential_extract) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, open_sequential_extract(paths: &'a [::cmdr_fs::app_path::AppPathBuf])
            -> Result<Box<dyn ::cmdr_fs::volume::SequentialExtract>, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, sequential_extract_order) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, sequential_extract_order(paths: &'a [::cmdr_fs::app_path::AppPathBuf])
            -> Vec<::cmdr_fs::app_path::AppPathBuf>);
    };
    ($i:ident $w:tt, scan_for_copy) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, scan_for_copy(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<::cmdr_fs::volume::CopyScanResult, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, scan_for_copy_batch) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, scan_for_copy_batch(paths: &'a [::cmdr_fs::app_path::AppPathBuf])
            -> Result<::cmdr_fs::volume::BatchScanResult, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, scan_for_copy_batch_with_boundary) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, scan_for_copy_batch_with_boundary(
            paths: &'a [::cmdr_fs::app_path::AppPathBuf],
            boundary: &'a ::cmdr_fs::volume::ScanBoundary<'a>
        ) -> Result<::cmdr_fs::volume::BatchScanResult, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, scan_for_conflicts) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, scan_for_conflicts(
            source_items: &'a [::cmdr_fs::volume::SourceItemInfo],
            dest_path: &'a ::cmdr_fs::app_path::AppPath
        ) -> Result<Vec<::cmdr_fs::volume::ScanConflict>, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, get_space_info) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, get_space_info() -> Result<::cmdr_fs::volume::SpaceInfo, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, get_live_space_info) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, get_live_space_info() -> Result<::cmdr_fs::volume::SpaceInfo, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, get_space_info_at) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, get_space_info_at(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<::cmdr_fs::volume::SpaceInfo, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, write_access_at) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, write_access_at(path: &'a ::cmdr_fs::app_path::AppPath) -> ::cmdr_fs::volume::WriteAccess);
    };
    ($i:ident $w:tt, space_poll_interval) => {
        $crate::forward_volume_methods!(@sync $i $w, space_poll_interval() -> Option<::std::time::Duration>);
    };
    ($i:ident $w:tt, local_path) => { $crate::forward_volume_methods!(@sync $i $w, local_path() -> Option<::cmdr_fs::app_path::AppPathBuf>); };
    ($i:ident $w:tt, stands_in_for_own_disk) => {
        $crate::forward_volume_methods!(@sync $i $w, stands_in_for_own_disk() -> Option<&::cmdr_fs::app_path::AppPath>);
    };
    ($i:ident $w:tt, local_backing_file) => {
        $crate::forward_volume_methods!(@sync $i $w, local_backing_file() -> Option<&::std::path::Path>);
    };

    // How writes and names land.
    ($i:ident $w:tt, supports_streaming) => { $crate::forward_volume_methods!(@sync $i $w, supports_streaming() -> bool); };
    ($i:ident $w:tt, supports_unknown_length_writes) => { $crate::forward_volume_methods!(@sync $i $w, supports_unknown_length_writes() -> bool); };
    ($i:ident $w:tt, supports_atomic_replace_rename) => { $crate::forward_volume_methods!(@sync $i $w, supports_atomic_replace_rename() -> bool); };
    ($i:ident $w:tt, create_directory_errors_on_existing_dir) => {
        $crate::forward_volume_methods!(@sync $i $w, create_directory_errors_on_existing_dir() -> bool);
    };
    ($i:ident $w:tt, composes_new_names) => { $crate::forward_volume_methods!(@sync $i $w, composes_new_names() -> bool); };
    ($i:ident $w:tt, matches_names_in_any_unicode_form) => {
        $crate::forward_volume_methods!(@sync $i $w, matches_names_in_any_unicode_form() -> bool);
    };
    ($i:ident $w:tt, spell_new_name) => {
        $crate::forward_volume_methods!(@sync $i $w, spell_new_name<'n>(name: &'n str) -> ::std::borrow::Cow<'n, str>);
    };

    // Reads.
    ($i:ident $w:tt, open_read_stream) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, open_read_stream(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<Box<dyn ::cmdr_fs::volume::VolumeReadStream>, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, open_read_stream_with_hint) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, open_read_stream_with_hint(path: &'a ::cmdr_fs::app_path::AppPath, size_hint: Option<u64>)
            -> Result<Box<dyn ::cmdr_fs::volume::VolumeReadStream>, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, open_read_stream_for_copy) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, open_read_stream_for_copy(
            path: &'a ::cmdr_fs::app_path::AppPath,
            size_hint: Option<u64>,
            ask: ::cmdr_fs::metadata::MetadataAsk
        ) -> Result<Box<dyn ::cmdr_fs::volume::VolumeReadStream>, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, open_read_stream_for_scan) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, open_read_stream_for_scan(path: &'a ::cmdr_fs::app_path::AppPath, size_hint: Option<u64>)
            -> Result<Box<dyn ::cmdr_fs::volume::VolumeReadStream>, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, open_read_stream_at_offset) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, open_read_stream_at_offset(path: &'a ::cmdr_fs::app_path::AppPath, offset: u64)
            -> Result<Box<dyn ::cmdr_fs::volume::VolumeReadStream>, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, resume_read_stream) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, resume_read_stream(
            path: &'a ::cmdr_fs::app_path::AppPath,
            version: &'a ::cmdr_fs::volume::SourceVersion,
            offset: u64
        ) -> Result<Box<dyn ::cmdr_fs::volume::VolumeReadStream>, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, reads_need_a_local_copy) => { $crate::forward_volume_methods!(@sync $i $w, reads_need_a_local_copy() -> bool); };
    ($i:ident $w:tt, read_range) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, read_range(path: &'a ::cmdr_fs::app_path::AppPath, offset: u64, len: usize)
            -> Result<Vec<u8>, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, open_random_reader) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, open_random_reader(path: &'a ::cmdr_fs::app_path::AppPath)
            -> Result<Box<dyn ::cmdr_fs::volume::VolumeRandomReader>, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, pause_releases_read_stream) => { $crate::forward_volume_methods!(@sync $i $w, pause_releases_read_stream() -> bool); };
    ($i:ident $w:tt, hold_for_transfer) => {
        $crate::forward_volume_methods!(@sync $i $w, hold_for_transfer() -> Option<::cmdr_fs::volume::TransferHold>);
    };
    ($i:ident $w:tt, hold_same_place) => {
        $crate::forward_volume_methods!(@sync $i $w, hold_same_place() -> Option<::cmdr_fs::volume::TransferHold>);
    };
    ($i:ident $w:tt, place_now) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, place_now(was: Option<&'a ::cmdr_fs::volume::host::same_place::PlaceLook>)
            -> Result<::cmdr_fs::volume::host::same_place::PlaceNow, ::cmdr_fs::volume::VolumeError>);
    };

    // Foreground yield and liveness.
    ($i:ident $w:tt, supports_foreground_yield) => { $crate::forward_volume_methods!(@sync $i $w, supports_foreground_yield() -> bool); };
    ($i:ident $w:tt, supports_foreground_yield_as_destination) => { $crate::forward_volume_methods!(@sync $i $w, supports_foreground_yield_as_destination() -> bool); };
    ($i:ident $w:tt, connection_liveness) => {
        $crate::forward_volume_methods!(@sync $i $w, connection_liveness() -> Option<::cmdr_fs::volume::ConnectionLiveness>);
    };
    ($i:ident $w:tt, connection_bytes_received) => { $crate::forward_volume_methods!(@sync $i $w, connection_bytes_received() -> Option<u64>); };
    ($i:ident $w:tt, foreground_pending) => { $crate::forward_volume_methods!(@async $i $w, 'a, foreground_pending() -> bool); };
    ($i:ident $w:tt, wait_until_foreground_idle) => { $crate::forward_volume_methods!(@async $i $w, 'a, wait_until_foreground_idle() -> ()); };

    // Writes.
    ($i:ident $w:tt, write_is_single_shot) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, write_is_single_shot(length: ::cmdr_fs::volume::StreamLength) -> bool);
    };
    ($i:ident $w:tt, publishes_writes_whole) => { $crate::forward_volume_methods!(@sync $i $w, publishes_writes_whole() -> bool); };
    ($i:ident $w:tt, create_file_stages_itself) => { $crate::forward_volume_methods!(@sync $i $w, create_file_stages_itself() -> bool); };
    ($i:ident $w:tt, cut_off_write_may_land_late) => { $crate::forward_volume_methods!(@sync $i $w, cut_off_write_may_land_late() -> bool); };
    ($i:ident $w:tt, write_and_land) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, write_and_land(
            temp: &'a ::cmdr_fs::app_path::AppPath,
            final_path: &'a ::cmdr_fs::app_path::AppPath,
            length: ::cmdr_fs::volume::StreamLength,
            stream: Box<dyn ::cmdr_fs::volume::VolumeReadStream>,
            on_progress: &'a (dyn Fn(::cmdr_fs::volume::StreamWriteProgress) -> ::std::ops::ControlFlow<()> + Sync)
        ) -> Result<::cmdr_fs::volume::LandedWrite, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, write_from_stream) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, write_from_stream(
            dest: &'a ::cmdr_fs::app_path::AppPath,
            mode: ::cmdr_fs::volume::WriteMode,
            length: ::cmdr_fs::volume::StreamLength,
            stream: Box<dyn ::cmdr_fs::volume::VolumeReadStream>,
            on_progress: &'a (dyn Fn(::cmdr_fs::volume::StreamWriteProgress) -> ::std::ops::ControlFlow<()> + Sync)
        ) -> Result<::cmdr_fs::volume::StreamWritten, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, write_giving_access) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, write_giving_access(
            temp: &'a ::cmdr_fs::app_path::AppPath,
            mode: ::cmdr_fs::volume::WriteMode,
            access_of: &'a ::cmdr_fs::app_path::AppPath,
            length: ::cmdr_fs::volume::StreamLength,
            stream: Box<dyn ::cmdr_fs::volume::VolumeReadStream>,
            on_progress: &'a (dyn Fn(::cmdr_fs::volume::StreamWriteProgress) -> ::std::ops::ControlFlow<()> + Sync)
        ) -> Result<::cmdr_fs::volume::GivenAccess, ::cmdr_fs::volume::NotPublished>);
    };
    ($i:ident $w:tt, renew_access) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, renew_access(temp: &'a ::cmdr_fs::app_path::AppPath, access_of: &'a ::cmdr_fs::app_path::AppPath) -> Result<::cmdr_fs::volume::GivenAccess, ::cmdr_fs::volume::NotPublished>);
    };
    ($i:ident $w:tt, publish_whole) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, publish_whole(
            path: &'a ::cmdr_fs::app_path::AppPath,
            onto: ::cmdr_fs::volume::PublishOnto<'a>,
            length: ::cmdr_fs::volume::StreamLength,
            stream: Box<dyn ::cmdr_fs::volume::VolumeReadStream>,
            on_progress: &'a (dyn Fn(::cmdr_fs::volume::StreamWriteProgress) -> ::std::ops::ControlFlow<()> + Sync)
        ) -> Result<::cmdr_fs::volume::PublishedFile, ::cmdr_fs::volume::NotPublished>);
    };
    ($i:ident $w:tt, sync_app_at) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, sync_app_at(path: &'a ::cmdr_fs::app_path::AppPath) -> Option<String>);
    };
    ($i:ident $w:tt, continues_writes) => { $crate::forward_volume_methods!(@sync $i $w, continues_writes() -> bool); };
    ($i:ident $w:tt, continue_write_from_stream) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, continue_write_from_stream(
            target: &'a ::cmdr_fs::app_path::AppPath,
            at: u64,
            length: ::cmdr_fs::volume::StreamLength,
            stream: Box<dyn ::cmdr_fs::volume::VolumeReadStream>,
            on_progress: &'a (dyn Fn(::cmdr_fs::volume::StreamWriteProgress) -> ::std::ops::ControlFlow<()> + Sync)
        ) -> Result<::cmdr_fs::volume::StreamWritten, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident [], flush_writes) => {
        fn flush_writes(&self) -> ::std::pin::Pin<Box<dyn ::std::future::Future<Output = Result<::cmdr_fs::volume::Flushed, ::cmdr_fs::volume::VolumeError>> + Send + '_>> {
            self.$i.flush_writes()
        }
    };
    ($i:ident [traced $trace:ident], flush_writes) => {
        fn flush_writes(&self) -> ::std::pin::Pin<Box<dyn ::std::future::Future<Output = Result<::cmdr_fs::volume::Flushed, ::cmdr_fs::volume::VolumeError>> + Send + '_>> {
            let firing = self.$trace("flush_writes", ::std::vec::Vec::new(), true);
            $crate::transfer::volume::fire_on_result(firing, || self.$i.flush_writes())
        }
    };
    ($i:ident [gated $gate:ident], flush_writes) => {
        fn flush_writes(&self) -> ::std::pin::Pin<Box<dyn ::std::future::Future<Output = Result<::cmdr_fs::volume::Flushed, ::cmdr_fs::volume::VolumeError>> + Send + '_>> {
            Box::pin(async move {
                self.$gate()?;
                self.$i.flush_writes().await
            })
        }
    };

    // Copies on the server. A `source` that is this wrapper reaches the inner
    // volume as the inner volume, so its same-instance test still says yes.
    ($i:ident $w:tt, copy_within) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, copy_within(
            from: &'a ::cmdr_fs::app_path::AppPath,
            to: &'a ::cmdr_fs::app_path::AppPath,
            on_progress: &'a (dyn Fn(u64, u64) -> ::std::ops::ControlFlow<()> + Sync)
        ) -> Result<u64, ::cmdr_fs::volume::VolumeError>);
    };
    ($i:ident $w:tt, supports_copy_within) => { $crate::forward_volume_methods!(@sync $i $w, supports_copy_within() -> bool); };
    ($i:ident [traced $trace:ident], may_copy_on_server_from) => {
        $crate::forward_volume_arm!($i [], may_copy_on_server_from);
    };
    ($i:ident [], may_copy_on_server_from) => {
        fn may_copy_on_server_from(&self, source: &dyn ::cmdr_fs::volume::Volume) -> bool {
            let source: &dyn ::cmdr_fs::volume::Volume =
                if ::std::ptr::addr_eq(source as *const dyn ::cmdr_fs::volume::Volume, self as *const Self) { &*self.$i } else { source };
            self.$i.may_copy_on_server_from(source)
        }
    };
    ($i:ident [], copy_on_server) => {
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
    ($i:ident [traced $trace:ident], copy_on_server) => {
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
    ($i:ident [gated $gate:ident], copy_on_server) => {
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
    ($i:ident $w:tt, supports_write_at_offset) => { $crate::forward_volume_methods!(@sync $i $w, supports_write_at_offset() -> bool); };
    ($i:ident $w:tt, write_at_offset) => {
        $crate::forward_volume_methods!(@async $i $w, 'a, write_at_offset(
            target: &'a ::cmdr_fs::app_path::AppPath,
            at: u64,
            stream: Box<dyn ::cmdr_fs::volume::VolumeReadStream>,
            on_progress: &'a (dyn Fn(u64) -> ::std::ops::ControlFlow<()> + Sync)
        ) -> Result<u64, ::cmdr_fs::volume::VolumeError>);
    };
}
