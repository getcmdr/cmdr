//! An agent's compress leaves a protected entry out of its plan, so the archive
//! can't carry what the gate never saw inside (`host::ProtectedEntries`).

use cmdr_fs::app_path;
use cmdr_fs::app_path::PathArithmetic;

use super::*;
use crate::host::ProtectedEntries;
use crate::testing::TestOperations;
use crate::types::StartAnswers;
use cmdr_fs::volume::InMemoryVolume;

/// Protects any entry named `.ssh` or `secret.key`.
struct ProtectsCredentials;

impl ProtectedEntries for ProtectsCredentials {
    fn is_protected(&self, path: &AppPath, _is_directory: bool) -> bool {
        path.file_name()
            .is_some_and(|name| matches!(&*name.wire(), ".ssh" | "secret.key"))
    }
}

async fn plan_with(answers: Option<StartAnswers>) -> (FreshPlan, Arc<WriteOperationState>) {
    let engine = TestOperations::with(|builder| builder.protected_entries(Arc::new(ProtectsCredentials)));
    let source = InMemoryVolume::new("src");
    for dir in [app_path!("/proj"), app_path!("/proj/.ssh"), app_path!("/proj/notes")] {
        source.create_directory(dir).await.expect("mkdir");
    }
    for file in [
        app_path!("/proj/a.txt"),
        app_path!("/proj/.ssh/id"),
        app_path!("/proj/notes/secret.key"),
    ] {
        source.create_file(file, b"x").await.expect("a file");
    }
    let source: Arc<dyn Volume> = Arc::new(source);
    let state = Arc::new(
        engine
            .new_operation_state(Duration::ZERO)
            .answering(answers)
            .leaving_out_protected(),
    );
    let plan = plan_sources_with_context(
        &source,
        &[app_path!("/proj").to_owned()],
        ConflictResolution::Skip,
        &state,
        None,
        None,
    )
    .await;
    let Ok(plan) = plan else { panic!("a plan") };
    (plan, state)
}

fn names(plan: &FreshPlan) -> Vec<&str> {
    plan.entries.iter().map(|entry| entry.name.as_str()).collect()
}

#[tokio::test]
async fn an_agents_compress_plans_no_protected_entry_and_names_each() {
    let (plan, state) = plan_with(Some(StartAnswers::skipping_clashes())).await;

    let planned = names(&plan);
    assert!(planned.contains(&"proj/a.txt"), "{planned:?}");
    assert!(planned.contains(&"proj/notes/"), "{planned:?}");
    assert!(
        planned
            .iter()
            .all(|name| !name.contains(".ssh") && !name.contains("secret.key")),
        "❌ nothing protected is packed: {planned:?}"
    );
    let skipped = state.skips.snapshot();
    let paths: Vec<&str> = skipped.items.iter().map(|item| item.path.as_str()).collect();
    assert_eq!(paths, vec!["/proj/.ssh", "/proj/notes/secret.key"]);
    assert!(skipped.items.iter().all(|item| item.reason == SkipCause::Protected));
}

#[tokio::test]
async fn a_persons_compress_still_packs_everything() {
    let (plan, state) = plan_with(None).await;

    let planned = names(&plan);
    assert!(planned.contains(&"proj/.ssh/id"), "{planned:?}");
    assert!(planned.contains(&"proj/notes/secret.key"), "{planned:?}");
    assert_eq!(state.skips.snapshot().total, 0);
}
