//! A desktop entry's `Exec` line as a command: its words (Desktop Entry spec, "The Exec key"),
//! with the field codes filled in for the files it opens. No shell reads it, so a file name with
//! a quote or a space goes over as it is.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use super::desktop_entry::{DesktopEntry, DesktopLocale};

/// The most bytes of file names one start of an app is handed. Linux takes about 2 MB of
/// arguments and environment together, so this leaves room for both; a selection past it starts
/// the app again with the rest.
const MAX_FILE_BYTES: usize = 1024 * 1024;

/// The app a file opens with, and how to start it.
#[cfg_attr(
    feature = "playwright-e2e",
    allow(dead_code, reason = "the E2E build finds the command and starts nothing")
)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AppCommand {
    /// The desktop-file id, `.desktop` included.
    pub(crate) id: String,
    /// The folder the entry asks to start in.
    pub(crate) working_dir: Option<PathBuf>,
    words: Vec<Vec<Piece>>,
}

/// Part of one word of an `Exec` line.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Piece {
    Text(String),
    /// `%f`: one file.
    File,
    /// `%u`: one file, as a URL.
    Url,
    /// `%F`: every file, each a word of its own.
    Files,
    /// `%U`: every file as a URL, each a word of its own.
    Urls,
}

#[cfg_attr(
    feature = "playwright-e2e",
    allow(dead_code, reason = "the E2E build finds the command and starts nothing")
)]
impl AppCommand {
    /// From the entry at `entry_path`, whose id is `id`. `None`: no `Exec` line to run here, or one
    /// the spec forbids.
    pub(super) fn from_entry(id: &str, entry: &DesktopEntry, entry_path: &Path) -> Option<Self> {
        let mut words = Vec::new();
        for Word { text: word, quoted } in split_words(&entry.exec_line()?)? {
            if word == "%i" {
                if let Some(icon) = entry.icon() {
                    words.push(vec![Piece::Text("--icon".into())]);
                    words.push(vec![Piece::Text(icon.into())]);
                }
                continue;
            }
            let pieces = pieces(&word, entry, entry_path)?;
            // The spec leaves a file code inside a quoted argument undefined, and the usual reason for
            // one is `sh -c "player %f"`, where a file's name would be read as shell code.
            if quoted && pieces.len() > 1 && pieces.iter().any(|piece| !matches!(piece, Piece::Text(_))) {
                return None;
            }
            // A word that held only a retired code goes with it.
            if !pieces.is_empty() || word.is_empty() {
                words.push(pieces);
            }
        }
        // The program itself never comes from a file.
        if !matches!(words.first()?.as_slice(), [Piece::Text(_)]) {
            return None;
        }
        // GIO's reading of a line with no code for its files: the file goes last, one per start.
        if words.iter().flatten().all(|piece| matches!(piece, Piece::Text(_))) {
            words.push(vec![Piece::File]);
        }
        Some(Self {
            id: id.to_string(),
            working_dir: entry.working_dir(),
            words,
        })
    }

    /// Whether one start opens several files (`%F`, `%U`). Without it the spec has the app started
    /// once per file.
    pub(crate) fn takes_several(&self) -> bool {
        self.words
            .iter()
            .flatten()
            .any(|piece| matches!(piece, Piece::Files | Piece::Urls))
    }

    /// The commands (program first) that open `files`, in order.
    pub(crate) fn for_files(&self, files: &[PathBuf]) -> Vec<Vec<OsString>> {
        self.for_files_within(files, MAX_FILE_BYTES)
    }

    fn for_files_within(&self, files: &[PathBuf], max_bytes: usize) -> Vec<Vec<OsString>> {
        if !self.takes_several() {
            return files
                .iter()
                .map(|file| self.filled(std::slice::from_ref(file)))
                .collect();
        }
        // A URL spells every byte outside ASCII with three, so its own length counts.
        let as_urls = self.words.iter().flatten().any(|piece| *piece == Piece::Urls);
        let mut commands = Vec::new();
        let (mut start, mut bytes) = (0, 0);
        for (at, file) in files.iter().enumerate() {
            let len = if as_urls {
                url(file).len()
            } else {
                file.as_os_str().len()
            };
            if at > start && bytes + len > max_bytes {
                commands.push(self.filled(&files[start..at]));
                (start, bytes) = (at, 0);
            }
            bytes += len;
        }
        if start < files.len() {
            commands.push(self.filled(&files[start..]));
        }
        commands
    }

