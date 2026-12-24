//! Takes the addresses and secrets out of what a person typed about a server, before it's stored.
//!
//! A reason for turning a server suggestion down becomes a lesson that rides every later prompt,
//! to whichever AI service is picked by then (`memory/CLAUDE.md`). A server's address and password
//! have no business there, and a person explaining why a server is wrong is likely to name either.
//!
//! ⚠️ **It leans toward taking out too much.** A lesson missing a word still teaches; a password in
//! one can't be called back. So a sentence that mentions a password goes whole (no word order says
//! where the password is in every language), and anything shaped like a host name goes, a dotted
//! file name included. What it can't see is a plain word used as a password with nothing around it
//! saying so.
//!
//! Not `crate::redact`: that one turns paths and names into tokens for logs, where identity is the
//! leak. Here the person's words are the lesson, so everything but these two kinds stays readable.

use std::net::{IpAddr, SocketAddr};

/// What stands where an address was. English, for the model: no UI shows a stored reason.
const ADDRESS_LEFT_OUT: &str = "[address left out]";
/// What stands where a sentence about a password was, or something shaped like one.
const SECRET_LEFT_OUT: &str = "[password left out]";

/// What names a secret, in the languages Cmdr speaks. Matched anywhere in a word, since German,
/// Dutch, and Swedish build compounds on it and others inflect it.
const SECRET_WORDS: &[&str] = &[
    "passwor",
    "passphrase",
    "passcode",
    "kennwor",
    "contraseñ",
    "contrasen",
    "mot de passe",
    "mots de passe",
    "lösenord",
    "wachtwoord",
    "jelsz",
    "парол",
    "mật khẩu",
    "密码",
    "密碼",
    "口令",
    "api key",
    "access key",
    "secret key",
    "private key",
];
/// The same, matched only where a word begins: inside one they turn up by accident.
const SECRET_WORD_STARTS: &[&str] = &["hesl", "senha"];
/// The same, as whole words.
const SECRET_WHOLE_WORDS: &[&str] = &["pw", "pwd", "psw", "mdp", "clave", "pin"];

/// `text` with every address and secret replaced by a marker saying so.
///
/// `known` is what the server's own card holds as its address (host, URL, bucket), which can be a
/// single plain word no shape would give away.
pub fn without_addresses_or_secrets(text: &str, known: &[String]) -> String {
    let known: Vec<String> = known
        .iter()
        .map(|value| value.trim().to_lowercase())
        .filter(|value| !value.is_empty())
        .collect();
    sentences(text)
        .into_iter()
        .map(|sentence| {
            if names_a_secret(sentence) {
                let spacing = &sentence[sentence.trim_end().len()..];
                format!("{SECRET_LEFT_OUT}{spacing}")
            } else {
                without_private_words(sentence, &known)
            }
        })
        .collect()
}

/// Split after each sentence end, spacing kept with the sentence before it. A question mark
/// doesn't split: "The password? swordfish" is one thought.
fn sentences(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let ends = match c {
            '。' | '！' | '；' => true,
            '.' | '!' | ';' => chars.peek().is_none_or(|(_, next)| next.is_whitespace()),
            _ => false,
        };
        if !ends {
            continue;
        }
        let mut end = at + c.len_utf8();
        while let Some((space_at, space)) = chars.next_if(|(_, next)| next.is_whitespace()) {
            end = space_at + space.len_utf8();
        }
        found.push(&text[start..end]);
        start = end;
    }
    if start < text.len() {
        found.push(&text[start..]);
    }
    found
}

fn names_a_secret(sentence: &str) -> bool {
    let lower = sentence.to_lowercase();
    // allowed-error-string-match: finds a password in what a person typed, no error or state
    SECRET_WORDS.iter().any(|word| lower.contains(word))
        || lower.split(|c: char| !c.is_alphanumeric()).any(|word| {
            SECRET_WHOLE_WORDS.contains(&word) || SECRET_WORD_STARTS.iter().any(|start| word.starts_with(start))
        })
        // "pass" is an ordinary verb, so it counts only where it labels something.
        // allowed-error-string-match: finds a password in what a person typed, no error or state
        || ["pass:", "pass=", "pass :", "pass ="].iter().any(|label| lower.contains(label))
}

