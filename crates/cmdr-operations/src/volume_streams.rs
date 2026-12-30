//! What a delete asks about another program's data streams on a volume's file, for an operation that
//! copied the file through the volume engine or brings it home (`stream_losses.rs` has the rule).
//! ❗ Apart from it, since the operation's state holds what that one keeps.

use std::io;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::metadata::MetadataClasses;
use cmdr_fs::volume::Volume;

use super::state::WriteOperationState;
use super::stream_losses::Dropped;

/// Whether a move from `source` to `destination` through the volume engine leaves streams behind that
/// an original may hold, so each has to be asked. ❌ Never on macOS and Linux, whose disks report none.
pub(crate) fn leaves_streams_behind(source: &dyn Volume, destination: &dyn Volume) -> bool {
    let at_risk = destination
        .metadata_caps()
        .file_classes_at_risk_from(source.metadata_caps());
    at_risk.contains(MetadataClasses::OTHER_STREAMS)
}

/// `DestinationStreams::would_lose` for a move that [`leaves_streams_behind`]: whether deleting the
/// file or folder at `original` on `source`, by its own streams right now, loses something for good.
/// ❗ Any doubt is a yes, and so is a stop, which the caller asks about next.
pub(crate) async fn would_lose_on_volume(state: &WriteOperationState, source: &dyn Volume, original: &AppPath) -> bool {
    let Some(native) = crate::wire_paths::local_file(source, original) else {
        return true;
    };
    let ask = state.destination_streams.asks(Dropped::OtherPrograms);
    match state.unless_stopped(move || ask(&native)).await {
        Some(Ok(holds)) => holds,
        Some(Err(error)) => error.kind() != io::ErrorKind::NotFound,
        None => true,
    }
}

/// Whether the file or link at `copy`, which an undo is about to delete since `kept` stands, holds a
/// stream `kept` lacks (#2423): none is anywhere else then. ❗ Any doubt is a yes, but a `copy` that's
/// gone holds none. Asked only of a Windows disk that keeps streams.
pub(crate) async fn holds_more_streams(
    state: &WriteOperationState,
    copy: (&dyn Volume, &AppPath),
    kept: (&dyn Volume, &AppPath),
) -> bool {
    if !copy.0.metadata_caps().reports.contains(MetadataClasses::OTHER_STREAMS) {
        return false;
    }
    let Some(native) = crate::wire_paths::local_file(copy.0, copy.1) else {
        return true;
    };
    let twin = crate::wire_paths::local_file(kept.0, kept.1);
    // Off this computer the attributes went along where there's a place for them, and nothing else did.
    let keeps_attributes = kept.0.metadata_caps().stores.contains(MetadataClasses::XATTRS);
    let dropped = match twin.is_none() && keeps_attributes {
        true => Dropped::OtherPrograms,
        false => Dropped::All,
    };
    let ask = state.destination_streams.asks(dropped);
    let wears_all = state.destination_streams.compares();
    let look = move || match ask(&native) {
        Ok(false) => false,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Ok(true) | Err(_) => !twin.is_some_and(|twin| wears_all(&twin, &native)),
    };
    // ❌ Not cut short by a stop: a file that's home by then is finished.
    let asked = state.scope().host().runtime().spawn_blocking(look).await;
    asked.unwrap_or(true)
}
