//! Who an agent is, as far as the OS proves it. The key is what the OS proves plus how the agent was started; the
//! label is display only; the id is a hash of the key and nothing else.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// How strongly the OS vouches for an agent. A copy of the app's level with the same tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IdentityLevel {
    /// A signed app the OS vouches for, started by the system's own app launcher.
    App,
    /// A shell, an interpreter, a terminal, a CLI, or a signed app started by another process.
    CommandLine,
    /// Unsigned, ad hoc, gone, or unreadable.
    Unknown,
}

impl IdentityLevel {
    /// The word logs, the key's encoding, and the frontend use.
    pub const fn token(self) -> &'static str {
        match self {
            IdentityLevel::App => "app",
            IdentityLevel::CommandLine => "commandLine",
            IdentityLevel::Unknown => "unknown",
        }
    }
}

/// What the OS proved about the agent's code. Two cases, because the two proofs name different things.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "by", rename_all = "camelCase")]
pub enum KeyBy {
    /// A signature chaining to the platform's root (macOS): the identifier and the signing team. Survives app
    /// updates and moves.
    #[serde(rename_all = "camelCase")]
    CodeIdentity {
        /// The code signature's identifier (a bundle id).
        identifier: String,
        /// The signing team, when the signature names one.
        team: Option<String>,
    },
    /// An executable named by its path (Windows with its signer, Linux, and any unsigned or ad hoc macOS agent).
    #[serde(rename_all = "camelCase")]
    Executable {
        /// The executable's path as the kernel reported it.
        path: String,
        /// The Authenticode (or other) signer, when there is one.
        signer: Option<String>,
    },
}

/// Which limits apply to an agent: strong and weak agents never share a pending slot or an auto-open budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum IdentityClass {
    /// `CodeIdentity` at `App` level.
    Strong,
    /// Everything else.
    Weak,
}

/// The agent's identity: the level and what the OS proved. The self-declared client name is never part of it
/// (a key built from text the client sends would let a hostile process mint a new agent per request).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AgentKey {
    /// How the agent was started and how strongly the OS vouches for it.
    pub level: IdentityLevel,
    /// What the OS proved about its code.
    pub by: KeyBy,
}

impl AgentKey {
    /// Strong is `CodeIdentity` at `App` level; every other key is weak, `Unknown` included.
    pub fn class(&self) -> IdentityClass {
        match (&self.by, self.level) {
            (KeyBy::CodeIdentity { .. }, IdentityLevel::App) => IdentityClass::Strong,
            _ => IdentityClass::Weak,
        }
    }
}

/// A stable id for a key: 16 bytes of BLAKE3 over a canonical encoding, shown as 32 hex characters. Attribution
/// needs an id before any grant exists and across restarts, with nothing stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AgentId([u8; 16]);

/// The domain tag, versioned. ❌ Never change it: every stored attribution holds ids hashed under it.
const ID_DOMAIN: &[u8] = b"cmdr.agent-id.v1\0";

impl AgentId {
    /// The id of `key`. Must not change across versions: a golden cell pins it.
    ///
    /// The encoding is: the domain tag; then the level's token, the case's word (`codeIdentity` or `executable`),
    /// and the case's fields in declaration order, each string as a four-byte little-endian length plus its bytes,
    /// each `Option` as a `0` byte or a `1` byte plus the string. Length prefixes make `("ab", "c")` and
    /// `("a", "bc")` different keys.
    pub fn of(key: &AgentKey) -> AgentId {
        fn string(hasher: &mut blake3::Hasher, text: &str) {
            let len = u32::try_from(text.len()).unwrap_or(u32::MAX);
            hasher.update(&len.to_le_bytes());
            hasher.update(text.as_bytes());
        }
        fn optional(hasher: &mut blake3::Hasher, text: &Option<String>) {
            match text {
                None => {
                    hasher.update(&[0]);
                }
                Some(text) => {
                    hasher.update(&[1]);
                    string(hasher, text);
                }
            }
        }
        let mut hasher = blake3::Hasher::new();
        hasher.update(ID_DOMAIN);
        string(&mut hasher, key.level.token());
        match &key.by {
            KeyBy::CodeIdentity { identifier, team } => {
                string(&mut hasher, "codeIdentity");
                string(&mut hasher, identifier);
                optional(&mut hasher, team);
            }
            KeyBy::Executable { path, signer } => {
                string(&mut hasher, "executable");
                string(&mut hasher, path);
                optional(&mut hasher, signer);
            }
        }
        let mut id = [0u8; 16];
        id.copy_from_slice(&hasher.finalize().as_bytes()[..16]);
        AgentId(id)
    }
}

impl fmt::Display for AgentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

/// An id that isn't 32 lowercase hex characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentIdParseError;

impl FromStr for AgentId {
    type Err = AgentIdParseError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.len() != 32 || !text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            return Err(AgentIdParseError);
        }
        let mut id = [0u8; 16];
        for (slot, pair) in id.iter_mut().zip(text.as_bytes().chunks(2)) {
            let pair = std::str::from_utf8(pair).map_err(|_| AgentIdParseError)?;
            *slot = u8::from_str_radix(pair, 16).map_err(|_| AgentIdParseError)?;
        }
        Ok(AgentId(id))
    }
}

