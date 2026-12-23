//! Made-up file names in the languages old archives come from, for the tests
//! that a guessed name encoding never costs a name that reads right. Measured
//! with `chardetng` 0.1.17 in #2216.

/// Western European names, all of which Windows-1252 has the letters for.
pub(super) const EUROPEAN: &[&str] = &[
    "Musée.txt",
    "João.txt",
    "España.jpg",
    "café.txt",
    "résumé.doc",
    "Übersicht.pdf",
    "Müller.txt",
    "Größe.txt",
    "Straße.txt",
    "Lösung.pdf",
    "Bücher",
    "Käse.jpg",
    "Übung 1.doc",
    "Fernández.jpg",
    "Año nuevo.jpg",
    "niño.png",
    "São Paulo.jpg",
    "Conceição.jpg",
    "informação.doc",
    "Été 2003.jpg",
    "Noël.jpg",
    "forêt.jpg",
    "garçon.txt",
    "français.alias",
    "español.alias",
    "português.alias",
    "føroyskt.alias",
    "Smörgåsbord.txt",
    "Göteborg.jpg",
    "Malmö.jpg",
    "Åsa.jpg",
    "Ålesund.jpg",
    "Tromsø.jpg",
    "København.jpg",
    "Þingvellir.jpg",
    "Reykjavík.jpg",
    "Città.jpg",
    "perché.txt",
    "Peña.txt",
    "Señor.txt",
    "Köln.jpg",
    "München.jpg",
    "Zürich.jpg",
    "Genève.jpg",
    "élève.txt",
    "Björk - Jóga.mp3",
    "Motörhead.mp3",
    "Sigur Rós.mp3",
    "Beyoncé.mp3",
    "Jämförelse.xls",
    "Árvíz.txt",
    "Törvény.doc",
    "Járdány.txt",
    "kérdés.txt",
    "Hyvää päivää.txt",
    "Äiti.jpg",
    "œuvre.txt",
    "Don’t.txt",
    "l’été.jpg",
    "Überraschung.jpg",
];

/// The two of [`EUROPEAN`] that read as Shift_JIS when alone in an archive: `œ`
/// and `’` are `9C` and `92`, lead bytes no Latin-1 letter has.
pub(super) const EUROPEAN_READ_AS_JAPANESE: &[&str] = &["œuvre.txt", "Don’t.txt"];

/// Japanese names, encoded as Shift_JIS.
pub(super) const JAPANESE: &[&str] = &[
    "表.txt",
    "日本語.txt",
    "写真.jpg",
    "テスト.txt",
    "ソース.c",
    "はじめに.txt",
    "新しいフォルダ",
    "説明書.doc",
    "会議資料.xls",
    "読んでね.txt",
    "議事録.txt",
    "履歴書.doc",
    "東京.jpg",
    "京都.jpg",
    "音楽.mp3",
    "画像1.jpg",
    "ﾃｽﾄ.TXT",
    "ﾖﾐﾃﾞﾈ.DOC",
    "龍.jpg",
    "鈴木.txt",
    "連絡先.txt",
    "設定.ini",
    "電話帳.txt",
    "録音.wav",
    "領収書.pdf",
    "使い方.txt",
    "資料",
    "邦楽",
    "祭り.jpg",
    "鷲.jpg",
];

/// The two of [`JAPANESE`] that are all half-width katakana, whose bytes are
/// Latin-1 letters and signs: alone in an archive they read as those.
pub(super) const JAPANESE_READ_AS_LATIN: &[&str] = &["ﾃｽﾄ.TXT", "ﾖﾐﾃﾞﾈ.DOC"];

/// Names Windows-1252 has the letters for that a statistical detector takes for
/// Cyrillic, Chinese, or Japanese when they're alone (`chardetng` 0.1.17 reads
/// all but `äöüß.txt` and `áéíóú.txt` so): short words, words of accents, runs of
/// signs, and the accents people name test files after, code page order included.
pub(super) const TAKEN_FOR_ANOTHER_SCRIPT: &[&str] = &[
    "ñu.txt",
    "ñáñigo.txt",
    "µm.txt",
    "óþæg.txt",
    "öççü.txt",
    "ôi.txt",
    "××××.txt",
    "äöüß.txt",
    "ÄÖÜäöüß.txt",
    "åäöÅÄÖ.txt",
    "æøåÆØÅ.txt",
    "ñáéíóú.txt",
    "áéíóú.txt",
    "çöüÇÖÜ.txt",
    "½¼¾±.txt",
    "°±²³.txt",
    "«»«».txt",
    "¡¿¿¡.txt",
    "¡¢£¤¥¦§¨©ª«¬.txt",
    "ÀÁÂÃÄÅÆÇ.txt",
    "ìíîïðñòóôõö.txt",
    "áéíóúàèìòù.txt",
];

/// More names Windows-1252 has the letters for, in the languages [`EUROPEAN`]
/// lacks or has few of: Hungarian, Polish, Turkish, and Vietnamese.
pub(super) const MORE_LATIN: &[&str] = &[
    "fotó.jpg",
    "számla.pdf",
    "önéletrajz.doc",
    "fényképek",
    "születésnap.jpg",
    "riportázs.txt",
    "ÁRVÍZ.TXT",
    "Kraków.jpg",
    "góra.jpg",
    "umówienie.doc",
    "ogród",
    "müzik.mp3",
    "Türkçe.txt",
    "üçüncü.doc",
    "GÜZEL.JPG",
    "ôtô.jpg",
    "bánh mì.jpg",
    "cà phê.doc",
    "Hà.jpg",
    "cô bé.jpg",
];

/// One archive's worth of names in each of the other code pages of Europe and
/// Vietnam, by the code page's label. A tar shows them in Windows-1252 letters.
pub(super) const OTHER_CODE_PAGES: &[(&str, &[&str])] = &[
    (
        "windows-1250",
        &["árvíztűrő tükörfúrógép.txt", "esküvő.jpg", "fűszerek.doc", "Győr.jpg"],
    ),
    (
        "windows-1250",
        &["Wrocław.jpg", "Kraków.jpg", "zdjęcia", "Łódź.jpg", "święta.doc"],
    ),
    (
        "iso-8859-2",
        &["Wrocław.jpg", "zażółć gęślą jaźń.txt", "zdjęcia", "Łódź.jpg"],
    ),
    (
        "windows-1254",
        &["fotoğraf.jpg", "İstanbul.jpg", "çalışma.doc", "ışığım.txt", "üşüş.txt"],
    ),
    (
        "windows-1253",
        &["φωτογραφία.jpg", "μουσική.mp3", "έγγραφο.doc", "Αθήνα.jpg"],
    ),
    (
        "windows-1258",
        &["đa\u{309}nh.jpg", "đươ\u{300}ng.txt", "sư\u{309} tư\u{309}.doc"],
    ),
];

/// `text` in `encoding`, which must have every character of it.
pub(super) fn encoded(text: &str, encoding: &'static encoding_rs::Encoding) -> Vec<u8> {
    let (bytes, _, unmappable) = encoding.encode(text);
    assert!(!unmappable, "{} has no {text:?}", encoding.name());
    bytes.into_owned()
}
