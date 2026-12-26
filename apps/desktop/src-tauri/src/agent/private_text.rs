//! Takes the addresses and secrets out of what a person typed about a suggestion, before it's
//! stored.
//!
//! A reason for turning a suggestion down becomes a lesson that rides every later prompt, to
//! whichever AI service is picked by then (`crates/cmdr-agent-memory/CLAUDE.md`). A server's address and password
//! have no business there, and a person explaining why a server is wrong is likely to name either.
//!
//! ⚠️ **On a server card it leans toward taking out too much** ([`about_a_server`]). A lesson
//! missing a word still teaches; a password in one can't be called back. So a sentence that
//! mentions a password goes whole (no word order says where the password is in every language), and
//! anything shaped like a host name goes, a dotted file name included. On a file suggestion
//! ([`about_files`]) a dotted name is a file and "my password list" may be the files themselves, so
//! only a sentence that SAYS a password goes.
//!
//! ⚠️ **It can't see everything**: a plain word used as a password with nothing around it saying so,
//! or a one-word host the card doesn't hold. The reason field says where the words go for that
//! reason (`suggestedOps.rejectWithReason.note`), and the person hears when something was taken out
//! ([`Cleaned::left_out`]).
//!
//! Not `crate::redact`: that one turns paths and names into tokens for logs, where identity is the
//! leak. Here the person's words are the lesson, so everything but these two kinds stays readable.

use std::net::IpAddr;

use unicode_normalization::UnicodeNormalization;

/// What stands where an address was. English, for the model: no UI shows a stored reason.
const ADDRESS_LEFT_OUT: &str = "[address left out]";
/// What stands where a sentence about a password was, or something shaped like one.
const SECRET_LEFT_OUT: &str = "[password left out]";

/// What names a secret, in the languages Cmdr speaks. Matched anywhere in a word, since German,
/// Dutch, and Swedish build compounds on it and others inflect it. Lowercase, with a space for any
/// hyphen or underscore ([`folded`]), and also as people type them without the accents.
const SECRET_WORDS: &[&str] = &[
    "passwor",
    "passwd",
    "pasword",
    "passphrase",
    "pass phrase",
    "passcode",
    "kennwor",
    "contraseñ",
    "contrasen",
    "mot de passe",
    "mots de passe",
    "motdepasse",
    "palavra passe",
    "lösenord",
    "losenord",
    "wachtwoord",
    "jelsz",
    "парол",
    "пассворд",
    "mật khẩu",
    "mat khau",
    "密码",
    "密碼",
    "口令",
    "密钥",
    "密鑰",
    "金钥",
    "金鑰",
    "api key",
    "apikey",
    "access key",
    "secret key",
    "private key",
    "api schlüssel",
    "zugangsschlüssel",
    "clé api",
    "clé d’accès",
    "clé d'accès",
    "clé secrète",
    "clé privée",
    "chave de api",
    "chave de acesso",
    "chave secreta",
    "ключ api",
    "ключ доступа",
    "ключ доступу",
    "api klíč",
    "přístupový klíč",
    "api kulcs",
    "api nyckel",
    "api sleutel",
    "khóa api",
];
/// The same, matched only where a word begins: inside one they turn up by accident.
const SECRET_WORD_STARTS: &[&str] = &["hesl", "senha"];
/// The same, as whole words.
const SECRET_WHOLE_WORDS: &[&str] = &["pw", "pwd", "psw", "psswd", "mdp", "clave"];

