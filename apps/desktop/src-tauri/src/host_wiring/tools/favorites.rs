//! The favorites store and its gate, for the `favorites` tool and `cmdr://state`.

use futures_util::future::FutureExt;

use crate::favorite_gate::{self, AddFavoriteError};
use crate::tools::from_app::{CantAddFavorite, FavoriteRow, Favorites};

pub(super) fn answers() -> Favorites {
    Favorites {
        list,
        add: |path, name| add(path, name).boxed(),
        rename: |id, name| favorite_gate::rename_favorite(id, name).boxed(),
        remove: |id| favorite_gate::remove_favorite(id).boxed(),
        reorder: |ids| favorite_gate::reorder_favorites(ids).boxed(),
    }
}

fn list() -> Vec<FavoriteRow> {
    crate::favorites::store::list()
        .into_iter()
        .map(|favorite| FavoriteRow {
            id: favorite.id,
            name: favorite.name,
            path: favorite.path,
            volume: favorite.volume,
        })
        .collect()
}

async fn add(path: String, name: Option<String>) -> Result<(), CantAddFavorite> {
    favorite_gate::add_favorite(path, name).await.map_err(|e| match e {
        AddFavoriteError::NotAPlace => CantAddFavorite::NotAPlace,
        AddFavoriteError::PlaceNotConnected => CantAddFavorite::PlaceNotConnected,
        other @ (AddFavoriteError::TimedOut | AddFavoriteError::Unexpected { .. }) => {
            CantAddFavorite::Other(other.to_string())
        }
    })
}