/// Replace each word that is an address or looks like a password, spacing and the punctuation
/// around it kept.
fn without_private_words(sentence: &str, known: &[String]) -> String {
    let mut out = String::with_capacity(sentence.len());
    let mut rest = sentence;
    while let Some(first) = rest.chars().next() {
        let in_word = !breaks_words(first);
        let end = rest.find(|c: char| breaks_words(c) == in_word).unwrap_or(rest.len());
        let (run, after) = rest.split_at(end);
        if in_word {
            push_word(&mut out, run, known);
        } else {
            out.push_str(run);
        }
        rest = after;
    }
    out
}

/// Whitespace, and the scripts written without it: an address in Chinese text starts and ends
/// against an ideograph.
fn breaks_words(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{3000}'..='\u{303f}' | '\u{3400}'..='\u{9fff}' | '\u{ff00}'..='\u{ffef}')
}

fn push_word(out: &mut String, word: &str, known: &[String]) {
    // `[` and `]` stay in for IPv6, and `\` and `/` for a share's leading slashes.
    let wraps = |c: char| {
        matches!(
            c,
            '"' | '\''
                | '“'
                | '”'
                | '‘'
                | '’'
                | '„'
                | '«'
                | '»'
                | '('
                | ')'
                | '<'
                | '>'
                | '`'
                | ','
                | '.'
                | ';'
                | ':'
                | '!'
                | '?'
                | '…'
        )
    };
    let core = word.trim_matches(wraps);
    // A closing quote or bracket can be part of a password, so its shape is judged untrimmed.
    let marker = if is_address(core, known) {
        ADDRESS_LEFT_OUT
    } else if looks_like_a_password(core) || looks_like_a_password(word) {
        SECRET_LEFT_OUT
    } else {
        out.push_str(word);
        return;
    };
    let lead = word.len() - word.trim_start_matches(wraps).len();
    out.push_str(&word[..lead]);
    out.push_str(marker);
    out.push_str(&word[lead + core.len()..]);
}

fn is_address(word: &str, known: &[String]) -> bool {
    let lower = word.to_lowercase();
    // allowed-error-string-match: finds an address in what a person typed, no error or state
    if lower.contains("://") || lower.starts_with("\\\\") || lower.starts_with("//") {
        return true;
    }
    if lower
        .split_once('@')
        .is_some_and(|(user, host)| !user.is_empty() && !host.is_empty())
    {
        return true;
    }
    if known.iter().any(|value| names_known(&lower, value)) {
        return true;
    }
    // A path, an export, or a second word after a slash doesn't hide the host before it.
    lower.split(['/', '\\', ',', '=', '|', '(', ')', '"']).any(is_host)
}

/// Whether `word` holds one of the card's own addresses: as it is, or as one part of it with
/// whatever a language hangs on the end ("testnas-on", "testnasból").
fn names_known(word: &str, value: &str) -> bool {
    word == value
        || word
            .split(|c: char| !c.is_alphanumeric() && !matches!(c, '-' | '.' | '_'))
            .any(|part| {
                part.strip_prefix(value).is_some_and(|ending| {
                    ending.is_empty() || !ending.starts_with(char::is_alphanumeric) || value.chars().count() >= 4
                })
            })
}

