use super::*;

/// A reason typed on the card of a server at `testnas`, with `build.lan` as its other address.
fn cleaned(text: &str) -> String {
    about_a_server(text, &["testnas".to_string(), "build.lan".to_string()]).text
}

// ── What has to stay ──────────────────────────────────────────────────────────

/// An ordinary reason, word for word: the lesson is the person's own words, and a word lost here is
/// a lesson that means less.
#[test]
fn an_ordinary_reason_stays_word_for_word() {
    for reason in [
        "I add servers myself, and only on the work Mac.",
        "Moved on 2026-12-24 at 18:30, version 2.0 (e.g. the old one)",
        "I'll pass on this; it isn't mine!",
        "DiskStation-918 is retired",
        "Don't pin this one, I open it 2 times a year",
        "The key is that I add servers myself. The login is broken there anyway",
        // Mixed letters, digits, and signs that are names, prices, and numbers, not passwords.
        "On Office2019, not here. That was Windows11, not this",
        "Synology(DS918) went, a DS918+/RT2600ac took over",
        "It costs US$100 a month, see Ticket#12345",
        "Only macOS 10.15.7 opens it, or v1.2.3-beta with an ST4000VN008 inside",
        "Bad idea... ask later",
        // Shortenings with a dot in the middle.
        "Jag har den redan, t.ex. på jobbet",
        "Ya tengo uno, p.ej. el del trabajo",
        "这台服务器不是我的。",
        "Ez a szerver a testvéremé, ne ajánld újra.",
        "Das lässt sich so nicht lösen, danke",
    ] {
        let kept = about_a_server(reason, &[]);
        assert_eq!(kept.text, reason);
        assert!(!kept.left_out, "{reason}");
    }
}

/// Every language's sample reason for a server card
/// (`suggestedOps.rejectWithReason.serverPlaceholder`) is one a person may type as it stands, so it
/// has to come out whole.
#[test]
fn the_sample_reason_stays_in_every_language() {
    let messages = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/lib/intl/messages");
    let mut seen = 0;
    for locale in cmdr_fs::dir_read::read_dir(&messages)
        .expect("the message catalogs")
        .flatten()
    {
        let Ok(catalog) = std::fs::read_to_string(locale.path().join("suggestedOps.json")) else {
            continue;
        };
        let catalog: serde_json::Value = serde_json::from_str(&catalog).expect("a catalog reads");
        let Some(sample) = catalog["suggestedOps.rejectWithReason.serverPlaceholder"].as_str() else {
            continue;
        };
        assert_eq!(
            about_a_server(sample, &["testnas".to_string()]).text,
            sample,
            "{:?}",
            locale.path()
        );
        seen += 1;
    }
    assert!(seen >= 14, "too few catalogs carry the sample: {seen}");
}

// ── Addresses ─────────────────────────────────────────────────────────────────

