//! A config started with answers can't carry a policy that parks on a person.

use super::super::{ConflictResolution, SpaceShortfall, VolumeCopyConfig, WriteOperationConfig};
use super::{ClashAnswer, StartAnswers};

fn answers(on_clash: ClashAnswer) -> Option<StartAnswers> {
    Some(StartAnswers {
        on_clash,
        requires_rollbackable: false,
    })
}

#[test]
fn a_volume_config_with_answers_runs_its_answers_policy_whatever_it_was_handed() {
    for handed in [
        ConflictResolution::Stop,
        ConflictResolution::Overwrite,
        ConflictResolution::OverwriteSmaller,
        ConflictResolution::OverwriteOlder,
    ] {
        let config = VolumeCopyConfig {
            conflict_resolution: handed,
            space_shortfall: SpaceShortfall::Proceed,
            preview_id: Some("preview".into()),
            pre_known_conflicts: vec!["a.txt".into()],
            answers: answers(ClashAnswer::KeepBoth),
            ..VolumeCopyConfig::default()
        }
        .held_to_its_answers();
        assert_eq!(config.conflict_resolution, ConflictResolution::Rename, "{handed:?}");
        assert_eq!(config.space_shortfall, SpaceShortfall::Refuse);
        assert_eq!(
            config.preview_id, None,
            "a dialog's preview walked without the protected check"
        );
        assert!(
            config.pre_known_conflicts.is_empty(),
            "every clash is met, so the skip list names it"
        );
    }
}

#[test]
fn a_local_config_with_answers_never_asks_finder_and_skips_on_a_clash() {
    let config = WriteOperationConfig {
        conflict_resolution: ConflictResolution::Stop,
        space_shortfall: SpaceShortfall::Proceed,
        ask_finder_to_trash: true,
        answers: answers(ClashAnswer::Skip),
        ..WriteOperationConfig::default()
    }
    .held_to_its_answers();
    assert_eq!(config.conflict_resolution, ConflictResolution::Skip);
    assert_eq!(config.space_shortfall, SpaceShortfall::Refuse);
    assert!(
        !config.ask_finder_to_trash,
        "macOS's one-time Finder prompt is a person's"
    );
}

#[test]
fn a_config_without_answers_comes_back_as_it_was() {
    let config = VolumeCopyConfig {
        conflict_resolution: ConflictResolution::Stop,
        space_shortfall: SpaceShortfall::Proceed,
        preview_id: Some("preview".into()),
        ..VolumeCopyConfig::default()
    }
    .held_to_its_answers();
    assert_eq!(config.conflict_resolution, ConflictResolution::Stop);
    assert_eq!(config.space_shortfall, SpaceShortfall::Proceed);
    assert_eq!(config.preview_id.as_deref(), Some("preview"));
}

#[test]
fn the_volume_config_carries_its_answers_into_the_local_one() {
    let local = WriteOperationConfig {
        answers: answers(ClashAnswer::Skip),
        ..WriteOperationConfig::default()
    };
    assert_eq!(VolumeCopyConfig::from(&local).answers, local.answers);
}
