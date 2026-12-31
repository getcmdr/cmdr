//! Sizes as Cmdr's window writes them: the person's units, two decimals from the first unit up.
//!
//! ❗ Mirrors `formatFileSizeWithFormat` in `apps/desktop/src/lib/units/byte-size.ts`, in English. The answer's
//! own `…Human` texts are for a model: always in MiB, whatever the person set.

/// How the person's window counts, `appearance.fileSizeFormat`.
// DEFAULT-OK: the setting's own default, for a Cmdr that doesn't say.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Units {
    /// Base 1024: `KiB`, `MiB`.
    Binary,
    /// Base 1000: `kB`, `MB`.
    #[default]
    Si,
}

impl Units {
    /// The setting's stored value, the default for one this doesn't know.
    pub(crate) fn from_setting(value: Option<&str>) -> Self {
        match value {
            Some("binary") => Self::Binary,
            _ => Self::Si,
        }
    }

    /// `bytes` in the friendliest unit: "512 bytes", "2.93 MB".
    pub(crate) fn size(self, bytes: u64) -> String {
        self.written(bytes, false)
    }

    /// [`Self::size`] for a line that keeps changing: a tenth below ten, whole units above.
    pub(crate) fn live_size(self, bytes: u64) -> String {
        self.written(bytes, true)
    }

    /// `human`, a size as Cmdr spells it out for a model ("≥ 2.8 MiB"), with `bytes` written the window's way.
    /// `None` when it's no size, like a date.
    pub(crate) fn instead_of(self, human: &str, bytes: u64) -> Option<String> {
        const SPELLED: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
        let (value, unit) = human.rsplit_once(' ')?;
        let (qualifier, number) = value
            .rsplit_once(' ')
            .map_or((None, value), |(first, number)| (Some(first), number));
        let is_a_size = SPELLED.contains(&unit) && number.parse::<f64>().is_ok();
        is_a_size.then(|| match qualifier {
            Some(qualifier) => format!("{qualifier} {}", self.size(bytes)),
            None => self.size(bytes),
        })
    }

    fn written(self, bytes: u64, live: bool) -> String {
        let (base, names) = match self {
            Self::Binary => (1024.0, ["KiB", "MiB", "GiB", "TiB", "PiB"]),
            Self::Si => (1000.0, ["kB", "MB", "GB", "TB", "PB"]),
        };
        let mut value = bytes as f64;
        let mut unit = None;
        for name in names {
            if value < base {
                break;
            }
            value /= base;
            unit = Some(name);
        }
        match unit {
            None if bytes == 1 => "1 byte".to_string(),
            None => format!("{bytes} bytes"), // allowed-pluralize-noun: the arm above has the one
            Some(unit) if !live => format!("{value:.2} {unit}"),
            Some(unit) if value < 10.0 => format!("{value:.1} {unit}"),
            Some(unit) => format!("{value:.0} {unit}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window's own examples (`byte-size.test.ts`).
    #[test]
    fn a_size_reads_as_in_the_window() {
        for (bytes, binary, si) in [
            (0, "0 bytes", "0 bytes"),
            (1, "1 byte", "1 byte"),
            (999, "999 bytes", "999 bytes"),
            (1_000, "1000 bytes", "1.00 kB"),
            (1_024, "1.00 KiB", "1.02 kB"),
            (3_000_000, "2.86 MiB", "3.00 MB"),
            (1_073_741_824, "1.00 GiB", "1.07 GB"),
        ] {
            assert_eq!(Units::Binary.size(bytes), binary);
            assert_eq!(Units::Si.size(bytes), si);
        }
        assert_eq!(Units::Si.live_size(1_700_000_000), "1.7 GB");
        assert_eq!(Units::Si.live_size(24_410_000_000), "24 GB");
        assert_eq!(Units::from_setting(Some("binary")), Units::Binary);
        assert_eq!(Units::from_setting(None), Units::Si);
    }

    #[test]
    fn a_text_for_a_model_is_only_replaced_when_its_a_size_and_keeps_its_doubt() {
        let instead = |human| Units::Si.instead_of(human, 3_000_000);
        assert_eq!(instead("2.9 MiB").as_deref(), Some("3.00 MB"));
        assert_eq!(instead("≥ 2.9 MiB").as_deref(), Some("≥ 3.00 MB"));
        assert_eq!(instead("~ 2.9 MiB").as_deref(), Some("~ 3.00 MB"));
        for other in ["2023-11-14", "3 matches", "≥ 3 matches", "about 3 B or so", "B"] {
            assert_eq!(instead(other), None, "{other}");
        }
    }
}
