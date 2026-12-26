//! How many files a set of proven copies really is. One backup at two addresses, under two
//! spellings, or behind two hard links is one file, and counted twice it reads as "one to spare":
//! trash that one and the only backup is gone. `crates/cmdr-tools/src/actions/same_file.rs` judges each pair.

use serde::Serialize;
use tokio_util::sync::CancellationToken;

use super::super::same_file::{Place, Sameness, sameness};
use cmdr_agent_tools::place::VolumeFacts;
use cmdr_fs::location::Location;

/// One copy: a file proven apart from every other row's.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopyRow {
    #[serde(flatten)]
    pub location: Location,
    /// This same file at other paths.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub same_file: Vec<Location>,
    /// Places that hold the bytes too, and may be this same file.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub maybe_same_file: Vec<Location>,
}

/// Every place with the original's bytes, sorted by what each is worth.
pub struct Sorted {
    pub copies: Vec<CopyRow>,
    /// The original itself at another path.
    pub same_file: Vec<Location>,
    /// Perhaps the original itself.
    pub maybe_same_file: Vec<Location>,
}

/// Sorts `copies`, each proven byte-identical, into distinct files. `itself` and `maybe_itself` are
/// the places already judged to be, or perhaps be, the original: a copy that's one file with one of
/// those is worth no more than it is.
pub async fn sort_out(
    facts: &VolumeFacts,
    itself: Vec<Place>,
    maybe_itself: Vec<Place>,
    mut copies: Vec<Place>,
    stop: &CancellationToken,
) -> Sorted {
    let judge = Judge { facts, stop };
    // The order the rows come out in, whichever comparison ended first.
    copies.sort_by(|a, b| key(&a.location).cmp(&key(&b.location)));
    copies.dedup_by(|a, b| a.location == b.location);

    let (mut same_file, mut maybe_same_file) = (places(&itself), places(&maybe_itself));
    let mut rows: Vec<(File, Vec<Location>)> = Vec::new();
    for file in judge.files(copies).await {
        match judge.between(&itself, &file).await {
            Tie::Same => {
                same_file.extend(places(&file));
                continue;
            }
            Tie::Maybe => {
                maybe_same_file.extend(places(&file));
                continue;
            }
            Tie::Apart => {}
        }
        if judge.between(&maybe_itself, &file).await == Tie::Same {
            maybe_same_file.extend(places(&file));
            continue;
        }
        let mut twin = None;
        for (at, (row, _)) in rows.iter().enumerate() {
            if judge.between(row, &file).await != Tie::Apart {
                twin = Some(at);
                break;
            }
        }
        match twin {
            Some(at) => rows[at].1.extend(places(&file)),
            None => rows.push((file, Vec::new())),
        }
    }
    for list in [&mut same_file, &mut maybe_same_file] {
        list.sort_by(|a, b| key(a).cmp(&key(b)));
    }
    let copies = rows
        .into_iter()
        .filter_map(|(file, maybe_same_file)| {
            let mut paths = places(&file).into_iter();
            Some(CopyRow {
                location: paths.next()?,
                same_file: paths.collect(),
                maybe_same_file,
            })
        })
        .collect();
    Sorted {
        copies,
        same_file,
        maybe_same_file,
    }
}

/// The places proven to be one file.
type File = Vec<Place>;

/// How two groups of places stand.
#[derive(PartialEq, Eq)]
enum Tie {
    Same,
    /// Nothing tells, a volume that didn't answer included.
    Maybe,
    Apart,
}

struct Judge<'a> {
    facts: &'a VolumeFacts,
    stop: &'a CancellationToken,
}

impl Judge<'_> {
    /// `copies` as files: a place joins every file it's proven to be, which makes them one.
    async fn files(&self, copies: Vec<Place>) -> Vec<File> {
        let mut files: Vec<File> = Vec::new();
        for place in copies {
            let mut own = vec![place];
            let mut others = Vec::new();
            for file in files {
                if self.between(&file, &own[..1]).await == Tie::Same {
                    own.extend(file);
                } else {
                    others.push(file);
                }
            }
            own.sort_by(|a, b| key(&a.location).cmp(&key(&b.location)));
            others.push(own);
            files = others;
        }
        files.sort_by(|a, b| {
            a.first()
                .map(|p| key(&p.location))
                .cmp(&b.first().map(|p| key(&p.location)))
        });
        files
    }

    /// The closest tie any pair across the two groups has.
    async fn between(&self, group: &[Place], other: &[Place]) -> Tie {
        let mut tie = Tie::Apart;
        for a in group {
            for b in other {
                match sameness(self.facts, a, b, self.stop).await {
                    Sameness::Itself | Sameness::SameFile => return Tie::Same,
                    Sameness::Maybe | Sameness::Silent => tie = Tie::Maybe,
                    Sameness::Distinct => {}
                }
            }
        }
        tie
    }
}

fn key(location: &Location) -> (&str, &str) {
    (&location.volume_id, &location.path)
}

fn places(file: &[Place]) -> Vec<Location> {
    file.iter().map(|place| place.location.clone()).collect()
}
