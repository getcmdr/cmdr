//! The one parser for a `cmdr://settings[/<decoration>…][/<settingId>]` link.
//!
//! The scheme is registered with the OS, so any web page can fire one: whatever arrives is
//! hostile until it has passed here, and all a passing link can do is SHOW Settings.
//! `DETAILS.md` § "The link".

use tauri::Url;

use super::OpenSettingsLink;

/// The URL scheme Cmdr registers. ❗ Not `cmdr-cli`, which stays unregistered (`cli/DETAILS.md`
/// § "The transport"): the two never share a parser or a power.
pub(crate) const SCHEME: &str = "cmdr";

/// The only thing the scheme can show. A link naming anything else is refused, so the scheme
/// can't quietly grow a second power.
const SETTINGS_HOST: &str = "settings";

/// The longest link accepted, in bytes: room for generous decoration, and a bound on input nobody
/// legitimate sends.
pub(crate) const MAX_LINK_BYTES: usize = 2_048;

/// The longest setting ID accepted, in bytes (its alphabet is ASCII, so also in characters).
/// ❗ The website's `/go/settings/` page (`apps/website`) has the same limit: change both together.
const MAX_SETTING_ID_BYTES: usize = 128;

/// Why a link was refused. ❗ Carries nothing from the link: refusals are logged, and a web page
/// chose the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LinkRefusal {
    /// Over [`MAX_LINK_BYTES`].
    TooLong,
    /// Doesn't parse as a URL.
    NotAUrl,
    /// Another scheme than [`SCHEME`].
    WrongScheme,
    /// No host, or one that isn't [`SETTINGS_HOST`].
    WrongHost,
    /// A user name, a password, or a port, none of which a settings link has.
    UnexpectedAuthority,
    /// The last path segment holds something outside `[A-Za-z0-9._-]`.
    BadSettingId,
    /// The last path segment is over [`MAX_SETTING_ID_BYTES`].
    SettingIdTooLong,
}

/// Parse a settings link's raw text.
///
/// The last non-empty path segment is the setting ID, and it alone decides where the link goes.
/// The segments before it are decoration for human eyes: ❌ never checked, never reported, since a
/// stale one must work exactly the same. A query or a fragment is ignored. Whether the ID names a
/// setting is the frontend's question: it owns the registry.
pub(crate) fn parse_settings_link(raw: &str) -> Result<OpenSettingsLink, LinkRefusal> {
    if raw.len() > MAX_LINK_BYTES {
        return Err(LinkRefusal::TooLong);
    }
    let url = Url::parse(raw).map_err(|_| LinkRefusal::NotAUrl)?;
    if url.scheme() != SCHEME {
        return Err(LinkRefusal::WrongScheme);
    }
    if url.host_str() != Some(SETTINGS_HOST) {
        return Err(LinkRefusal::WrongHost);
    }
    if !url.username().is_empty() || url.password().is_some() || url.port().is_some() {
        return Err(LinkRefusal::UnexpectedAuthority);
    }
    let setting_id = url
        .path()
        .rsplit('/')
        .find(|segment| !segment.is_empty())
        .map(validate_setting_id)
        .transpose()?;
    Ok(OpenSettingsLink { setting_id })
}

fn validate_setting_id(segment: &str) -> Result<String, LinkRefusal> {
    if segment.len() > MAX_SETTING_ID_BYTES {
        return Err(LinkRefusal::SettingIdTooLong);
    }
    let allowed = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-');
    if !segment.bytes().all(allowed) {
        return Err(LinkRefusal::BadSettingId);
    }
    Ok(segment.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id_of(raw: &str) -> Option<String> {
        parse_settings_link(raw)
            .unwrap_or_else(|refusal| panic!("{raw} was refused: {refusal:?}"))
            .setting_id
    }

    #[test]
    fn the_last_segment_is_the_setting_and_decoration_never_matters() {
        for link in [
            "cmdr://settings/indexing.askForEachDrive",
            "cmdr://settings/indexing/drive-indexing/indexing.askForEachDrive",
            "cmdr://settings/a-page/that-never-existed/indexing.askForEachDrive",
            "cmdr://settings/%F0%9F%90%99/<b>/a%20b/indexing.askForEachDrive",
            "cmdr://settings//indexing.askForEachDrive",
        ] {
            assert_eq!(id_of(link).as_deref(), Some("indexing.askForEachDrive"), "{link}");
        }
    }

    #[test]
    fn a_trailing_slash_a_query_and_a_fragment_are_ignored() {
        for link in [
            "cmdr://settings/indexing.askForEachDrive/",
            "cmdr://settings/indexing.askForEachDrive?value=false&utm_source=x",
            "cmdr://settings/indexing.askForEachDrive#frag/ment",
            "cmdr://settings/indexing.askForEachDrive/?next=/other.setting",
        ] {
            assert_eq!(id_of(link).as_deref(), Some("indexing.askForEachDrive"), "{link}");
        }
    }

    #[test]
    fn no_setting_means_settings_itself() {
        for link in [
            "cmdr://settings",
            "cmdr://settings/",
            "cmdr://settings?a=b",
            "cmdr://settings#x",
        ] {
            assert_eq!(id_of(link), None, "{link}");
        }
    }

    #[test]
    fn anything_but_a_settings_link_is_refused() {
        for (link, refusal) in [
            ("not a url", LinkRefusal::NotAUrl),
            ("", LinkRefusal::NotAUrl),
            ("cmdr-cli://open?path=%2Ftmp", LinkRefusal::WrongScheme),
            ("cmdr-cli://settings/a.b", LinkRefusal::WrongScheme),
            ("https://settings/a.b", LinkRefusal::WrongScheme),
            ("file:///settings/a.b", LinkRefusal::WrongScheme),
            ("cmdr://open?path=%2Ftmp", LinkRefusal::WrongHost),
            ("cmdr://settings.example.com/a.b", LinkRefusal::WrongHost),
            ("cmdr:///settings/a.b", LinkRefusal::WrongHost),
            ("cmdr:settings/a.b", LinkRefusal::WrongHost),
            ("cmdr://user@settings/a.b", LinkRefusal::UnexpectedAuthority),
            ("cmdr://user:pw@settings/a.b", LinkRefusal::UnexpectedAuthority),
            ("cmdr://:pw@settings/a.b", LinkRefusal::UnexpectedAuthority),
            ("cmdr://settings:80/a.b", LinkRefusal::UnexpectedAuthority),
        ] {
            assert_eq!(parse_settings_link(link), Err(refusal), "{link}");
        }
    }

    #[test]
    fn a_setting_id_outside_its_alphabet_is_refused() {
        for id in ["a%2Fb", "a%00b", "a%2Eb", "a b", "a:b", "é", "a\\b", "a'b", "<script>"] {
            let link = format!("cmdr://settings/indexing/{id}");
            assert_eq!(parse_settings_link(&link), Err(LinkRefusal::BadSettingId), "{link}");
        }
    }

    #[test]
    fn lengths_are_capped() {
        // Spelled out, not read from the constant: the website's `/go/settings/` page caps at 128 too.
        let longest = "a".repeat(128);
        assert_eq!(id_of(&format!("cmdr://settings/{longest}")), Some(longest.clone()));
        assert_eq!(
            parse_settings_link(&format!("cmdr://settings/{longest}a")),
            Err(LinkRefusal::SettingIdTooLong)
        );
        let padding = "d/".repeat(MAX_LINK_BYTES / 2);
        assert_eq!(
            parse_settings_link(&format!("cmdr://settings/{padding}a.b")),
            Err(LinkRefusal::TooLong)
        );
    }
}