/// Words that are ordinary too ("I'll pass", "lösen" is German for "solve"), so they count only
/// where what follows is given as their value: "pass: x", "the token is x".
const SECRET_WHERE_GIVEN: &[&str] = &[
    "pass",
    "token",
    "secret",
    "credentials",
    "creds",
    "lösen",
    "ww",
    "mk",
    "zugangsdaten",
    "anmeldedaten",
    "identifiants",
    "credenciales",
    "credenciais",
    "inloggegevens",
    "inloggningsuppgifter",
    "přihlašovací údaje",
    "bejelentkezési adatok",
    "учетные данные",
    "учётные данные",
    "облікові дані",
    "thông tin đăng nhập",
    "凭据",
    "憑證",
];
/// The same, but so ordinary with a verb after them ("the key is to wait", "the login is gone")
/// that only a colon or an equals sign counts.
const SECRET_WHERE_LABELLED: &[&str] = &[
    "key",
    "login",
    "code",
    "código",
    "kód",
    "код",
    "schlüssel",
    "clé",
    "chave",
    "ключ",
    "kulcs",
    "klíč",
    "nyckel",
    "sleutel",
    "khóa",
];
/// What gives a value to the word before it.
const GIVES_A_VALUE: &[&str] = &[
    "is", "was", "are", "were", "ist", "war", "sind", "lautet", "est", "était", "sont", "es", "era", "son", "é", "são",
    "är", "var", "zijn", "waren", "je", "byl", "bylo", "jsou", "это", "это:", "це", "là",
];
/// Chinese puts no space after its own, and needs none.
const GIVES_A_VALUE_UNSPACED: &[char] = &['是', '为', '為'];

/// A PIN is a secret only next to its digits: "don't pin this" is not about one.
const PIN_WORDS: &[&str] = &["pin", "пин", "пін"];

/// Shortenings that end in a full stop the sentence goes on after. One letter before the stop
/// ("z. B.", "e.g.") needs no list.
const SHORTENINGS: &[&str] = &[
    "st", "dr", "mr", "mrs", "ms", "prof", "sr", "sra", "vs", "etc", "ca", "nr", "tel", "incl", "inkl", "approx",
    "např", "napr", "tzv", "pl", "ún", "ex", "ej", "bijv", "bv", "bzw", "resp", "напр", "тел",
];
/// Dotted shortenings whose last part is two letters long, the shape of a host name.
const DOTTED_SHORTENINGS: &[&str] = &["t.ex", "p.ex", "p.ej"];

/// A typed reason with its private parts out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cleaned {
    /// What's fit to store, each private part replaced by a marker saying what it was. Empty when
    /// nothing but markers would be left: that teaches nothing.
    pub text: String,
    /// Whether anything was taken out, so the person can be told.
    pub left_out: bool,
}

/// Clean what a person typed about a server, or a server's name.
///
/// `known` is what the server's own card holds as its address (host, URL, bucket), which can be a
/// single plain word no shape would give away.
pub fn about_a_server(text: &str, known: &[String]) -> Cleaned {
    let known: Vec<String> = known
        .iter()
        .map(|value| value.trim().to_lowercase())
        .filter(|value| value.chars().any(char::is_alphanumeric))
        .collect();
    clean(text, names_a_secret, |sentence| without_private_words(sentence, &known))
}

/// Clean what a person typed about files: only a sentence that gives a password goes.
pub fn about_files(text: &str) -> Cleaned {
    clean(text, gives_a_secret, str::to_string)
}

fn clean(text: &str, is_secret: fn(&str) -> bool, clean_rest: impl Fn(&str) -> String) -> Cleaned {
    // A Mac's file names and some apps spell accents apart, and a copied address can carry
    // characters nobody sees. Either would slip a word past every list here.
    let text: String = text.nfc().filter(|c| !is_invisible(*c)).collect();
    let sentences = sentences(&text);
    let secret: Vec<bool> = sentences.iter().map(|sentence| is_secret(sentence)).collect();
    let mut out = String::with_capacity(text.len());
    for (at, sentence) in sentences.iter().enumerate() {
        let beside_a_secret = (at > 0 && secret[at - 1]) || secret.get(at + 1) == Some(&true);
        // "That's the password. Swordfish." A lone word beside such a sentence may be the password.
        if secret[at] || (beside_a_secret && is_one_word(sentence)) {
            let spacing = &sentence[sentence.trim_end().len()..];
            out.push_str(SECRET_LEFT_OUT);
            out.push_str(spacing);
        } else {
            out.push_str(&clean_rest(sentence));
        }
    }
    let text = once_each(&out, &[SECRET_LEFT_OUT, ADDRESS_LEFT_OUT]);
    let left_out = text.contains(SECRET_LEFT_OUT) || text.contains(ADDRESS_LEFT_OUT);
    let words_left = text.replace(SECRET_LEFT_OUT, "").replace(ADDRESS_LEFT_OUT, "");
    let text = if left_out && !words_left.chars().any(char::is_alphanumeric) {
        String::new()
    } else {
        text
    };
    Cleaned { text, left_out }
}

