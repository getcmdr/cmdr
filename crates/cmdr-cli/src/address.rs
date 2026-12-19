//! Where a Cmdr on a given data dir listens for agents: a Unix domain socket inside an
//! owner-only folder of the data dir, or on Windows a named pipe whose name hashes the data dir.
//! One per data dir, the instance lock's own unit, so a dev build, a worktree build, and the
//! installed app each answer only their own agents.

use std::path::{Path, PathBuf};

/// The owner-only folder the socket sits in. The folder's mode is the first gate: another user
/// can't reach the socket at all.
pub const SOCKET_DIR_NAME: &str = "agent-socket";

/// The socket's file name inside [`SOCKET_DIR_NAME`].
pub const SOCKET_FILE_NAME: &str = "cmdr.sock";

/// The longest socket path both kernels take, in bytes, without the NUL: `sun_path` holds 104 bytes
/// on macOS, 108 on Linux. One number, the smaller, so a data dir works the same on either.
pub const MAX_SOCKET_PATH_BYTES: usize = 103;

/// The folder that holds the socket for a Cmdr on `data_dir`.
pub fn socket_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(SOCKET_DIR_NAME)
}

/// The socket a Cmdr on `data_dir` listens on (Unix).
pub fn socket_path(data_dir: &Path) -> PathBuf {
    socket_dir(data_dir).join(SOCKET_FILE_NAME)
}

/// Whether `path` fits in a socket address. A data dir deep enough to overflow it (a long
/// `CMDR_DATA_DIR`) gets no socket, and both sides say so rather than truncating.
pub fn fits_in_a_socket_address(path: &Path) -> bool {
    path.as_os_str().len() <= MAX_SOCKET_PATH_BYTES
}

/// The pipe a Cmdr on `data_dir` listens on (Windows). Hashed, because a pipe name can't hold a
/// path's `\`; lowercased first, since Windows paths are case-insensitive.
pub fn pipe_name(data_dir: &Path) -> String {
    let key = data_dir.to_string_lossy().to_lowercase();
    let digest = <sha2::Sha256 as sha2::Digest>::digest(key.as_bytes());
    let hex: String = digest.iter().take(16).map(|byte| format!("{byte:02x}")).collect();
    format!(r"\\.\pipe\cmdr-agent-{hex}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_socket_sits_in_its_own_folder_of_the_data_dir() {
        let dir = Path::new("/Users/test_user_1/Library/Application Support/com.veszelovszki.cmdr");
        assert_eq!(socket_path(dir), dir.join("agent-socket").join("cmdr.sock"));
        assert!(fits_in_a_socket_address(&socket_path(dir)));
    }

    #[test]
    fn a_path_past_the_kernels_limit_doesnt_fit() {
        let long = format!("/{}", "a".repeat(MAX_SOCKET_PATH_BYTES));
        assert!(!fits_in_a_socket_address(Path::new(&long)));
        let exact = format!("/{}", "a".repeat(MAX_SOCKET_PATH_BYTES - 1));
        assert!(fits_in_a_socket_address(Path::new(&exact)));
    }

    #[test]
    fn the_pipe_name_is_one_per_data_dir_whatever_the_case() {
        let a = pipe_name(Path::new(r"C:\Users\test_user_1\AppData\Roaming\com.veszelovszki.cmdr"));
        let b = pipe_name(Path::new(r"c:\users\TEST_USER_1\appdata\roaming\com.veszelovszki.cmdr"));
        let dev = pipe_name(Path::new(
            r"C:\Users\test_user_1\AppData\Roaming\com.veszelovszki.cmdr-dev",
        ));
        assert_eq!(a, b);
        assert_ne!(a, dev);
        assert!(a.starts_with(r"\\.\pipe\cmdr-agent-"));
        assert_eq!(a.len(), r"\\.\pipe\cmdr-agent-".len() + 32);
    }
}
