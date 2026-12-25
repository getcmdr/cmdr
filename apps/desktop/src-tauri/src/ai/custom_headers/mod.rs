//! Custom HTTP headers for a cloud AI provider, so an enterprise gateway that wants more than
//! `Authorization: Bearer <key>` works (Azure API Management's `Ocp-Apim-Subscription-Key`,
//! Cloudflare AI Gateway's `cf-aig-authorization`, Portkey's and LiteLLM's routing headers).
//!
//! - [`CustomHeaders`] is the validated set: built only through [`validate`] or a store read, so
//!   every value that reaches a request already parsed as an HTTP header. Its `Debug` prints
//!   names only, and each value is marked sensitive, so reqwest's own `Debug` hides it too.
//! - `store.rs` keeps the whole list in the OS secret store (`ai.customHeaders.<providerId>`),
//!   like the API key, and owns the IPC commands. A value never crosses IPC back to a webview.
//!
//! Every request a cloud provider makes carries them: see `ai/DETAILS.md` § Custom headers.

pub mod store;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use store::{SaveCustomHeadersOutcome, read_for_backend};
pub(crate) use store::{has_authorization, read_credentials_for_backend};

use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderName, HeaderValue};

/// A provider's custom headers, validated. Cheap to clone (a small map).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct CustomHeaders {
    map: HeaderMap,
    /// Each name as the user typed it, in their order. `HeaderName` lowercases, and the settings
    /// list should show `Ocp-Apim-Subscription-Key` back the way it was entered.
    names: Vec<String>,
}

/// Names only: a value is a credential.
impl std::fmt::Debug for CustomHeaders {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(&self.names).finish()
    }
}

impl CustomHeaders {
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// The map a reqwest client sends as its default headers. reqwest fills a default header only
    /// when the request didn't set that name itself, so a provider adapter's own auth header wins.
    pub fn header_map(&self) -> &HeaderMap {
        &self.map
    }

    /// The custom `Authorization` value, for a gateway that takes a non-Bearer scheme. Only ever
    /// set while no API key is (`CloudCredentials::new` drops it otherwise).
    pub fn authorization(&self) -> Option<&HeaderValue> {
        self.map.get(AUTHORIZATION)
    }

    /// Each header as the user typed its name, in their order, with its value.
    pub(crate) fn entries(&self) -> impl Iterator<Item = (&str, &HeaderValue)> {
        self.names.iter().filter_map(|name| {
            let value = self.map.get(name.as_str())?;
            Some((name.as_str(), value))
        })
    }

    /// Every value as text, for scrubbing a reflected error body before it reaches the UI or a log.
    pub(crate) fn values(&self) -> impl Iterator<Item = &str> {
        self.map.values().filter_map(|value| value.to_str().ok())
    }

    pub(crate) fn without_authorization(mut self) -> Self {
        self.map.remove(AUTHORIZATION);
        self.names
            .retain(|name| !name.eq_ignore_ascii_case(AUTHORIZATION.as_str()));
        self
    }
}

/// One row as the settings UI sends it. `value: None` keeps the value already stored under the
/// same name (case-insensitive): the UI never gets a stored value back, so an untouched row has
/// nothing to resend.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CustomHeaderInput {
    pub name: String,
    pub value: Option<String>,
}

/// Why a row can't be saved, for the UI to word inline under that row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum CustomHeaderProblem {
    /// A value with no name.
    MissingName,
    /// Not an HTTP header name (RFC 9110 `token`): a space, a colon, a non-ASCII letter.
    InvalidName,
    /// A name with no value (and none stored to keep).
    MissingValue,
    /// A line break, a NUL, or another character a header value can't hold.
    InvalidValue,
    /// A header Cmdr's HTTP stack owns (`Host`, `Content-Length`, `Proxy-*`, …): setting it would
    /// break the request.
    Reserved,
    /// The same name as an earlier row, ignoring case.
    Duplicate,
    /// `Authorization` while an API key is set: both would claim the same header. Clear the key,
    /// or remove this row.
    AuthorizationWithApiKey,
}

/// A refused row: its index in the list the UI sent, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CustomHeaderIssue {
    pub row: u32,
    pub problem: CustomHeaderProblem,
}

/// Headers Cmdr's HTTP stack sets or depends on. A custom one would break framing, the body's
/// type, or the connection, so they're refused by name, in any case. `Proxy-*` is a prefix.
const RESERVED: &[&str] = &[
    "host",
    "content-length",
    "content-type",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "upgrade",
    "te",
    "trailer",
    "expect",
    "accept-encoding",
];

fn is_reserved(name: &HeaderName) -> bool {
    // `HeaderName` is always lowercase.
    let name = name.as_str();
    RESERVED.contains(&name) || name.starts_with("proxy-")
}

