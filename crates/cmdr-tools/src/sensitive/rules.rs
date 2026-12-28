//! The protected locations, for every OS's home folder at once.
//!
//! Every rule runs on every OS: a Mac browsing a NAS backup of a Windows profile must refuse
//! `AppData/Local/Google/Chrome` just as Windows does. What differs per OS is only where the
//! host keeps its own per-user dirs when it moved them, which `super::platform` answers.
//!
//! Where each location comes from, with its evidence: `crates/cmdr-tools/DETAILS.md` § The protected locations.

use super::Protected;
use Dir::{Anywhere, Home, MacCaches, MacSupport, WinLocal, WinRoaming, XdgCache, XdgConfig, XdgData};
use Protected::{BrowserData, Credentials, MessageStore};

/// The per-user dir a rule sits in. Each has the spellings it takes inside a home folder, and
/// the host may add the absolute place it moved its own to (`$XDG_CONFIG_HOME`, `%APPDATA%`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dir {
    /// No parent: the rule's own parts are the anchor, at any depth.
    Anywhere,
    /// Directly in a home folder (`Users/<name>` on macOS and Windows, `home/<name>` on
    /// Linux), at any depth so a backup of one counts: for names a project's own folders
    /// carry too (`library/calendars`, `snap/slack`).
    Home,
    /// macOS `~/Library/Application Support`.
    MacSupport,
    /// macOS `~/Library/Caches`.
    MacCaches,
    /// `~/.config`, or `$XDG_CONFIG_HOME`.
    XdgConfig,
    /// `~/.local/share`, or `$XDG_DATA_HOME`.
    XdgData,
    /// `~/.cache`, or `$XDG_CACHE_HOME`.
    XdgCache,
    /// Windows `AppData\Roaming` (`%APPDATA%`).
    WinRoaming,
    /// Windows `AppData\Local` (`%LOCALAPPDATA%`).
    WinLocal,
}

impl Dir {
    /// Folded component runs that name this dir inside a home folder. The second Windows
    /// spelling is the hidden compatibility junction every profile carries, which opens the
    /// same folder (`Application Data` → `AppData\Roaming`).
    fn spellings(self) -> &'static [&'static [&'static str]] {
        match self {
            Anywhere => &[&[]],
            Home => &[&["users", ANY], &["home", ANY]],
            MacSupport => &[&["library", "application support"]],
            MacCaches => &[&["library", "caches"]],
            XdgConfig => &[&[".config"]],
            XdgData => &[&[".local", "share"]],
            XdgCache => &[&[".cache"]],
            WinRoaming => &[&["appdata", "roaming"], &["application data"]],
            WinLocal => &[&["appdata", "local"], &["local settings", "application data"]],
        }
    }
}

/// A spelling part that matches any one component: a home folder's user name.
const ANY: &str = "*";

/// A run of folded path components, under any of `dirs`, that protects whatever sits at or
/// under it.
struct Rule<R = Protected> {
    dirs: &'static [Dir],
    parts: &'static [&'static str],
    /// The last part also matches a longer name that continues with a separator: `chrome`
    /// covers `Chrome Beta`, `google-chrome` covers `google-chrome-unstable`.
    family: bool,
    reason: R,
}

