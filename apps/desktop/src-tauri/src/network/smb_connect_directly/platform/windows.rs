//! Windows: Credential Manager keeps the SMB passwords Explorer saved where only Windows' own
//! sign-in can read them (`os_mount/platform/windows/credential_manager.rs`), so there's none to
//! connect directly with.

pub(crate) use super::unsupported::{connect_directly_with_system_saved_password, system_has_saved_password};
