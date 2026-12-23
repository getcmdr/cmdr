//! A desktop entry's `[Desktop Entry]` group, as far as "which app is this" needs it: its
//! name (localized by the Desktop Entry spec's locale rules), whether it's a usable
//! application, and the MIME types it lists.

use std::path::{Path, PathBuf};

/// The largest desktop entry read. A real one is a few KB.
pub(crate) const MAX_DESKTOP_ENTRY_BYTES: u64 = 64 * 1024;

/// The locale a localized key (`Name[pt_BR]`) is matched against, in the spec's POSIX parts.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct DesktopLocale {
    lang: String,
    country: Option<String>,
    modifier: Option<String>,
}

impl DesktopLocale {
    /// No locale: every lookup reads the unlocalized key.
    pub(crate) fn none() -> Self {
        Self::default()
    }

    /// From a BCP 47 tag (`pt-BR`, `zh-Hant-TW`, `sr-Latn`), the shape Cmdr's own UI language
    /// takes. A Latin script becomes glibc's `@latin` modifier, the one desktop entries use
    /// (`Name[sr@latin]`); any other script says nothing a key spells.
    pub(crate) fn from_bcp47(tag: &str) -> Self {
        let mut parts = tag.split(['-', '_']).filter(|part| !part.is_empty());
        let Some(lang) = parts.next() else {
            return Self::none();
        };
        let mut locale = Self {
            lang: lang.to_ascii_lowercase(),
            country: None,
            modifier: None,
        };
        for part in parts {
            let alpha = part.chars().all(|c| c.is_ascii_alphabetic());
            if part.len() == 4 && alpha {
                if part.eq_ignore_ascii_case("latn") {
                    locale.modifier = Some("latin".to_string());
                }
            } else if (part.len() == 2 && alpha) || (part.len() == 3 && part.chars().all(|c| c.is_ascii_digit())) {
                locale.country.get_or_insert_with(|| part.to_ascii_uppercase());
            }
        }
        locale
    }

    /// The localized key suffixes to try, most specific first (Desktop Entry spec,
    /// "Localized values for keys"): `lang_COUNTRY@MODIFIER`, `lang_COUNTRY`, `lang@MODIFIER`,
    /// `lang`. A part the locale lacks is never matched in a key.
    fn candidates(&self) -> Vec<String> {
        if self.lang.is_empty() {
            return Vec::new();
        }
        let lang = &self.lang;
        let mut out = Vec::new();
        if let (Some(country), Some(modifier)) = (&self.country, &self.modifier) {
            out.push(format!("{lang}_{country}@{modifier}"));
        }
        if let Some(country) = &self.country {
            out.push(format!("{lang}_{country}"));
        }
        if let Some(modifier) = &self.modifier {
            out.push(format!("{lang}@{modifier}"));
        }
        out.push(lang.clone());
        out
    }
}

/// What a desktop entry's main group says.
#[derive(Debug, Default)]
pub(crate) struct DesktopEntry {
    /// `(locale, value)` for each `Name[locale]=`, plus `("", value)` for `Name=`.
    names: Vec<(String, String)>,
    kind: Option<String>,
    hidden: bool,
    try_exec: Option<String>,
    exec: Option<String>,
    icon: Option<String>,
    working_dir: Option<String>,
    in_terminal: bool,
    mime_types: Vec<String>,
}