/// Validates what the UI sent into the set to store, or every refused row. `stored` supplies the
/// value of a row the user didn't retype (`value: None`). `api_key_set` refuses `Authorization`,
/// so a key and a custom `Authorization` never compete. A row with no name and no value is a
/// blank the user hasn't filled yet, and is skipped.
pub fn validate(
    rows: &[CustomHeaderInput],
    stored: &CustomHeaders,
    api_key_set: bool,
) -> Result<CustomHeaders, Vec<CustomHeaderIssue>> {
    let mut map = HeaderMap::new();
    let mut names = Vec::new();
    let mut issues = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let row_index = u32::try_from(index).unwrap_or(u32::MAX);
        match validate_row(row, stored, api_key_set, &map) {
            Ok(Some((name, value))) => {
                map.insert(name, value);
                names.push(row.name.trim().to_string());
            }
            Ok(None) => {}
            Err(problem) => issues.push(CustomHeaderIssue {
                row: row_index,
                problem,
            }),
        }
    }
    if issues.is_empty() {
        Ok(CustomHeaders { map, names })
    } else {
        Err(issues)
    }
}

fn validate_row(
    row: &CustomHeaderInput,
    stored: &CustomHeaders,
    api_key_set: bool,
    accepted: &HeaderMap,
) -> Result<Option<(HeaderName, HeaderValue)>, CustomHeaderProblem> {
    let name = row.name.trim();
    let typed_value = row.value.as_deref().map(str::trim);
    if name.is_empty() {
        return match typed_value {
            None | Some("") => Ok(None),
            Some(_) => Err(CustomHeaderProblem::MissingName),
        };
    }
    let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| CustomHeaderProblem::InvalidName)?;
    if is_reserved(&name) {
        return Err(CustomHeaderProblem::Reserved);
    }
    if accepted.contains_key(&name) {
        return Err(CustomHeaderProblem::Duplicate);
    }
    if name == AUTHORIZATION && api_key_set {
        return Err(CustomHeaderProblem::AuthorizationWithApiKey);
    }
    let value = match typed_value {
        Some("") => return Err(CustomHeaderProblem::MissingValue),
        Some(text) => sensitive(HeaderValue::from_str(text).map_err(|_| CustomHeaderProblem::InvalidValue)?),
        None => stored
            .map
            .get(&name)
            .cloned()
            .ok_or(CustomHeaderProblem::MissingValue)?,
    };
    Ok(Some((name, value)))
}

/// Marks a value sensitive, so reqwest's and `http`'s `Debug` print `Sensitive` in its place.
fn sensitive(mut value: HeaderValue) -> HeaderValue {
    value.set_sensitive(true);
    value
}

/// Everything a cloud request authenticates with: the API key (maybe empty) and the custom
/// headers (maybe none). One value, so no request path can carry one and forget the other.
#[derive(Clone, Default)]
pub struct CloudCredentials {
    api_key: String,
    headers: CustomHeaders,
}

/// The key is never printed, and the headers print names only.
impl std::fmt::Debug for CloudCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CloudCredentials")
            .field("api_key_set", &!self.api_key.is_empty())
            .field("headers", &self.headers)
            .finish()
    }
}

impl CloudCredentials {
    /// The backstop behind the save-time refusal: if a key and a custom `Authorization` ever
    /// arrive together (a hand-edited secret store), the key wins and the custom one is dropped,
    /// so no request goes out with two.
    pub fn new(api_key: String, headers: CustomHeaders) -> Self {
        let headers = if !api_key.is_empty() && headers.authorization().is_some() {
            log::warn!("AI credentials: an API key and a custom Authorization header are both set; using the key");
            headers.without_authorization()
        } else {
            headers
        };
        Self { api_key, headers }
    }

    /// A key and no custom headers: the shape every provider but a gateway has.
    #[cfg(test)]
    pub fn key_only(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            headers: CustomHeaders::default(),
        }
    }

    pub fn api_key(&self) -> &str {
        &self.api_key
    }

    pub fn headers(&self) -> &CustomHeaders {
        &self.headers
    }

    /// Whether any secret rides the request. Gates plaintext `http://` to a non-loopback host
    /// (`connection_check::validate_ai_base_url`).
    pub fn carries_secret(&self) -> bool {
        !self.api_key.is_empty() || !self.headers.is_empty()
    }

    /// Whether a redirect may leave the endpoint's origin. reqwest strips only its own list of
    /// auth headers on a cross-host hop, so a custom secret header would ride it; with any custom
    /// header set, only same-origin hops are followed.
    pub fn allows_cross_origin_redirects(&self) -> bool {
        self.headers.is_empty()
    }

    /// `text` with the key and every header value taken out, for an error body a misbehaving
    /// proxy might have reflected the request's headers into.
    pub(crate) fn scrub(&self, text: &str) -> String {
        let mut out = text.to_string();
        for secret in std::iter::once(self.api_key.as_str()).chain(self.headers.values()) {
            if !secret.is_empty() {
                out = out.replace(secret, "<redacted>");
            }
        }
        out
    }

    /// For a test that builds a gateway's credentials without the secret store.
    #[cfg(test)]
    pub fn for_tests(api_key: &str, headers: &[(&str, &str)]) -> Self {
        let rows: Vec<CustomHeaderInput> = headers
            .iter()
            .map(|(name, value)| CustomHeaderInput {
                name: (*name).into(),
                value: Some((*value).into()),
            })
            .collect();
        let headers = validate(&rows, &CustomHeaders::default(), false).expect("test headers are valid");
        Self::new(api_key.into(), headers)
    }
}
