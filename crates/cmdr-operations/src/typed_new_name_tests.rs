//! A new name a person typed is read through the literal door (`wire_paths::typed_child`): a
//! pasted escape-range character lands as the character it is, ❌ never as a live escape naming
//! another byte (`escape.rs::push_literal`'s rule).

use std::sync::Arc;

use cmdr_fs::app_path;
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::types::Initiator;

use super::Operations;
use super::host::testing::{FakeVolumes, RecordingEngineEvents};

const TYPED: &str = "x\u{10FEE9}";

fn engine_over(volume: &Arc<InMemoryVolume>) -> Operations {
    let volumes = Arc::new(FakeVolumes::default());
    volumes.register("mem", Arc::clone(volume) as Arc<dyn Volume>);
    Operations::builder(volumes as _, Arc::new(RecordingEngineEvents::default())).build()
}

/// The names `/` holds, each as its volume's native text (`None` for one that isn't text).
async fn native_names(volume: &InMemoryVolume) -> Vec<Option<String>> {
    let namer = volume.namer();
    volume
        .list_directory(app_path!("/"), None)
        .await
        .expect("the root lists")
        .iter()
        .map(|entry| entry.name.native_text_in(namer).map(std::borrow::Cow::into_owned))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pasted_escape_range_character_in_a_new_folder_name_lands_literally() {
    let volume = Arc::new(InMemoryVolume::new("mem"));
    let engine = engine_over(&volume);
    engine
        .create_directory_managed(
            Some("mem".to_string()),
            app_path!("/").to_owned(),
            TYPED.to_string(),
            Initiator::User,
        )
        .await
        .expect("mkdir");
    assert_eq!(native_names(&volume).await, vec![Some(TYPED.to_string())]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pasted_escape_range_character_in_a_new_file_name_lands_literally() {
    let volume = Arc::new(InMemoryVolume::new("mem"));
    let engine = engine_over(&volume);
    engine
        .create_file_managed(
            Some("mem".to_string()),
            app_path!("/").to_owned(),
            TYPED.to_string(),
            Initiator::User,
        )
        .await
        .expect("mkfile");
    assert_eq!(native_names(&volume).await, vec![Some(TYPED.to_string())]);
}