impl DesktopEntry {
    /// The `[Desktop Entry]` group of `text`. Other groups (`[Desktop Action new]`) are skipped,
    /// and a key's first value wins.
    pub(crate) fn parse(text: &str) -> Self {
        let mut entry = Self::default();
        let mut in_entry = false;
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                in_entry = line == "[Desktop Entry]";
                continue;
            }
            if !in_entry || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let (key, value) = (key.trim(), value.trim());
            if let Some(locale) = key.strip_prefix("Name") {
                let locale = match locale.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
                    Some(locale) => locale,
                    None if locale.is_empty() => "",
                    None => continue,
                };
                if !entry.names.iter().any(|(seen, _)| seen == locale) {
                    entry.names.push((locale.to_string(), unescape(value)));
                }
                continue;
            }
            match key {
                "Type" if entry.kind.is_none() => entry.kind = Some(value.to_string()),
                "Hidden" => entry.hidden |= value == "true",
                "TryExec" if entry.try_exec.is_none() => entry.try_exec = Some(unescape(value)),
                "Exec" if entry.exec.is_none() => entry.exec = Some(value.to_string()),
                "Icon" if entry.icon.is_none() => entry.icon = Some(unescape(value)),
                "Path" if entry.working_dir.is_none() => entry.working_dir = Some(unescape(value)),
                "Terminal" => entry.in_terminal |= value == "true",
                "MimeType" if entry.mime_types.is_empty() => {
                    entry.mime_types = value
                        .split(';')
                        .map(str::trim)
                        .filter(|t| !t.is_empty())
                        .map(str::to_string)
                        .collect();
                }
                _ => {}
            }
        }
        entry
    }

    /// The entry's `Name`, in `locale` when it carries a matching `Name[…]`. `None`: no name, or
    /// an empty one.
    pub(crate) fn name(&self, locale: &DesktopLocale) -> Option<&str> {
        let value = |wanted: &str| {
            self.names
                .iter()
                .find(|(key, value)| key == wanted && !value.is_empty())
                .map(|(_, value)| value.as_str())
        };
        locale
            .candidates()
            .iter()
            .find_map(|candidate| value(candidate))
            .or_else(|| value(""))
    }

    /// The `Exec` line with its string escapes read, for `exec_line.rs`. `None` when the entry has
    /// none (D-Bus activated), or when it runs in a terminal, which only the desktop can pick.
    pub(super) fn exec_line(&self) -> Option<String> {
        self.exec.as_deref().filter(|_| !self.in_terminal).map(unescape)
    }

    pub(super) fn icon(&self) -> Option<&str> {
        self.icon.as_deref().filter(|icon| !icon.is_empty())
    }

    /// The folder the entry asks to start in.
    pub(super) fn working_dir(&self) -> Option<PathBuf> {
        self.working_dir
            .as_deref()
            // allowed-native-text: a desktop entry spells its own folder in the OS's form
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
    }

    /// Whether the entry lists `mime_type` in `MimeType=`.
    pub(crate) fn lists(&self, mime_type: &str) -> bool {
        self.mime_types.iter().any(|listed| listed == mime_type)
    }

    /// An app that can run here: `Type=Application`, not `Hidden`, and its `TryExec` and `Exec`
    /// programs found (on `path` when not absolute), as GIO and `xdg-mime` both require. An entry
    /// with no `Exec` (D-Bus activated) has no program to look for.
    pub(crate) fn runs(&self, path: &[PathBuf]) -> bool {
        if self.kind.as_deref() != Some("Application") || self.hidden {
            return false;
        }
        let try_exec_found = self
            .try_exec
            .as_deref()
            .is_none_or(|program| find_program(program, path));
        let exec_found = self
            .exec
            .as_deref()
            .and_then(exec_program)
            .is_none_or(|program| find_program(&program, path));
        try_exec_found && exec_found
    }
}

/// The unlocalized `Name=` of a desktop entry's `[Desktop Entry]` group.
pub(crate) fn desktop_entry_name(text: &str) -> Option<String> {
    DesktopEntry::parse(text)
        .name(&DesktopLocale::none())
        .map(str::to_string)
}

/// A desktop entry's text, read capped. `None`: missing, unreadable, too big, or not UTF-8.
pub(crate) fn read_desktop_entry(path: &Path) -> Option<String> {
    super::read_capped(path, MAX_DESKTOP_ENTRY_BYTES)
}

/// The string escapes the spec defines (`\s`, `\n`, `\t`, `\r`, `\\`); anything else stays as
/// written.
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// The program an `Exec=` line runs: its first word, a double-quoted one unquoted.
fn exec_program(exec: &str) -> Option<String> {
    let exec = exec.trim_start();
    if let Some(quoted) = exec.strip_prefix('"') {
        let mut program = String::new();
        let mut chars = quoted.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => return (!program.is_empty()).then_some(program),
                '\\' => program.push(chars.next()?),
                _ => program.push(c),
            }
        }
        return None;
    }
    exec.split_whitespace().next().map(str::to_string)
}