const fn rule<R>(dirs: &'static [Dir], parts: &'static [&'static str], reason: R) -> Rule<R> {
    Rule {
        dirs,
        parts,
        family: false,
        reason,
    }
}

const fn family<R>(dirs: &'static [Dir], parts: &'static [&'static str], reason: R) -> Rule<R> {
    Rule {
        dirs,
        parts,
        family: true,
        reason,
    }
}

/// Folded, matched anywhere in the path, so a NAS backup of a home folder counts.
///
/// ❌ Never a bare `notes`, `edge`, `arc`, `brave`, `chrome`, `safari`, `opera`, `mozilla`, or
/// `firefox` under [`Anywhere`]: at any depth, case-folded, those would refuse
/// `~/Documents/notes/*`. Apps stay anchored under a [`Dir`] or a parent only they use, and a
/// run a project's own folders can carry too (`library/calendars`, `snap/slack`) sits under
/// [`Home`].
const RULES: &[Rule] = &[
    // Keys and tool credentials. The dot folders sit in the home folder on every OS.
    rule(&[Anywhere], &[".ssh"], Credentials),
    rule(&[Anywhere], &[".gnupg"], Credentials),
    rule(&[WinRoaming], &["gnupg"], Credentials),
    rule(&[Anywhere], &[".password-store"], Credentials),
    rule(&[Anywhere], &[".aws"], Credentials),
    rule(&[Anywhere], &[".azure"], Credentials),
    rule(&[Anywhere], &[".kube"], Credentials),
    rule(&[XdgConfig, WinRoaming], &["gcloud"], Credentials),
    rule(&[XdgConfig], &["gh"], Credentials),
    rule(&[WinRoaming], &["github cli"], Credentials),
    rule(&[XdgConfig], &["hcloud"], Credentials),
    rule(&[Anywhere], &[".docker", "config.json"], Credentials),
    // Podman, Buildah, and Skopeo registry logins: `$XDG_RUNTIME_DIR` on Linux, `.config` elsewhere.
    rule(&[Anywhere], &["containers", "auth.json"], Credentials),
    // `git credential-store`'s second home, beside `~/.git-credentials`.
    rule(&[XdgConfig], &["git", "credentials"], Credentials),
    // Tokens in remote URLs.
    rule(&[Anywhere], &[".git", "config"], Credentials),
    rule(&[Anywhere], &[".cargo", "credentials.toml"], Credentials),
    rule(&[Anywhere], &[".cargo", "credentials"], Credentials),
    rule(&[Anywhere], &[".claude", ".credentials.json"], Credentials),
    rule(&[Anywhere], &["sops", "age", "keys.txt"], Credentials),
    // The OS credential stores.
    rule(&[Anywhere], &["library", "keychains"], Credentials),
    rule(&[XdgData], &["keyrings"], Credentials),
    rule(&[XdgData], &["kwalletd"], Credentials),
    rule(&[WinRoaming, WinLocal], &["microsoft", "credentials"], Credentials),
    rule(&[WinRoaming, WinLocal], &["microsoft", "vault"], Credentials),
    rule(&[WinRoaming], &["microsoft", "protect"], Credentials),
    rule(&[WinRoaming], &["microsoft", "crypto"], Credentials),
    // What an organization's profiles set, license keys included. The whole folder: beside each app's own
    // file, macOS merges a user's into one that names no app.
    rule(&[Anywhere], &["library", "managed preferences"], Credentials),
    // Password managers.
    family(&[MacSupport, XdgConfig, WinRoaming], &["bitwarden"], Credentials),
    rule(
        &[Anywhere],
        &["library", "containers", "com.bitwarden.desktop"],
        Credentials,
    ),
    family(
        &[WinLocal],
        &["packages", "8bitsolutionsllc.bitwardendesktop"],
        Credentials,
    ),
    rule(&[Anywhere], &["snap", "bitwarden"], Credentials),
    rule(&[Anywhere], &[".var", "app", "com.bitwarden.desktop"], Credentials),
    rule(
        &[Anywhere],
        &["library", "group containers", "2bua8c4s2c.com.1password"],
        Credentials,
    ),
    rule(
        &[Anywhere],
        &["library", "group containers", "2bua8c4s2c.com.agilebits"],
        Credentials,
    ),
    // 1Password 7's helper keeps its vault in a plain container.
    family(
        &[Anywhere],
        &["library", "containers", "2bua8c4s2c.com.agilebits"],
        Credentials,
    ),
    rule(&[XdgConfig, WinLocal], &["1password"], Credentials),
    rule(
        &[Anywhere],
        &[".var", "app", "com.onepassword.onepassword"],
        Credentials,
    ),
    // Mail, messages, and notes (chat apps and macOS personal data follow the mail clients).
    rule(&[Anywhere], &["library", "mail"], MessageStore),
    rule(&[Anywhere], &["library", "messages"], MessageStore),
    family(&[Anywhere], &["library", "containers", "com.apple.mail"], MessageStore),
    family(
        &[Anywhere],
        &["library", "containers", "com.apple.mobilesms"],
        MessageStore,
    ),
    family(&[Anywhere], &["library", "containers", "com.apple.notes"], MessageStore),
    family(
        &[Anywhere],
        &["library", "group containers", "group.com.apple.notes"],
        MessageStore,
    ),
    rule(&[Anywhere], &["library", "thunderbird"], MessageStore),
    rule(&[Anywhere], &[".thunderbird"], MessageStore),
    rule(
        &[MacCaches, XdgConfig, XdgCache, WinRoaming, WinLocal],
        &["thunderbird"],
        MessageStore,
    ),
    rule(&[Anywhere], &["snap", "thunderbird"], MessageStore),
    rule(&[Anywhere], &[".var", "app", "org.mozilla.thunderbird"], MessageStore),
    rule(
        &[Anywhere],
        &["library", "group containers", "ubf8t346g9.office", "outlook"],
        MessageStore,
    ),
    rule(&[WinLocal, WinRoaming], &["microsoft", "outlook"], MessageStore),
    rule(&[WinLocal], &["microsoft", "olk"], MessageStore),
    family(
        &[WinLocal],
        &["packages", "microsoft.windowscommunicationsapps"],
        MessageStore,
    ),
    rule(&[Anywhere], &["documents", "outlook files"], MessageStore),
    rule(&[XdgData, XdgConfig, XdgCache], &["evolution"], MessageStore),
    rule(&[Anywhere], &[".var", "app", "org.gnome.evolution"], MessageStore),
    family(&[XdgData, XdgConfig, XdgCache], &["geary"], MessageStore),
    rule(&[Anywhere], &[".var", "app", "org.gnome.geary"], MessageStore),
    family(&[XdgData], &["local-mail"], MessageStore),
    family(&[XdgData], &[".local-mail"], MessageStore),
    rule(&[XdgData], &["akonadi"], MessageStore),
    rule(&[Anywhere], &[".claws-mail"], MessageStore),
    // macOS Contacts, Calendar, and Reminders: personal data that rides with the message category.
    rule(&[MacSupport], &["addressbook"], MessageStore),
    rule(&[Home], &["library", "calendars"], MessageStore),
    rule(&[Home], &["library", "reminders"], MessageStore),
    family(
        &[Anywhere],
        &["library", "containers", "com.apple.addressbook"],
        MessageStore,
    ),
    family(&[Anywhere], &["library", "containers", "com.apple.ical"], MessageStore),
    family(
        &[Anywhere],
        &["library", "containers", "com.apple.reminders"],
        MessageStore,
    ),
    rule(
        &[Anywhere],
        &["library", "group containers", "group.com.apple.contacts"],
        MessageStore,
    ),
    rule(
        &[Anywhere],
        &["library", "group containers", "group.com.apple.calendar"],
        MessageStore,
    ),
    rule(
        &[Anywhere],
        &["library", "group containers", "group.com.apple.reminders"],
        MessageStore,
    ),
    // Chat apps: their databases are often encrypted, but the key sits beside them, and
    // attachments and caches sit in the clear.
    family(&[MacSupport, XdgConfig, WinRoaming], &["signal"], MessageStore),
    rule(&[Home], &["snap", "signal-desktop"], MessageStore),
    rule(&[Anywhere], &[".var", "app", "org.signal.signal"], MessageStore),
    rule(&[MacSupport, WinRoaming, WinLocal], &["whatsapp"], MessageStore),
    family(
        &[Anywhere],
        &["library", "group containers", "group.net.whatsapp"],
        MessageStore,
    ),
    family(
        &[Anywhere],
        &["library", "containers", "net.whatsapp.whatsapp"],
        MessageStore,
    ),
    family(&[WinLocal], &["packages", "5319275a.whatsappdesktop"], MessageStore),
    rule(&[MacSupport, WinRoaming], &["telegram desktop"], MessageStore),
    rule(&[XdgData], &["telegramdesktop"], MessageStore),
    rule(&[Home], &[".telegramdesktop"], MessageStore),
    rule(&[Home], &["snap", "telegram-desktop"], MessageStore),
    rule(&[Anywhere], &[".var", "app", "org.telegram.desktop"], MessageStore),
    family(
        &[Anywhere],
        &["library", "group containers", "6n38vws5bx.ru.keepcoder.telegram"],
        MessageStore,
    ),
    family(
        &[WinLocal],
        &["packages", "telegrammessengerllp.telegramdesktop"],
        MessageStore,
    ),
    rule(&[MacSupport, XdgConfig, WinRoaming], &["slack"], MessageStore),
    rule(
        &[Anywhere],
        &["library", "containers", "com.tinyspeck.slackmacgap"],
        MessageStore,
    ),
    rule(&[Home], &["snap", "slack"], MessageStore),
    rule(&[Anywhere], &[".var", "app", "com.slack.slack"], MessageStore),
    family(&[WinLocal], &["packages", "91750d7e.slack"], MessageStore),
    rule(&[MacSupport, XdgConfig, WinRoaming], &["discord"], MessageStore),
    rule(&[MacSupport, XdgConfig, WinRoaming], &["discordptb"], MessageStore),
    rule(&[MacSupport, XdgConfig, WinRoaming], &["discordcanary"], MessageStore),
    rule(&[Home], &["snap", "discord"], MessageStore),
    rule(&[Anywhere], &[".var", "app", "com.discordapp.discord"], MessageStore),
    family(&[MacSupport, XdgConfig, WinRoaming], &["element"], MessageStore),
    rule(&[Anywhere], &[".var", "app", "im.riot.riot"], MessageStore),
    rule(&[MacSupport, WinRoaming], &["microsoft", "teams"], MessageStore),
    rule(&[XdgConfig], &["microsoft", "microsoft teams"], MessageStore),
    family(
        &[Anywhere],
        &["library", "containers", "com.microsoft.teams"],
        MessageStore,
    ),
    family(
        &[Anywhere],
        &["library", "containers", "com.microsoft.teams2"],
        MessageStore,
    ),
    family(
        &[Anywhere],
        &["library", "group containers", "ubf8t346g9.com.microsoft.teams"],
        MessageStore,
    ),
    family(&[WinLocal], &["packages", "msteams"], MessageStore),
    // Browsers: Safari and the system cookie store.
    rule(&[Anywhere], &["library", "cookies"], BrowserData),
    rule(&[Anywhere], &["library", "safari"], BrowserData),
    family(&[Anywhere], &["library", "containers", "com.apple.safari"], BrowserData),
    rule(
        &[Anywhere],
        &["library", "containers", "com.apple.safaritechnologypreview"],
        BrowserData,
    ),
    family(&[MacCaches], &["com.apple.safari"], BrowserData),
    // Browsers: Firefox. `.mozilla` is the Linux home of releases before 147, `mozilla` under
    // the XDG dirs the one after.
    rule(&[Anywhere], &[".mozilla"], BrowserData),
    rule(&[XdgConfig, XdgCache, WinRoaming, WinLocal], &["mozilla"], BrowserData),
    rule(&[MacSupport, MacCaches], &["firefox"], BrowserData),
    family(&[WinLocal], &["packages", "mozilla.firefox"], BrowserData),
    rule(&[Anywhere], &["snap", "firefox"], BrowserData),
    rule(&[Anywhere], &[".var", "app", "org.mozilla.firefox"], BrowserData),
    // Browsers: Firefox's forks, each in its own folder with Firefox's layout inside.
    rule(&[Anywhere], &[".zen"], BrowserData),
    rule(
        &[MacSupport, MacCaches, XdgConfig, WinRoaming, WinLocal],
        &["zen"],
        BrowserData,
    ),
    rule(&[Anywhere], &[".var", "app", "app.zen_browser.zen"], BrowserData),
    rule(&[Anywhere], &[".librewolf"], BrowserData),
    rule(
        &[MacSupport, MacCaches, XdgConfig, WinRoaming, WinLocal],
        &["librewolf"],
        BrowserData,
    ),
    rule(
        &[Anywhere],
        &[".var", "app", "io.gitlab.librewolf-community"],
        BrowserData,
    ),
    // Browsers: the Chromium family.
    family(&[MacSupport, MacCaches, WinLocal], &["google", "chrome"], BrowserData),
    family(&[XdgConfig, XdgCache], &["google-chrome"], BrowserData),
    rule(&[Anywhere], &[".var", "app", "com.google.chrome"], BrowserData),
    rule(&[Anywhere], &[".var", "app", "com.google.chromedev"], BrowserData),
    rule(
        &[MacSupport, MacCaches, XdgConfig, XdgCache, WinLocal],
        &["chromium"],
        BrowserData,
    ),
    rule(&[Anywhere], &["snap", "chromium"], BrowserData),
    rule(&[Anywhere], &[".var", "app", "org.chromium.chromium"], BrowserData),
    rule(
        &[MacSupport, MacCaches, XdgConfig, XdgCache, WinLocal],
        &["bravesoftware"],
        BrowserData,
    ),
    rule(&[Anywhere], &["snap", "brave"], BrowserData),
    rule(&[Anywhere], &[".var", "app", "com.brave.browser"], BrowserData),
    family(&[MacSupport, MacCaches], &["microsoft edge"], BrowserData),
    family(&[XdgConfig, XdgCache], &["microsoft-edge"], BrowserData),
    family(&[WinLocal], &["microsoft", "edge"], BrowserData),
    rule(&[Anywhere], &[".var", "app", "com.microsoft.edge"], BrowserData),
    family(
        &[MacSupport, MacCaches, XdgConfig, XdgCache, WinLocal],
        &["vivaldi"],
        BrowserData,
    ),
    rule(&[Anywhere], &[".var", "app", "com.vivaldi.vivaldi"], BrowserData),
    family(&[MacSupport, MacCaches], &["com.operasoftware.opera"], BrowserData),
    rule(&[MacSupport, MacCaches], &["com.operasoftware.operagx"], BrowserData),
    family(&[XdgConfig, XdgCache], &["opera"], BrowserData),
    rule(&[WinRoaming, WinLocal], &["opera software"], BrowserData),
    rule(&[Anywhere], &[".var", "app", "com.opera.opera"], BrowserData),
    rule(&[MacSupport, MacCaches], &["arc"], BrowserData),
    family(&[WinLocal], &["packages", "thebrowsercompany.arc"], BrowserData),
];

/// Other apps' containers: their databases and private files, which no file task needs and macOS
/// guards as app data. Never grantable, and ❌ not in [`RULES`]: a person can still confirm an Ask Cmdr
/// write there. Anchored in a home folder, since a project can hold a `library/containers` of its own.
const APP_CONTAINERS: &[Rule<()>] = &[
    rule(&[Home], &["library", "containers"], ()),
    rule(&[Home], &["library", "group containers"], ()),
];

/// Whether `parts` is an app's container, or sits in one.
pub(super) fn app_container(parts: &[String]) -> bool {
    APP_CONTAINERS.iter().any(|rule| rule.covers(parts, &[]))
}

/// Where a program starts by itself, or a repository runs one: a write here plants code that runs
/// later, as the person, outside Cmdr. Refused as a WRITE target for every agent (a read of these
/// is fine, so they aren't in [`RULES`]). The rule's reason is the table's own, so it's `()`.
/// Folded and matched like [`RULES`], so a backup of a home folder counts too.
const AUTOSTART: &[Rule<()>] = &[
    // macOS launchd: per-user, per-machine, and daemons (`~/Library`, `/Library`, any depth).
    rule(&[Anywhere], &["library", "launchagents"], ()),
    rule(&[Anywhere], &["library", "launchdaemons"], ()),
    // macOS Login Items (the old plist, and the background-task database).
    rule(
        &[Anywhere],
        &["library", "preferences", "com.apple.loginitems.plist"],
        (),
    ),
    rule(
        &[Anywhere],
        &[
            "library",
            "application support",
            "com.apple.backgroundtaskmanagementagent",
        ],
        (),
    ),
    // Linux desktop autostart and systemd user units (`$XDG_CONFIG_HOME` too).
    rule(&[XdgConfig], &["autostart"], ()),
    rule(&[XdgConfig], &["systemd", "user"], ()),
    // The shells' startup files, which run on every new terminal.
    rule(&[Home], &[".zshrc"], ()),
    rule(&[Home], &[".zshenv"], ()),
    rule(&[Home], &[".zprofile"], ()),
    rule(&[Home], &[".zlogin"], ()),
    rule(&[Home], &[".bashrc"], ()),
    rule(&[Home], &[".bash_profile"], ()),
    rule(&[Home], &[".bash_login"], ()),
    rule(&[Home], &[".profile"], ()),
    rule(&[XdgConfig], &["fish", "config.fish"], ()),
    rule(&[XdgConfig], &["fish", "conf.d"], ()),
    rule(&[XdgConfig], &["environment.d"], ()),
    rule(&[Home], &[".bash_logout"], ()),
    rule(&[Home], &[".zlogout"], ()),
    rule(&[Home], &[".xprofile"], ()),
    // Windows Startup folders: the person's, and everyone's.
    rule(
        &[WinRoaming],
        &["microsoft", "windows", "start menu", "programs", "startup"],
        (),
    ),
    rule(
        &[Anywhere],
        &[
            "programdata",
            "microsoft",
            "windows",
            "start menu",
            "programs",
            "startup",
        ],
        (),
    ),
];

/// A repository's hooks: they run on the person's own git commands, and so do Husky's, which
/// `husky` points `core.hooksPath` at. Autostart ground like [`AUTOSTART`], except that they run
/// only inside the repo that holds them, so hooks a fresh repo brings along merge into nothing
/// (`Grounds::repo_hooks`). (Direnv's `.envrc` isn't here: direnv runs one only after a person's
/// `direnv allow` of that exact content, so a changed one waits.)
const REPO_HOOKS: &[Rule<()>] = &[
    rule(&[Anywhere], &[".git", "hooks"], ()),
    rule(&[Anywhere], &[".husky"], ()),
];

/// Whether a path of these folded components is an autostart place ([`AUTOSTART`]) or a
/// repository's hooks ([`REPO_HOOKS`]).
pub(super) fn autostart(parts: &[String], moved: &[Moved]) -> bool {
    os_autostart(parts, moved) || repo_hooks(parts, moved)
}

/// Whether a path of these folded components is a place the OS starts a program from by path.
pub(super) fn os_autostart(parts: &[String], moved: &[Moved]) -> bool {
    AUTOSTART.iter().any(|rule| rule.covers(parts, moved))
}

/// Whether a path of these folded components is a repository's hooks.
pub(super) fn repo_hooks(parts: &[String], moved: &[Moved]) -> bool {
    REPO_HOOKS.iter().any(|rule| rule.covers(parts, moved))
}

/// Folded, matched against the last component only: a `.env` FOLDER is a Python venv.
const CREDENTIAL_FILE_NAMES: &[&str] = &[
    ".netrc",
    "_netrc",
    ".npmrc",
    ".pypirc",
    ".git-credentials",
    ".pgpass",
    "pgpass.conf",
    ".vault-token",
    "rclone.conf",
    ".s3cfg",
    "credentials.tfrc.json",
    // Every value Group Policy set on a PC, license keys included, in one file.
    "registry.pol",
];

/// What may follow a family rule's last part in a longer name of the same family.
const FAMILY_SEPARATORS: [char; 4] = [' ', '-', '.', '_'];

/// A per-user dir the host keeps somewhere else, as folded components.
pub(super) type Moved = (Dir, Vec<String>);

impl<R> Rule<R> {
    fn last_matches(&self, name: &str, part: &str) -> bool {
        match name.strip_prefix(part) {
            Some("") => true,
            Some(rest) => self.family && rest.starts_with(FAMILY_SEPARATORS),
            None => false,
        }
    }

    /// Whether `tail` starts with this rule's parts.
    fn starts(&self, tail: &[String]) -> bool {
        let Some((last, lead)) = self.parts.split_last() else {
            return false;
        };
        tail.len() >= self.parts.len()
            && tail.iter().zip(lead).all(|(have, want)| have == want)
            && self.last_matches(&tail[lead.len()], last)
    }

    fn covers(&self, parts: &[String], moved: &[Moved]) -> bool {
        self.dirs.iter().any(|dir| {
            let spelled = dir.spellings().iter().any(|spelling| {
                (0..parts.len()).any(|at| {
                    let tail = &parts[at..];
                    tail.len() > spelling.len()
                        && tail
                            .iter()
                            .zip(*spelling)
                            .all(|(have, want)| *want == ANY || have == want)
                        && self.starts(&tail[spelling.len()..])
                })
            });
            spelled
                || moved.iter().any(|(moved_dir, root)| {
                    moved_dir == dir && !root.is_empty() && parts.starts_with(root) && self.starts(&parts[root.len()..])
                })
        })
    }
}

impl<R> Rule<R> {
    /// Whether a path of these folded components could have protected ground UNDER it: some
    /// non-empty tail of the path (a rule's spelling can start at any depth) is a proper
    /// prefix of the rule's anchor, so extending it by the missing parts lands on the rule. A
    /// path that already is the rule's own place isn't "above" it; that's `covers`.
    fn lies_above(&self, parts: &[String], moved: &[Moved]) -> bool {
        let above = |anchor: &[&str]| {
            (0..parts.len()).any(|at| {
                let tail = &parts[at..];
                tail.len() < anchor.len() && tail.iter().zip(anchor).all(|(have, want)| *want == ANY || have == want)
            })
        };
        self.dirs.iter().any(|dir| {
            dir.spellings().iter().any(|spelling| {
                let anchor: Vec<&str> = spelling.iter().chain(self.parts).copied().collect();
                above(&anchor)
            }) || moved.iter().any(|(moved_dir, root)| {
                moved_dir == dir && !root.is_empty() && {
                    let anchor: Vec<&str> = root
                        .iter()
                        .map(String::as_str)
                        .chain(self.parts.iter().copied())
                        .collect();
                    // The moved dir is absolute: the path starts it, ❌ not at any depth.
                    parts.len() < anchor.len() && parts.iter().zip(&anchor).all(|(have, want)| have == want)
                }
            })
        })
    }
}

/// Which protected ground could sit UNDER a path of these folded components: moving or trashing
/// the path takes it along, and a folder landing there merges into it. `None` for a path no
/// rule's anchor passes through. Cmdr's own data dir is the caller's (it has no rule).
pub(super) fn protected_under(parts: &[String], moved: &[Moved]) -> Option<Protected> {
    RULES
        .iter()
        .find(|rule| rule.lies_above(parts, moved))
        .map(|rule| rule.reason)
}

/// Whether autostart ground could sit under the path ([`AUTOSTART`]).
pub(super) fn autostart_under(parts: &[String], moved: &[Moved]) -> bool {
    AUTOSTART
        .iter()
        .chain(REPO_HOOKS)
        .any(|rule| rule.lies_above(parts, moved))
}

/// Which rule protects a path of these folded components, if any. `moved` is where the host
/// keeps the per-user dirs it relocated.
pub(super) fn protecting(parts: &[String], moved: &[Moved]) -> Option<Protected> {
    if let Some(rule) = RULES.iter().find(|rule| rule.covers(parts, moved)) {
        return Some(rule.reason);
    }
    let name = parts.last()?;
    (name.starts_with(".env") || CREDENTIAL_FILE_NAMES.contains(&name.as_str())).then_some(Credentials)
}
