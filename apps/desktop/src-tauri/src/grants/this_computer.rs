//! What a grant's places are on this computer: the facts `cmdr_agent_tools::granted` judges on, read
//! from the running app.

use std::sync::Arc;

use cmdr_agent_tools::granted::{Ground, HostFacts, KnownFolders, carve_outs, lent_folders, read_ground, this_os};
use cmdr_agent_tools::place::VolumeFacts;
use cmdr_grants::HostPlaces;

/// [`read_ground`] for this computer. `None` when there's no home to speak of, or while the Full
/// Disk Access question is open: following `~/Documents` to see whether it's a link would answer it.
#[allow(dead_code, reason = "the grant book (G6a) builds the first scope outside tests")]
pub(crate) fn read_this_computer(
    volumes: &VolumeFacts,
    walkable: &dyn Fn(&str) -> bool,
) -> Option<(Arc<HostPlaces>, Arc<Ground>)> {
    if crate::fda_gate::is_fda_pending_runtime() {
        return None;
    }
    let os = this_os();
    let home = dirs::home_dir()?;
    let known = KnownFolders {
        desktop: dirs::desktop_dir(),
        documents: dirs::document_dir(),
        downloads: dirs::download_dir(),
        pictures: dirs::picture_dir(),
        videos: dirs::video_dir(),
        music: dirs::audio_dir(),
    };
    read_ground(HostFacts {
        volumes,
        walkable,
        mounts: cmdr_local::mounts::list(),
        lent: lent_folders(os, &home, known),
        carve_outs: carve_outs(os, &home),
        home,
    })
}

#[cfg(all(test, unix))] // The disk is registered at `/`.
mod tests {
    use super::*;
    use std::path::Path;

    use cmdr_agent_tools::place::{IndexSources, VolumeFact, VolumeKind};
    use cmdr_fs::volume::root_volume_id;

    #[test]
    fn this_computer_has_a_ground_of_its_own() {
        let volumes = VolumeFacts {
            volumes: vec![VolumeFact {
                id: "root".into(),
                name: "root".into(),
                kind: VolumeKind::Local,
                root: Path::new("/").to_string_lossy().into_owned(),
                live: true,
                connection_state: None,
                earlier_roots: Vec::new(),
                index: IndexSources::none("root"),
                share: None,
            }],
            mount_areas: Vec::new(),
        };
        let (_, ground) = read_this_computer(&volumes, &|_| true).expect("a home and a mount table");
        let home = dirs::home_dir()
            .and_then(|home| home.canonicalize().ok())
            .expect("a home");
        assert_eq!(
            ground.volume_at(&home.join("x")).expect("a place").0.volume,
            root_volume_id()
        );
    }
}
