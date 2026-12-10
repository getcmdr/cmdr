//! Path length validation: whether a destination fits the host's path API and every
//! filesystem's name limit, for a native path or a typed start's landing text.

use std::path::Path;

use super::WriteOperationError;

/// Validates that a LOCAL destination path fits the host's path API
/// (`cmdr_fs::validation::HOST_PATH_LIMIT`, in its unit), and that its name
/// isn't past every filesystem's limit. A name only some destinations refuse
/// (`é` × 200 is 400 bytes but 200 UTF-16 units: APFS and exFAT take it, ext4
/// doesn't) is the destination's own answer, which comes back typed
/// (`ENAMETOOLONG` → `NameTooLong`) and asks per item like any refused name.
pub(crate) fn validate_path_length(dest_path: &Path) -> Result<(), WriteOperationError> {
    let name = dest_path.file_name().map(|name| name.to_string_lossy());
    validate_path_length_text(&crate::wire_paths::path_text(dest_path), name.as_deref())
}

/// [`validate_path_length`] for a landing named as text (a typed start's, `leaf_validation::LeafPath`).
pub(crate) fn validate_path_length_text(path: &str, name: Option<&str>) -> Result<(), WriteOperationError> {
    let limit = cmdr_fs::validation::HOST_PATH_LIMIT;
    if limit.length_of(path) > limit.max {
        return Err(WriteOperationError::IoError {
            path: path.to_owned(),
            message: format!("Path exceeds maximum length of {} {:?}", limit.max, limit.unit).into(),
        });
    }

    if name.is_some_and(cmdr_fs::validation::over_every_name_limit) {
        return Err(WriteOperationError::NameTooLong { path: path.to_owned() });
    }

    Ok(())
}