    fn filled(&self, files: &[PathBuf]) -> Vec<OsString> {
        let mut out = Vec::new();
        for word in &self.words {
            match word.as_slice() {
                [Piece::Files] => out.extend(files.iter().map(|file| file.clone().into_os_string())),
                [Piece::Urls] => out.extend(files.iter().map(|file| url(file))),
                pieces => {
                    let mut filled = OsString::new();
                    for piece in pieces {
                        match piece {
                            Piece::Text(text) => filled.push(text),
                            Piece::File => filled.push(files.first().map_or(OsStr::new(""), |f| f.as_os_str())),
                            Piece::Url => filled.push(files.first().map(|f| url(f)).unwrap_or_default()),
                            // `pieces` refuses these inside a longer word.
                            Piece::Files | Piece::Urls => {}
                        }
                    }
                    out.push(filled);
                }
            }
        }
        out
    }
}

/// The file as a `file://` URL. Every file here is absolute, so the path itself is only a fallback.
fn url(file: &Path) -> OsString {
    url::Url::from_file_path(file).map_or_else(|()| file.as_os_str().to_owned(), |url| String::from(url).into())
}

/// One word's text and field codes. `None` for a code the spec doesn't have, or a `%F` or `%U`
/// that isn't a word of its own.
fn pieces(word: &str, entry: &DesktopEntry, entry_path: &Path) -> Option<Vec<Piece>> {
    match word {
        "%F" => return Some(vec![Piece::Files]),
        "%U" => return Some(vec![Piece::Urls]),
        _ => {}
    }
    let mut pieces = Vec::new();
    let mut text = String::new();
    let mut chars = word.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            text.push(c);
            continue;
        }
        let file = match chars.next()? {
            '%' => {
                text.push('%');
                continue;
            }
            'c' => {
                text.push_str(entry.name(&DesktopLocale::none()).unwrap_or_default());
                continue;
            }
            'k' => {
                text.push_str(&entry_path.to_string_lossy());
                continue;
            }
            // Retired codes: the spec has them removed.
            'd' | 'D' | 'n' | 'N' | 'v' | 'm' => continue,
            'f' => Piece::File,
            'u' => Piece::Url,
            _ => return None,
        };
        if !text.is_empty() {
            pieces.push(Piece::Text(std::mem::take(&mut text)));
        }
        pieces.push(file);
    }
    if !text.is_empty() {
        pieces.push(Piece::Text(text));
    }
    Some(pieces)
}

/// One word of an `Exec` line, its quotes read.
#[derive(Default)]
struct Word {
    text: String,
    /// Any part of it stood in double quotes.
    quoted: bool,
}