#[test]
fn every_spelling_of_an_address_goes_and_the_rest_stays() {
    for address in [
        "nas2.lan",
        "192.168.1.20",
        "192.168.1.20:8080",
        "fe80::1",
        "fe80::1%en0",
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
        "02:00:00:12:34:56",
        "02-00-00-12-34-56",
        "192.168.1",
        "10.0.0.x",
        "10.0.0.*",
        // What a person writes around one.
        "nas2.lan's",
        "192.168.1.20’s",
        "nas2.lan:s",
        "192.168.1.20-as",
        "192.168.1.20er",
        "l’nas2.lan",
        "ip:192.168.1.20",
        "host:nas2.lan",
        "nas2.lan->nas3.lan",
        "nas2.lan+nas3.lan",
        "nas2.lan—192.168.1.20",
        "nas2.lan...maybe",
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

/// A copied address can carry characters nobody sees, and they split it for a check, not a reader.
#[test]
fn an_invisible_character_hides_nothing() {
    assert_eq!(cleaned("use nas2.\u{200b}lan now"), "use [address left out] now");
    assert_eq!(
        cleaned("the pass\u{ad}word is swordfish. Ask me"),
        "[password left out] Ask me"
    );
}

// ── Passwords and keys ────────────────────────────────────────────────────────

/// ⚠️ No word order says where a password is in every language, so the sentence goes.
#[test]
fn a_sentence_that_mentions_a_password_goes_whole() {
    for sentence in [
        "The password is swordfish.",
        "swordfish is the password.",
        "Password? swordfish.",
        "My passwd is swordfish.",
        "The pass is swordfish.",
        "login test_user_1 pass: swordfish.",
        "The credentials are test_user_1 / swordfish.",
        "The secret is swordfish.",
        "API-key swordfish9.",
        "api_key=swordfish9.",
        "Das Serverpasswort ist swordfish.",
        "Zugangsdaten: test_user_1 / swordfish.",
        "Le mot de passe est swordfish.",
        "Identifiants : test_user_1 / swordfish.",
        "La clé d’accès est swordfish.",
        "La contraseña es swordfish.",
        "La clave es swordfish.",
        "A senha é swordfish.",
        "A palavra-passe é swordfish.",
        "Heslo je swordfish.",
        "A jelszava swordfish.",
        "Het wachtwoord is swordfish.",
        "Inloggegevens: test_user_1 / swordfish.",
        "Lösenordet är swordfish.",
        "Lösen är swordfish.",
        "Пароль swordfish.",
        "Пароль — swordfish.",
        "Облікові дані: test_user_1 / swordfish.",
        "Mật khẩu là swordfish.",
        // Typed without the accents, as many do.
        "Mat khau la swordfish.",
        "Losenordet ar swordfish.",
        "The PIN is 4821.",
        "PIN-код 4821.",
    ] {
        assert_eq!(
            cleaned(&format!("That isn’t mine. {sentence} Ask me first.")),
            "That isn’t mine. [password left out] Ask me first.",
            "{sentence}"
        );
    }
    for sentence in [
        "密码是swordfish。",
        "密碼是swordfish。",
        "密钥是swordfish。",
        "凭据：swordfish。",
    ] {
        assert_eq!(
            cleaned(&format!("不对。{sentence}先问我")),
            "不对。[password left out]先问我",
            "{sentence}"
        );
    }
}

/// An accent spelled as its own character is the same letter to the person who typed it.
#[test]
fn a_password_word_goes_whichever_way_its_accents_are_spelled() {
    for sentence in ["Mật khẩu là swordfish", "Lösenordet är swordfish"] {
        let apart: String = sentence.nfd().collect();
        assert_ne!(apart, sentence);
        assert_eq!(cleaned(&apart), "", "{sentence}");
    }
}

/// ⚠️ A full stop inside the sentence, or one before the password itself, must not leave the
/// password behind as a sentence of its own.
#[test]
fn a_full_stop_does_not_cut_a_password_loose() {
    for typed in [
        "The password, e.g. swordfish, leaked",
        "Das Passwort (z. B. Swordfish) ist alt",
        "Heslo je např. Swordfish",
        "The password for St. Mary is swordfish",
        "The password is this. swordfish",
        "That’s the password. Swordfish.",
        "Swordfish. That’s the password.",
        "try key:AKIA1234567890TESTKEY first",
        "swordfish! that’s the password",
    ] {
        let cleaned = cleaned(typed);
        assert!(!cleaned.to_lowercase().contains("swordfish"), "{typed} → {cleaned}");
        assert!(!cleaned.contains("TESTKEY"), "{typed} → {cleaned}");
    }
}

/// Many type without capitals, and one sentence with a password in it doesn't cost them the rest.
#[test]
fn a_reason_typed_all_in_lowercase_keeps_its_other_sentences() {
    assert_eq!(
        cleaned("that one isn’t mine. the password is swordfish. ask me first"),
        "that one isn’t mine. [password left out] ask me first"
    );
}

#[test]
fn something_shaped_like_a_password_goes_without_a_word_saying_so() {
    for password in [
        "hT7$kd92qz",
        "Sommer2024!x",
        "s3cr3t$word",
        "x7Kp2mQ9vL",
        "a1b2c3d4e5",
        "abcd-efgh-ijkl-mnop",
        "abcdef-Ghijk7-lmnopq",
        "AKIA1234567890TESTKEY",
        "test_user_1:swordfish",
        "admin:swordfish",
    ] {
        assert_eq!(
            cleaned(&format!("try {password} first")),
            "try [password left out] first",
            "{password}"
        );
    }
    assert_eq!(cleaned("try Sommer2024! first"), "try [password left out]! first");
}

// ── What's left ───────────────────────────────────────────────────────────────

/// Markers alone teach nothing, so nothing is kept, and the person hears about it.
#[test]
fn a_reason_with_nothing_else_in_it_is_no_reason() {
    for typed in [
        "nas2.lan",
        "“192.168.1.20”!",
        "The password is swordfish",
        "nas2.lan, nas3.lan",
        "The password is swordfish. The PIN is 4821.",
    ] {
        assert_eq!(
            about_a_server(typed, &[]),
            Cleaned {
                text: String::new(),
                left_out: true
            },
            "{typed}"
        );
    }
}

#[test]
fn two_markers_in_a_row_read_as_one() {
    assert_eq!(
        cleaned("Not mine at all. The password is swordfish. The PIN is 4821. Ask me"),
        "Not mine at all. [password left out] Ask me"
    );
}

// ── File suggestions ──────────────────────────────────────────────────────────

/// On files a dotted name is a file, and "my password list" may be the files themselves.
#[test]
fn a_reason_about_files_keeps_its_names() {
    for reason in [
        "report.pdf is the password list",
        "Keep Screenshot-2026-08-23-at-14-05-11.png, it goes with Invoice#2024",
        "These are my password exports, never touch them",
        "I’m still seeding these",
    ] {
        let kept = about_files(reason);
        assert_eq!(kept.text, reason);
        assert!(!kept.left_out, "{reason}");
    }
}

/// A sentence that gives a password away goes on files too: the ZIP's password is as private.
#[test]
fn a_reason_about_files_does_not_give_a_password_away() {
    for sentence in [
        "The archive's password is swordfish.",
        "password: swordfish.",
        "Das Zip-Passwort lautet swordfish.",
        "Le mot de passe est swordfish.",
        "Пароль — swordfish.",
        "压缩包密码是swordfish。",
    ] {
        let kept = about_files(&format!("Keep these for now! {sentence}"));
        assert_eq!(
            kept.text.trim_end(),
            "Keep these for now! [password left out]",
            "{sentence}"
        );
        assert!(kept.left_out);
    }
}
