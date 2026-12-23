//! The legacy byte encodings an archive's names may be in, for the formats that
//! record names as bytes with no reliable say on which encoding (LZH, a
//! cabinet, a tar's names that aren't UTF-8). rc-zip decides a zip's itself;
//! these formats decide here.
//!
//! An archive's writer used one encoding for all its names, so the choice is
//! made once per archive ([`ByteEncoding::shared_by`] or
//! [`ByteEncoding::plainly_shared_by`]) and every name reads in it: decoding
//! names one by one would let a single archive mix UTF-8 and Shift_JIS readings
//! of the same bytes. Best-effort and total: every byte string decodes to
//! something.

/// A byte encoding a name can be decoded from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ByteEncoding {
    Utf8,
    ShiftJis,
    Cp437,
    Windows1252,
    /// One a tar's or a cabinet's names were recognized as ([`super::name_detect`]).
    Detected(&'static encoding_rs::Encoding),
}

impl ByteEncoding {
    /// The encoding every one of `names` reads cleanly in, trying UTF-8 first
    /// and then Shift_JIS (the Japanese code page, where Windows and LHA names
    /// outside ASCII most often came from), or `None` when neither fits all of
    /// them and the format's own default applies. ASCII names fit any encoding,
    /// so they never sway the choice.
    ///
    /// Tradeoff: a European name that happens to decode cleanly as Shift_JIS
    /// reads as kanji, and swallows a letter. Many do: an accented byte is a lead
    /// byte and the letter after it a valid trail byte (`Mus\xE9e`), while `\xE9.`
    /// and `\xE9 ` aren't. A format with no tie to Japan asks
    /// [`plainly_shared_by`](Self::plainly_shared_by) instead.
    pub(super) fn shared_by<B: AsRef<[u8]>>(names: impl Iterator<Item = B> + Clone) -> Option<Self> {
        let non_ascii = || names.clone().filter(|bytes| !bytes.as_ref().is_ascii());
        if non_ascii().all(|bytes| std::str::from_utf8(bytes.as_ref()).is_ok()) {
            Some(ByteEncoding::Utf8)
        } else if non_ascii().all(|bytes| decodes_cleanly(encoding_rs::SHIFT_JIS, bytes.as_ref())) {
            Some(ByteEncoding::ShiftJis)
        } else {
            None
        }
    }

    /// [`shared_by`](Self::shared_by) for a format with no tie to Japan (a tar, a
    /// cabinet): Shift_JIS also needs one name that only it explains
    /// ([`only_japanese`](Self::only_japanese)), since most accented names decode
    /// as it too.
    pub(super) fn plainly_shared_by<B: AsRef<[u8]>>(names: impl Iterator<Item = B> + Clone) -> Option<Self> {
        Self::shared_by(names.clone()).filter(|encoding| {
            *encoding != ByteEncoding::ShiftJis || names.clone().any(|bytes| Self::only_japanese(bytes.as_ref()))
        })
    }

    /// Whether `bytes`, which decode cleanly as Shift_JIS, hold a character that
    /// Latin-1 text can't explain: one whose lead byte is `81` to `9F`, which are
    /// control codes in Latin-1 and curly quotes, dashes, and a few rare letters
    /// in Windows-1252. All kana and the common kanji have such a lead byte;
    /// half-width katakana and the rarer kanji don't.
    fn only_japanese(bytes: &[u8]) -> bool {
        let mut rest = bytes.iter();
        while let Some(byte) = rest.next() {
            match byte {
                0x81..=0x9F => return true,
                // A two-byte character: its second byte leads nothing.
                0xE0..=0xFC => _ = rest.next(),
                _ => {}
            }
        }
        false
    }

    /// `bytes` as text in this encoding; a byte that doesn't decode becomes
    /// U+FFFD.
    pub(super) fn decode(self, bytes: &[u8]) -> String {
        match self {
            ByteEncoding::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
            ByteEncoding::ShiftJis => encoding_rs::SHIFT_JIS.decode_without_bom_handling(bytes).0.into_owned(),
            ByteEncoding::Windows1252 => encoding_rs::WINDOWS_1252
                .decode_without_bom_handling(bytes)
                .0
                .into_owned(),
            ByteEncoding::Detected(encoding) => encoding.decode_without_bom_handling(bytes).0.into_owned(),
            ByteEncoding::Cp437 => {
                oem_cp::decode_string_complete_table(bytes, &oem_cp::code_table::DECODING_TABLE_CP437)
            }
        }
    }
}

fn decodes_cleanly(encoding: &'static encoding_rs::Encoding, bytes: &[u8]) -> bool {
    encoding
        .decode_without_bom_handling_and_without_replacement(bytes)
        .is_some()
}