impl Serialize for AgentId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for AgentId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse()
            .map_err(|_| serde::de::Error::custom("an agent id is 32 lowercase hex characters"))
    }
}

/// How much of a name the OS vouches for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NameSource {
    /// The signature seals it: a bundle's display name, or the signed identifier.
    Sealed,
    /// The executable's file name, which anyone can choose. Every surface marks it unverified and shows its folder.
    FileName,
}

/// What the OS says about the agent's signature, for the identity sentence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "fact", rename_all = "camelCase")]
pub enum SignerFact {
    /// No signature.
    NotSigned,
    /// Signed ad hoc: only this Mac vouches for it.
    SignedOnlyOnThisMac,
    /// Signed by this named signer.
    #[serde(rename_all = "camelCase")]
    SignedBy {
        /// The signer's name.
        signer: String,
    },
}

/// The name an agent gives itself, cleaned: control and invisible characters dropped, trimmed, at most 100 characters, never
/// empty. Display only: ❌ never part of a key, a title, or a decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ClientName(String);

/// The longest self-declared name kept, in characters.
const CLIENT_NAME_MAX_CHARS: usize = 100;

impl ClientName {
    /// The cleaned name, or `None` when nothing is left of `raw`.
    pub fn new(raw: &str) -> Option<ClientName> {
        let cleaned: String = raw.chars().filter(|c| !c.is_control() && !is_invisible(*c)).collect();
        let kept: String = cleaned.trim().chars().take(CLIENT_NAME_MAX_CHARS).collect();
        let kept = kept.trim_end().to_owned();
        (!kept.is_empty()).then_some(ClientName(kept))
    }

    /// The name as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Characters that draw nothing or reorder what's around them: a name carrying one can read as another name.
/// Zero-width and joiner marks, the direction marks and overrides, the isolates, the word joiner and invisible
/// operators, the soft hyphen, the BOM, and the line and paragraph separators.
fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{AD}' | '\u{34F}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}'
    )
}

impl TryFrom<String> for ClientName {
    type Error = &'static str;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        ClientName::new(&raw).ok_or("a client name can't be empty")
    }
}

impl From<ClientName> for String {
    fn from(name: ClientName) -> String {
        name.0
    }
}

/// Everything a surface shows about an agent. Display only: a decision reads the key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentLabel {
    /// The name to show, as strong as its source.
    pub name: String,
    /// Where `name` came from.
    pub name_source: NameSource,
    /// The executable's folder, always shown beside a file-name name.
    pub folder: Option<String>,
    /// What the OS says about the signature.
    pub signer: SignerFact,
    /// The runtime the agent runs through (`node`, `python`), a label choice.
    pub runtime: Option<String>,
    /// The process that started it.
    pub parent: Option<String>,
    /// What the client calls itself, latest seen.
    pub client_name: Option<ClientName>,
}

impl AgentLabel {
    /// Whether the OS vouches for `name`.
    pub fn name_is_proven(&self) -> bool {
        self.name_source == NameSource::Sealed
    }

    /// The plain value attribution carries for the agent `key` names, whose label this is.
    pub fn agent_ref(&self, key: &AgentKey) -> AgentRef {
        AgentRef {
            id: AgentId::of(key),
            name: self.name.clone(),
            verified: key.class() == IdentityClass::Strong,
            client_name: self.client_name.clone(),
        }
    }
}