/// A host by its shape: an IP literal, a dotted name whose last label is letters, or a name with a
/// port.
fn is_host(part: &str) -> bool {
    let bare = part.trim_matches(['[', ']']);
    if bare.parse::<IpAddr>().is_ok() || part.parse::<SocketAddr>().is_ok() {
        return true;
    }
    let (name, port) = match part.split_once(':') {
        Some((name, after)) => (name, Some(after)),
        None => (part, None),
    };
    if name.parse::<IpAddr>().is_ok() {
        return true;
    }
    let labels: Vec<&str> = name.trim_end_matches('.').split('.').collect();
    let plain = labels
        .iter()
        .all(|label| !label.is_empty() && label.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_')));
    if !plain {
        return false;
    }
    let has_port = port.is_some_and(|port| port.len() >= 2 && port.chars().all(|c| c.is_ascii_digit()))
        && name.chars().any(char::is_alphabetic);
    let last = labels.last().copied().unwrap_or_default();
    let dotted = labels.len() > 1 && last.chars().count() >= 2 && last.chars().any(char::is_alphabetic);
    has_port || dotted
}

/// Mixed enough that nobody means it as a word, or long enough to be a key.
fn looks_like_a_password(word: &str) -> bool {
    let has = |test: fn(char) -> bool| word.chars().any(test);
    let mixed = word.chars().count() >= 8
        && has(char::is_lowercase)
        && has(char::is_uppercase)
        && has(|c| c.is_ascii_digit())
        && has(|c| !c.is_alphanumeric() && !matches!(c, '-' | '_' | '.' | '\'' | '’'));
    let key = word.len() >= 20
        && has(|c| c.is_ascii_digit())
        && has(|c| c.is_ascii_alphabetic())
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '_' | '-'));
    mixed || key
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cleaned(text: &str) -> String {
        without_addresses_or_secrets(text, &["testnas".to_string(), "build.lan".to_string()])
    }

    #[test]
    fn an_ordinary_reason_stays_word_for_word() {
        for reason in [
            "I add servers myself, and only on the work Mac.",
            "Moved on 2026-12-24 at 18:30, version 2.0 (e.g. the old one)",
            "I'll pass on this; it isn't mine!",
            "DiskStation-918 is retired",
            "这台服务器不是我的。",
            "Ez a szerver a testvéremé, ne ajánld újra.",
        ] {
            assert_eq!(cleaned(reason), reason);
        }
    }

    #[test]
    fn every_spelling_of_an_address_goes_and_the_rest_stays() {
        for address in [
            "nas2.lan",
            "192.168.1.20",
            "192.168.1.20:8080",
            "fe80::1",
            "[2001:db8::7]:22",
            "sftp://test_user_1:hunter2@nas2.lan:2222/srv",
            "https://files.example.com/dav",
            "test_user_1@nas2",
            "nas2:445",
            "nas2.lan:/export/media",
            r"\\nas2\media",
            "//nas2/media",
            "files.example.com/dav",
            "müller-nas.local",
            // The card's own, one plain word and all.
            "testnas",
            "Testnas",
            "testnas/media",
            "testnas-on",
            "testnasról",
        ] {
            assert_eq!(
                cleaned(&format!("We use {address}, not this.")),
                "We use [address left out], not this.",
                "{address}"
            );
        }
        assert_eq!(cleaned("我用nas2.lan，不用这个"), "我用[address left out]，不用这个");
    }

    /// ⚠️ No word order says where a password is in every language, so the sentence goes.
    #[test]
    fn a_sentence_that_mentions_a_password_goes_whole() {
        for sentence in [
            "The password is swordfish.",
            "swordfish is the password.",
            "Password? swordfish.",
            "login test_user_1 pass: swordfish.",
            "Das Serverpasswort ist swordfish.",
            "Le mot de passe est swordfish.",
            "La contraseña es swordfish.",
            "A senha é swordfish.",
            "Heslo je swordfish.",
            "A jelszava swordfish.",
            "Het wachtwoord is swordfish.",
            "Lösenordet är swordfish.",
            "Пароль swordfish.",
            "Mật khẩu là swordfish.",
            "The PIN is 4821.",
        ] {
            assert_eq!(
                cleaned(&format!("Wrong one. {sentence} Ask me first.")),
                "Wrong one. [password left out] Ask me first.",
                "{sentence}"
            );
        }
        assert_eq!(
            cleaned("不对。密码是swordfish。先问我"),
            "不对。[password left out]先问我"
        );
    }

    #[test]
    fn something_shaped_like_a_password_goes_without_a_word_saying_so() {
        assert_eq!(cleaned("try hT7$kd92qz first"), "try [password left out] first");
        assert_eq!(
            cleaned("it has AKIA1234567890TESTKEY on it"),
            "it has [password left out] on it"
        );
    }
}