fn is_invisible(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

/// Two of the same marker in a row say no more than one.
fn once_each(text: &str, markers: &[&str]) -> String {
    markers.iter().fold(text.to_string(), |mut text, marker| {
        for twice in [format!("{marker} {marker}"), format!("{marker}{marker}")] {
            while text.contains(&twice) {
                text = text.replace(&twice, marker);
            }
        }
        text
    })
}

/// Split after each sentence end, spacing kept with the sentence before it. A question mark
/// doesn't split: "The password? swordfish" is one thought. Nor does a full stop the sentence
/// runs on after: "The password (e.g. swordfish)".
fn sentences(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let ends = match c {
            '。' | '！' | '；' => true,
            '.' => chars.peek().is_none_or(|(_, next)| next.is_whitespace()) && !ends_a_shortening(&text[start..at]),
            '!' | ';' => chars.peek().is_none_or(|(_, next)| next.is_whitespace()),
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

/// Whether the full stop after this only ends a shortening.
fn ends_a_shortening(before: &str) -> bool {
    let last = before.rsplit(|c: char| !c.is_alphanumeric()).next().unwrap_or_default();
    last.chars().count() == 1 && last.chars().all(char::is_alphabetic)
        || SHORTENINGS.contains(&last.to_lowercase().as_str())
}

/// One word in a script that puts spaces between them, so it reads as one.
fn is_one_word(sentence: &str) -> bool {
    let word = sentence.trim().trim_end_matches(['。', '！', '；']);
    !word.is_empty() && !word.chars().any(breaks_words)
}

/// Lowercase, with a space for each hyphen and underscore, so "API-Key" and "api_key" read alike.
fn folded(sentence: &str) -> String {
    sentence
        .to_lowercase()
        .chars()
        .map(|c| {
            if matches!(c, '-' | '_' | '\u{2010}'..='\u{2013}') {
                ' '
            } else {
                c
            }
        })
        .collect()
}

/// Whether a sentence so much as mentions a secret.
fn names_a_secret(sentence: &str) -> bool {
    let folded = folded(sentence);
    let mut words = folded.split(|c: char| !c.is_alphanumeric());
    SECRET_WORDS.iter().any(|word| folded.contains(word))
        || words.any(|word| {
            SECRET_WHOLE_WORDS.contains(&word) || SECRET_WORD_STARTS.iter().any(|start| word.starts_with(start))
        })
        || gives_a_secret(sentence)
}

/// Whether a sentence gives a secret away: a word for one, then a value ("the password is x").
fn gives_a_secret(sentence: &str) -> bool {
    let folded = folded(sentence);
    let anywhere = SECRET_WORDS.iter().map(|word| (*word, false));
    let whole = SECRET_WHOLE_WORDS
        .iter()
        .chain(SECRET_WHERE_GIVEN)
        .map(|word| (*word, true));
    let starts = SECRET_WORD_STARTS.iter().map(|word| (*word, false));
    anywhere
        .chain(whole)
        .chain(starts)
        .any(|(word, whole)| after_each(&folded, word, whole).any(|rest| is_labelled(rest) || is_given(rest)))
        || SECRET_WHERE_LABELLED
            .iter()
            .any(|word| after_each(&folded, word, true).any(is_labelled))
        || gives_a_pin(&folded)
}

/// What follows each `word` in `text`, past the rest of the word it's in. `whole` skips a match
/// that's only part of a longer word.
fn after_each<'a>(text: &'a str, word: &'a str, whole: bool) -> impl Iterator<Item = &'a str> {
    text.match_indices(word).filter_map(move |(at, _)| {
        let rest = &text[at + word.len()..];
        // Chinese has no spaces, so no letter beside a word says it's part of a longer one.
        let spaced = !word.chars().any(breaks_words);
        let joins = |c: char| c.is_alphanumeric() && !breaks_words(c);
        if whole && spaced && (text[..at].ends_with(joins) || rest.starts_with(joins)) {
            return None;
        }
        Some(if spaced { rest.trim_start_matches(joins) } else { rest }.trim_start())
    })
}

fn is_labelled(rest: &str) -> bool {
    rest.starts_with([':', '=', '：', '＝'])
}

fn is_given(rest: &str) -> bool {
    let next = rest.split_whitespace().next().unwrap_or_default();
    rest.starts_with(GIVES_A_VALUE_UNSPACED) || matches!(next, "—" | "→") || GIVES_A_VALUE.contains(&next)
}

fn gives_a_pin(folded: &str) -> bool {
    folded
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| PIN_WORDS.contains(&word))
        && folded
            .split(|c: char| !c.is_ascii_digit())
            .any(|digits| digits.len() >= 3)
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

/// The punctuation a sentence puts around a word. `[` and `]` stay in for IPv6, and `\` and `/` for
/// a share's leading slashes.
const WRAPS: &[char] = &[
    '"', '\'', '“', '”', '‘', '’', '„', '«', '»', '(', ')', '<', '>', '`', ',', '.', ';', ':', '!', '?', '…',
];

fn push_word(out: &mut String, word: &str, known: &[String]) {
    let core = word.trim_matches(WRAPS);
    // An exclamation mark ends many a password, so its shape is judged with that one on.
    let marker = if is_address(core, known) {
        ADDRESS_LEFT_OUT
    } else if looks_like_a_password(core)
        || looks_like_a_password(word.trim_end_matches(|c| c != '!' && WRAPS.contains(&c)))
    {
        SECRET_LEFT_OUT
    } else {
        out.push_str(word);
        return;
    };
    let lead = word.len() - word.trim_start_matches(WRAPS).len();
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
    if DOTTED_SHORTENINGS.contains(&lower.as_str()) {
        return false;
    }
    // Whatever isn't part of a host ends one: a path, a second word after a slash or an arrow, the
    // "’s" on it. What names it can stand before a colon ("ip:10.0.0.7").
    lower
        .split(|c: char| !c.is_alphanumeric() && !matches!(c, '.' | '-' | '_' | ':' | '[' | ']' | '*'))
        .flat_map(|part| part.split(".."))
        .map(|part| part.trim_matches(['.', '-', '_']))
        .any(|part| {
            is_host(part) || is_mac_address(part) || part.match_indices(':').any(|(at, _)| is_host(&part[at + 1..]))
        })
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

/// A host by its shape: an IP literal (or most of one), a dotted name whose last label is letters,
/// or a name with a port.
fn is_host(part: &str) -> bool {
    // "[2001:db8::7]:22" and "10.0.0.7:22" both start with the address.
    let bracketed = part.strip_prefix('[').and_then(|inner| inner.split(']').next());
    if bracketed.unwrap_or(part).parse::<IpAddr>().is_ok() {
        return true;
    }
    let (name, port) = match part.split_once(':') {
        Some((name, after)) => (name, Some(after)),
        None => (part, None),
    };
    // A language hangs an ending on an address too ("192.168.1.20-as").
    let without_ending = name.trim_end_matches(|c: char| !c.is_ascii_digit());
    if without_ending.parse::<IpAddr>().is_ok() || is_ip_pattern(name) {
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
    // Top-level names start with a letter, and a version's last part ("1.2.3-beta") doesn't.
    let dotted = labels.len() > 1 && last.chars().count() >= 2 && last.starts_with(char::is_alphabetic);
    has_port || dotted
}

/// A network as people write one: "192.168.1", "10.0.0.x", "10.0.0.*".
fn is_ip_pattern(name: &str) -> bool {
    let labels: Vec<&str> = name.split('.').collect();
    let numbers = labels.iter().take_while(|label| label.parse::<u8>().is_ok()).count();
    match labels.get(numbers) {
        // Three bare numbers are as likely a version, except here.
        None => numbers == 3 && name.starts_with("192.168."),
        Some(rest) => {
            numbers >= 2 && labels[numbers..].len() + numbers == 4 && matches!(*rest, "x" | "xx" | "xxx" | "*")
        }
    }
}

fn is_mac_address(part: &str) -> bool {
    [':', '-'].iter().any(|separator| {
        let pairs: Vec<&str> = part.split(*separator).collect();
        pairs.len() == 6
            && pairs
                .iter()
                .all(|pair| pair.len() == 2 && pair.chars().all(|c| c.is_ascii_hexdigit()))
    })
}

/// Mixed enough that nobody means it as a word, or long enough to be a key.
///
/// ⚠️ Product names, prices, and ticket numbers are mixed too ("Office2019", "DS918+/RT2600ac",
/// "US$100", "Ticket#12345"), and a reason about a server is full of them.
fn looks_like_a_password(word: &str) -> bool {
    is_mixed(word)
        || is_login_pair(word)
        || word
            .split([':', ';', ',', '=', '"', '(', ')'])
            .any(|part| is_key(part) || is_generated(part))
}

fn is_mixed(word: &str) -> bool {
    let has = |test: fn(char) -> bool| word.chars().any(test);
    if word.chars().count() < 8 || !has(char::is_lowercase) || !has(|c| c.is_ascii_digit()) {
        return false;
    }
    let is_odd = |c: char| {
        !c.is_alphanumeric()
            && !WRAPS.contains(&c)
            && !matches!(c, '-' | '_' | '/' | '+' | '%' | '&' | '\\' | '[' | ']')
    };
    let Some(odd) = word.find(|c| is_odd(c) || c == '!') else {
        return false;
    };
    let (before, after) = word.split_at(odd);
    let after = after.trim_start_matches(|c: char| !c.is_alphanumeric());
    let is_number =
        |text: &str| !text.is_empty() && text.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '-'));
    if before.chars().all(char::is_alphabetic) && is_number(after) {
        return false;
    }
    // Every kind at once, or a sign no word has in its middle.
    has(char::is_uppercase) || (!before.is_empty() && after.starts_with(char::is_alphabetic) && !word.contains('='))
}

/// "admin:swordfish": a user name that can't be a word before a colon, and what follows it.
fn is_login_pair(word: &str) -> bool {
    word.split_once(':').is_some_and(|(user, password)| {
        let lower = user.to_lowercase();
        let is_user = matches!(lower.as_str(), "root" | "admin" | "administrator" | "user" | "guest")
            || (user.contains(|c: char| c.is_ascii_digit() || c == '_') && user.contains(char::is_alphabetic));
        is_user && password.chars().count() >= 4 && password.contains(char::is_alphabetic)
    })
}

fn is_key(part: &str) -> bool {
    part.len() >= 20
        && part.chars().any(|c| c.is_ascii_digit())
        && part.chars().any(|c| c.is_ascii_alphabetic())
        && part
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '_' | '-'))
}

/// What a password generator makes without a sign in it: letters and digits taking turns, or
/// Apple's four groups of four letters for an app.
fn is_generated(part: &str) -> bool {
    let groups: Vec<&str> = part.split('-').collect();
    if groups.len() == 4
        && groups
            .iter()
            .all(|group| group.len() == 4 && group.chars().all(|c| c.is_ascii_lowercase()))
    {
        return true;
    }
    if part.len() < 8 || !part.chars().all(|c| c.is_ascii_alphanumeric()) {
        return false;
    }
    let turns = part
        .as_bytes()
        .windows(2)
        .filter(|pair| pair[0].is_ascii_digit() != pair[1].is_ascii_digit())
        .count();
    let both_cases = part.chars().any(|c| c.is_ascii_uppercase()) && part.chars().any(|c| c.is_ascii_lowercase());
    // Three turns are also a drive's model ("ST4000VN008") or a video's size ("1080p60fps").
    turns >= 5 || (turns >= 3 && both_cases)
}

#[cfg(test)]
mod tests;