/// Which agent did something: its id, the name as the OS proves it, and its own claim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRef {
    /// The agent's id.
    pub id: AgentId,
    /// The name as the OS proves it (the file name for an `Executable` key, shown as unverified).
    pub name: String,
    /// Whether the OS vouches for who this is: a `Strong` identity. A record of the agent outlives its key, so this
    /// travels with the name; `false` means every surface marks the name unverified.
    pub verified: bool,
    /// What the client calls itself.
    pub client_name: Option<ClientName>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(identifier: &str, team: Option<&str>, level: IdentityLevel) -> AgentKey {
        AgentKey {
            level,
            by: KeyBy::CodeIdentity {
                identifier: identifier.into(),
                team: team.map(str::to_owned),
            },
        }
    }

    fn exe(path: &str, signer: Option<&str>, level: IdentityLevel) -> AgentKey {
        AgentKey {
            level,
            by: KeyBy::Executable {
                path: path.into(),
                signer: signer.map(str::to_owned),
            },
        }
    }

    #[test]
    fn the_id_of_a_key_never_changes() {
        // Pinned: stored attributions hold these. A change here is a data migration.
        let key = code("com.example.test-agent", Some("TEAM123456"), IdentityLevel::App);
        assert_eq!(AgentId::of(&key).to_string(), "9fa4e1bb8497e6ab20cdff5caf36d22d");
    }

    #[test]
    fn the_encoding_pins_every_level_token() {
        assert_eq!(IdentityLevel::App.token(), "app");
        assert_eq!(IdentityLevel::CommandLine.token(), "commandLine");
        assert_eq!(IdentityLevel::Unknown.token(), "unknown");
        let ids: Vec<_> = [IdentityLevel::App, IdentityLevel::CommandLine, IdentityLevel::Unknown]
            .map(|level| AgentId::of(&exe("/bin/x", None, level)))
            .into();
        assert!(
            ids[0] != ids[1] && ids[1] != ids[2] && ids[0] != ids[2],
            "the level is part of the key"
        );
    }

    #[test]
    fn the_encoding_pins_field_order_and_boundaries() {
        // Length prefixes: moving a character across the boundary is a different key.
        assert_ne!(
            AgentId::of(&exe("/ab", Some("c"), IdentityLevel::Unknown)),
            AgentId::of(&exe("/a", Some("bc"), IdentityLevel::Unknown))
        );
        // `None` is not the empty string.
        assert_ne!(
            AgentId::of(&exe("/a", None, IdentityLevel::Unknown)),
            AgentId::of(&exe("/a", Some(""), IdentityLevel::Unknown))
        );
        // The case is part of it: the same text as an identifier and as a path differ.
        assert_ne!(
            AgentId::of(&code("/a", None, IdentityLevel::Unknown)),
            AgentId::of(&exe("/a", None, IdentityLevel::Unknown))
        );
        // Swapping the two code-identity fields differs.
        assert_ne!(
            AgentId::of(&code("A", Some("B"), IdentityLevel::App)),
            AgentId::of(&code("B", Some("A"), IdentityLevel::App))
        );
    }

    #[test]
    fn an_id_round_trips_through_text_and_refuses_anything_else() {
        let id = AgentId::of(&exe("/bin/x", None, IdentityLevel::Unknown));
        assert_eq!(id.to_string().parse::<AgentId>(), Ok(id));
        assert_eq!(
            serde_json::from_str::<AgentId>(&serde_json::to_string(&id).unwrap()).unwrap(),
            id
        );
        for bad in [
            "",
            "abc",
            &"A".repeat(32),
            &"g".repeat(32),
            &"a".repeat(31),
            &"a".repeat(33),
        ] {
            assert!(bad.parse::<AgentId>().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn only_a_code_identity_at_app_level_is_strong() {
        assert_eq!(code("x", None, IdentityLevel::App).class(), IdentityClass::Strong);
        assert_eq!(code("x", None, IdentityLevel::CommandLine).class(), IdentityClass::Weak);
        assert_eq!(code("x", None, IdentityLevel::Unknown).class(), IdentityClass::Weak);
        // An executable key never reaches `App` in practice, but if one did it still isn't strong.
        assert_eq!(exe("/a", None, IdentityLevel::App).class(), IdentityClass::Weak);
    }

    #[test]
    fn a_client_name_is_cleaned_and_never_empty() {
        assert_eq!(
            ClientName::new("  Claude\u{0}\n Code ").unwrap().as_str(),
            "Claude Code"
        );
        assert!(ClientName::new(" \t\u{7} ").is_none());
        // Bidi overrides and zero-width marks can't make one name read as another.
        assert_eq!(ClientName::new("Cl\u{202E}aude\u{200B}").unwrap().as_str(), "Claude");
        assert!(ClientName::new("\u{200B}\u{FEFF}").is_none());
        let long = "é".repeat(150);
        assert_eq!(ClientName::new(&long).unwrap().as_str().chars().count(), 100);
        assert!(serde_json::from_str::<ClientName>("\"\"").is_err());
        assert_eq!(
            serde_json::from_str::<ClientName>("\" a\\u0000b \"").unwrap().as_str(),
            "ab"
        );
    }

    #[test]
    fn the_client_name_is_not_part_of_the_key() {
        let key = exe("/bin/x", None, IdentityLevel::CommandLine);
        let label = |client: &str| AgentLabel {
            name: "x".into(),
            name_source: NameSource::FileName,
            folder: Some("/bin".into()),
            signer: SignerFact::NotSigned,
            runtime: None,
            parent: None,
            client_name: ClientName::new(client),
        };
        // One key, two claims: the id is the same, the label's claim differs.
        assert_ne!(label("A"), label("B"));
        assert_eq!(label("A").agent_ref(&key).id, label("B").agent_ref(&key).id);
        assert!(!label("A").name_is_proven());
    }

    /// The record that outlives the key says how far to trust its name, and never swaps in the agent's own claim.
    #[test]
    fn a_kept_reference_is_verified_only_for_a_strong_identity() {
        let label = AgentLabel {
            name: "Test Agent".into(),
            name_source: NameSource::Sealed,
            folder: None,
            signer: SignerFact::NotSigned,
            runtime: None,
            parent: None,
            client_name: ClientName::new("Finder"),
        };
        for (key, verified) in [
            (code("com.example.a", Some("TEAM123456"), IdentityLevel::App), true),
            (
                code("com.example.a", Some("TEAM123456"), IdentityLevel::CommandLine),
                false,
            ),
            (exe("/bin/x", Some("Example"), IdentityLevel::App), false),
        ] {
            let kept = label.agent_ref(&key);
            assert_eq!((kept.id, kept.verified), (AgentId::of(&key), verified), "{key:?}");
            assert_eq!(kept.name, "Test Agent");
        }
    }
}