/// Whether `program` names a runnable file: as given when absolute, else in a `path` folder.
fn find_program(program: &str, path: &[PathBuf]) -> bool {
    let program = Path::new(program);
    if program.is_absolute() {
        return is_executable(program);
    }
    if program.components().count() != 1 {
        return false;
    }
    path.iter().any(|folder| is_executable(&folder.join(program)))
}

fn is_executable(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(windows)]
    {
        metadata.is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_desktop_entry_is_named_by_its_unlocalized_name_in_its_own_group() {
        let entry = "[Desktop Action new]\nName=New window\n\n[Desktop Entry]\nName[de]=Feuerfuchs\nName=Firefox\n";
        assert_eq!(desktop_entry_name(entry), Some("Firefox".to_string()));
        assert_eq!(desktop_entry_name("[Desktop Entry]\nExec=x\n"), None);
    }

    #[test]
    fn the_name_follows_the_locale_from_most_to_least_specific() {
        let entry = DesktopEntry::parse(
            "[Desktop Entry]\nName=Text Editor\nName[pt]=Editor de texto\nName[pt_BR]=Editor de Texto\nName[sr@latin]=Uređivač teksta\nName[sr]=Уређивач текста\n",
        );
        let name = |tag: &str| entry.name(&DesktopLocale::from_bcp47(tag)).map(str::to_string);
        assert_eq!(name("pt-BR").as_deref(), Some("Editor de Texto"));
        assert_eq!(name("pt-PT").as_deref(), Some("Editor de texto"));
        assert_eq!(name("pt").as_deref(), Some("Editor de texto"));
        assert_eq!(name("sr-Latn").as_deref(), Some("Uređivač teksta"));
        assert_eq!(name("sr").as_deref(), Some("Уређивач текста"));
        assert_eq!(name("hu").as_deref(), Some("Text Editor"));
        assert_eq!(entry.name(&DesktopLocale::none()), Some("Text Editor"));
    }

    #[test]
    fn a_key_with_a_part_the_locale_lacks_never_matches() {
        // `sr_RS` must not answer a plain `sr` reader: the spec matches only parts the locale has.
        let entry = DesktopEntry::parse("[Desktop Entry]\nName=Files\nName[sr_RS]=Датотеке\n");
        assert_eq!(entry.name(&DesktopLocale::from_bcp47("sr")), Some("Files"));
    }

    #[test]
    fn string_escapes_are_read() {
        let entry = DesktopEntry::parse("[Desktop Entry]\nName=A\\sB\\\\C\n");
        assert_eq!(entry.name(&DesktopLocale::none()), Some("A B\\C"));
    }

    #[test]
    fn the_exec_program_is_the_first_word_unquoted() {
        assert_eq!(exec_program("gedit %U").as_deref(), Some("gedit"));
        assert_eq!(
            exec_program("\"/opt/My App/run\" %f").as_deref(),
            Some("/opt/My App/run")
        );
        assert_eq!(exec_program("  "), None);
    }

    #[test]
    fn a_hidden_or_non_application_entry_never_runs() {
        let path = [PathBuf::from("/bin"), PathBuf::from("/usr/bin")];
        assert!(DesktopEntry::parse("[Desktop Entry]\nType=Application\nExec=sh\n").runs(&path));
        assert!(!DesktopEntry::parse("[Desktop Entry]\nType=Application\nExec=sh\nHidden=true\n").runs(&path));
        assert!(!DesktopEntry::parse("[Desktop Entry]\nType=Link\nExec=sh\n").runs(&path));
        assert!(
            !DesktopEntry::parse("[Desktop Entry]\nType=Application\nExec=cmdr-test-no-such-program-1\n").runs(&path)
        );
        assert!(
            !DesktopEntry::parse("[Desktop Entry]\nType=Application\nExec=sh\nTryExec=cmdr-test-no-such-program-1\n")
                .runs(&path)
        );
    }
}