/// The line's words: split at spaces outside double quotes, where a backslash keeps the next
/// character as it is. `None` for a quote that never closes, or an empty line.
fn split_words(line: &str) -> Option<Vec<Word>> {
    let mut words = Vec::new();
    let mut word: Option<Word> = None;
    let mut quoted = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                word.get_or_insert_default().quoted = true;
            }
            '\\' if quoted => word.get_or_insert_default().text.push(chars.next()?),
            c if c.is_whitespace() && !quoted => words.extend(word.take()),
            c => word.get_or_insert_default().text.push(c),
        }
    }
    words.extend(word);
    (!quoted && !words.is_empty()).then_some(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(lines: &str) -> Option<AppCommand> {
        let entry = DesktopEntry::parse(&format!("[Desktop Entry]\nType=Application\nName=My App\n{lines}\n"));
        AppCommand::from_entry("app.desktop", &entry, Path::new("/apps/app.desktop"))
    }

    fn commands(exec: &str, files: &[&str]) -> Vec<Vec<String>> {
        // allowed-native-text: made-up native names, as the command gets them
        let files: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
        command(&format!("Exec={exec}"))
            .expect("a line the spec allows")
            .for_files(&files)
            .into_iter()
            .map(|words| words.into_iter().map(|w| w.into_string().expect("utf-8")).collect())
            .collect()
    }

    #[test]
    fn an_app_that_takes_several_files_starts_once_with_all_of_them() {
        assert_eq!(
            commands("player --open %F", &["/a/1 one.mkv", "/a/2\"two.mkv"]),
            vec![vec!["player", "--open", "/a/1 one.mkv", "/a/2\"two.mkv"]]
        );
    }

    #[test]
    fn an_app_that_takes_urls_gets_file_urls() {
        assert_eq!(
            commands("player %U", &["/a/1 é.mkv", "/a/2.mkv"]),
            vec![vec!["player", "file:///a/1%20%C3%A9.mkv", "file:///a/2.mkv"]]
        );
    }

    #[test]
    fn an_app_that_takes_one_file_starts_once_per_file() {
        let each = |exec| commands(exec, &["/a/1", "/a/2"]);
        assert_eq!(each("view %f"), vec![vec!["view", "/a/1"], vec!["view", "/a/2"]]);
        assert_eq!(
            each("view --file=%u"),
            vec![vec!["view", "--file=file:///a/1"], vec!["view", "--file=file:///a/2"]]
        );
        assert_eq!(each("view"), vec![vec!["view", "/a/1"], vec!["view", "/a/2"]]);
    }

    #[test]
    fn quotes_escapes_and_the_other_codes_are_read() {
        assert_eq!(
            commands(r#""/opt/My App/run" "a \\"b\\" \\$c" 100%% %c %k %m %F"#, &["/a/1"]),
            vec![vec![
                "/opt/My App/run",
                "a \"b\" $c",
                "100%",
                "My App",
                "/apps/app.desktop",
                "/a/1"
            ]]
        );
        // Flatpak's own marks around the files are plain words.
        assert_eq!(
            commands("flatpak run --file-forwarding org.x @@u %U @@", &["/a/1"]),
            vec![vec![
                "flatpak",
                "run",
                "--file-forwarding",
                "org.x",
                "@@u",
                "file:///a/1",
                "@@"
            ]]
        );
    }

    #[test]
    fn an_icon_code_becomes_two_words_or_none() {
        let words = |lines| command(lines).expect("runs").for_files(&[PathBuf::from("/a")]);
        assert_eq!(
            words("Exec=app %i %f\nIcon=my-icon"),
            vec![["app", "--icon", "my-icon", "/a"]]
        );
        assert_eq!(words("Exec=app %i %f"), vec![["app", "/a"]]);
    }

    #[test]
    fn an_entry_that_names_a_folder_starts_there() {
        let folder = |lines| command(lines).expect("runs").working_dir;
        assert_eq!(folder("Exec=app %F\nPath=/opt/app"), Some(PathBuf::from("/opt/app")));
        assert_eq!(folder("Exec=app %F\nPath=relative"), None);
        assert_eq!(folder("Exec=app %F"), None);
    }

    #[test]
    fn a_line_nothing_here_can_run_has_no_command() {
        assert_eq!(command("Exec=vim %F\nTerminal=true"), None);
        assert_eq!(command("DBusActivatable=true"), None);
        for broken in ["app \"never closed", "app --files=%F", "app %z", "app %", "%f"] {
            assert_eq!(command(&format!("Exec={broken}")), None, "{broken}");
        }
    }

    /// A file's name in there would be shell code: `$(…).mkv` would run.
    #[test]
    fn a_file_code_inside_a_quoted_argument_has_no_command() {
        for line in [
            r#"sh -c "player %f""#,
            r#"sh -c "player --url=%u""#,
            r#"app --file="%f""#,
        ] {
            assert_eq!(command(&format!("Exec={line}")), None, "{line}");
        }
        assert_eq!(commands(r#"app "%f""#, &["/a b"]), vec![vec!["app", "/a b"]]);
    }

    #[test]
    fn a_file_name_that_looks_like_an_option_a_code_or_shell_stays_a_name() {
        let names = [
            "/a/-rf",
            "/a/--help",
            "/a/%F %u.mkv",
            "/a/$(x) `y`;z.mkv",
            "/a/new\nline",
        ];
        let mut expected = vec!["player"];
        expected.extend(names);
        assert_eq!(commands("player %F", &names), vec![expected]);
    }

    #[test]
    fn urls_count_at_the_length_they_go_over_with() {
        let files = [PathBuf::from("/é"), PathBuf::from("/é")];
        let command = command("Exec=app %U").expect("runs");
        // `file:///%C3%A9` is 14 bytes, `/é` three.
        assert_eq!(command.for_files_within(&files, 27).len(), 2);
        assert_eq!(command.for_files_within(&files, 28).len(), 1);
    }

    #[test]
    fn more_names_than_a_command_holds_start_the_app_again_with_the_rest() {
        let files: Vec<PathBuf> = vec![PathBuf::from("/aaa"), PathBuf::from("/bbb"), PathBuf::from("/ccc")];
        let command = command("Exec=app %F").expect("runs");
        assert_eq!(
            command.for_files_within(&files, 8),
            vec![vec!["app", "/aaa", "/bbb"], vec!["app", "/ccc"]]
        );
        // One name past the limit on its own still goes over.
        assert_eq!(command.for_files_within(&files[..1], 1), vec![vec!["app", "/aaa"]]);
    }
}
