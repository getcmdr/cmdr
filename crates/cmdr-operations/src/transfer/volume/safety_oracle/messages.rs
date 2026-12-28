//! Every clause's message: the `expect` text of its mutant record, so ❌ never
//! reword one without its record.

/// Clause 1, and the end-of-program check.
pub(crate) const USER_BYTES_LOST: &str = "user bytes lost";
/// Clause 2.
pub(crate) const DEST_ONLY_CHANGED: &str = "dest-only file changed";
/// Clause 3.
pub(crate) const COPY_CHANGED_SOURCE: &str = "a copy changed its source";
/// Clause 4.
pub(crate) const DELIVERY_MISSING: &str = "approved delivery missing";
/// Clause 10: a folder a move skips whole (`Transfer::skips_folder_merges`) changed.
pub(crate) const SKIPPED_FOLDER_CHANGED: &str = "a move changed a folder it was to leave";
/// Clause 5.
pub(crate) const MOVE_REMOVED_UNLANDED: &str = "a move removed a source that didn't land";
/// Clause 6.
pub(crate) const ARCHIVE_TORN: &str = "the archive is torn";
/// Clause 7.
pub(crate) const ROLLBACK_LEFT_NEW: &str = "a rollback left new files";
/// Clause 12: a rollback that says it's done left a picked item away from its place, or a replaced one replaced.
pub(crate) const ROLLBACK_NOT_HOME: &str = "a rollback didn't put things back";
/// Clause 11: something new that's no picked item, whole, at a place the person sent it.
pub(crate) const LANDED_UNASKED: &str = "something landed that nobody asked for";
/// Clause 13: an item the operation says it couldn't transfer isn't at its source as it was, or its place at the
/// destination changed.
pub(crate) const LISTED_NOT_KEPT: &str = "a listed failure wasn't kept as it was";
/// Clause 14: what an operation says about its failures, or about what it isn't sure of, isn't so.
pub(crate) const LIST_UNTRUE: &str = "the list of failures isn't true";
/// Clause 8.
pub(crate) const TEMP_UNREPORTED: &str = "a temp was left unreported";
/// Clause 9: an operation that never settled.
pub(crate) const NEVER_SETTLED: &str = "the operation never settled";
/// Clause 9: an operation that settled more than once.
pub(crate) const SETTLED_TWICE: &str = "the operation settled twice";
/// Clause 9: an operation that settled with no terminal event before it.
pub(crate) const NO_OUTCOME: &str = "the operation ended with no outcome";
/// Clause A1: an item outside the selection changed (a link, or what it points at, too).
pub(crate) const ATTRIBUTES_OUTSIDE: &str = "an attributes change reached outside its selection";
/// Clause A2 (in `assert_change`): an item landed neither its exact target nor stayed as it was.
pub(crate) const ATTRIBUTES_UNTOUCHED_BIT: &str = "an attributes change moved a bit nobody asked for";
/// Clause A3: a journal row disagrees with the volume, or a change has no row.
pub(crate) const ATTRIBUTES_JOURNAL: &str = "an attributes row disagrees with the volume";
/// Clause A4: an item the change skipped went uncounted.
pub(crate) const ATTRIBUTES_UNCOUNTED: &str = "an attributes skip went uncounted";
/// Clause A5: a folder (or an undo's write) was written on the wrong side of its contents.
pub(crate) const ATTRIBUTES_ACCESS_ORDER: &str = "an attributes write broke the access order";
/// Clause A6: an undo wrote something but the exact prior state, or skipped uncounted.
pub(crate) const UNDO_NOT_EXACT: &str = "an undo didn't restore exactly";
/// Clause U1: an undo of a transfer changed, removed, or made something that wasn't the transfer's.
pub(crate) const UNDO_TOUCHED_OTHERS: &str = "an undo touched something the operation didn't put there";
/// Clause U2: a transfer undone with nothing changed since left the disk other than it was.
pub(crate) const UNDO_NOT_WHOLE: &str = "an undo right after its operation didn't put everything back";
/// Clause U3: an undo that says it skipped nothing left something of the transfer's in place.
pub(crate) const UNDO_LEFT_UNSAID: &str = "an undo left something behind without saying so";
/// After a crash: an original is gone from every volume, or a folder from its place.
pub(crate) const CRASH_LOST_ORIGINAL: &str = "a crash lost an original";
/// After a crash: an original is whole, at a name that isn't its own and that no notice gives.
pub(crate) const CRASH_UNREPORTED: &str = "a crash left an original where nothing says it is";
/// After a crash: a file at a person's name holds no whole file.
pub(crate) const CRASH_LEFT_PARTIAL: &str = "a crash left part of a file under a real name";
/// After a crash: a scratch name nothing explains.
pub(crate) const CRASH_LEFT_SCRATCH: &str = "a crash left a scratch file nothing explains";
/// Every message above, which the shrinker matches a failure by.
#[cfg(feature = "fuzzing")]
pub(crate) const ALL: [&str; 29] = [
    USER_BYTES_LOST,
    DEST_ONLY_CHANGED,
    COPY_CHANGED_SOURCE,
    DELIVERY_MISSING,
    SKIPPED_FOLDER_CHANGED,
    MOVE_REMOVED_UNLANDED,
    ARCHIVE_TORN,
    ROLLBACK_LEFT_NEW,
    ROLLBACK_NOT_HOME,
    LANDED_UNASKED,
    LISTED_NOT_KEPT,
    LIST_UNTRUE,
    TEMP_UNREPORTED,
    NEVER_SETTLED,
    SETTLED_TWICE,
    NO_OUTCOME,
    ATTRIBUTES_OUTSIDE,
    ATTRIBUTES_UNTOUCHED_BIT,
    ATTRIBUTES_JOURNAL,
    ATTRIBUTES_UNCOUNTED,
    ATTRIBUTES_ACCESS_ORDER,
    UNDO_NOT_EXACT,
    UNDO_TOUCHED_OTHERS,
    UNDO_NOT_WHOLE,
    UNDO_LEFT_UNSAID,
    CRASH_LOST_ORIGINAL,
    CRASH_UNREPORTED,
    CRASH_LEFT_PARTIAL,
    CRASH_LEFT_SCRATCH,
];
