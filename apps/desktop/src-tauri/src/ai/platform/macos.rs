//! macOS: the Apple code signature, checked against our team.

use std::path::Path;

pub(crate) fn is_signed_by_cmdr(file: &Path) -> bool {
    match cmdr_update_trust::verify_runtime_file(file) {
        Ok(()) => true,
        Err(refusal) => {
            log::info!("AI: a llama-server runtime file didn't pass its signature check: {refusal}");
            false
        }
    }
}
