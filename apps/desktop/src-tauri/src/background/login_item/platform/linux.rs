//! Linux: an XDG autostart entry. Every desktop that follows the Desktop Application Autostart
//! spec (GNOME, KDE, Xfce, …) starts it at login. Run from an AppImage, the entry names the
//! AppImage (`$APPIMAGE`), not the mount it unpacks to, which moves every launch.

use std::path::PathBuf;

use crate::background::login_item::LoginItemState;

const ENTRY_NAME: &str = "com.veszelovszki.cmdr.desktop";

fn entry_path() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|dir| !dir.is_empty())
        // allowed-native-text: `XDG_CONFIG_HOME` is a native path the OS handed over.
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".config")))?;
    Some(config.join("autostart").join(ENTRY_NAME))
}

fn program() -> Option<String> {
    std::env::var("APPIMAGE")
        .ok()
        .filter(|path| !path.is_empty())
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .map(|exe| exe.to_string_lossy().into_owned())
        })
}

pub(crate) fn state() -> LoginItemState {
    match (entry_path(), program()) {
        (Some(path), Some(_)) if path.is_file() => LoginItemState::On,
        (Some(_), Some(_)) => LoginItemState::Off,
        _ => LoginItemState::Unavailable,
    }
}

pub(crate) fn set_enabled(enabled: bool) -> Result<(), String> {
    let path = entry_path().ok_or("no config folder to put an autostart entry in")?;
    if !enabled {
        return match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        };
    }
    let program = program().ok_or("couldn't tell where Cmdr's program is")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, super::command_line::desktop_entry(&program)).map_err(|e| e.to_string())
}
