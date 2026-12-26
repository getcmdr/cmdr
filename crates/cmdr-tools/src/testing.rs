//! What the app's tool cells (`apps/desktop/src-tauri/src/tool_cells/`) and its test binary reach that a build of the
//! app doesn't. Compiled only with the `testing` feature, which the app turns on through a dev-dependency.
//!
//! The modules mirror the crate's own, so a cell names a thing by the path it has here.

use std::sync::OnceLock;

use crate::from_app::FromApp;

pub use crate::*;

/// The app's own answers, for a test binary, which runs no launch.
static ANSWERS: OnceLock<fn() -> FromApp> = OnceLock::new();

/// Has the first tool that asks for the app get `answers`. Called before any test runs.
pub fn answer_with(answers: fn() -> FromApp) {
    let _ = ANSWERS.set(answers);
}

/// The answers handed over, if any were.
pub(crate) fn answers() -> Option<fn() -> FromApp> {
    ANSWERS.get().copied()
}

pub mod actions {
    pub use crate::actions::*;
    pub mod async_tools {
        pub use crate::actions::async_tools::*;
    }
    pub mod image_facts {
        pub use crate::actions::image_facts::*;
    }
    pub mod image_look {
        pub use crate::actions::image_look::*;
    }
    pub mod compare {
        pub use crate::actions::compare::*;
    }
    pub mod file_ops {
        pub use crate::actions::file_ops::*;
    }
    pub mod find_copies {
        pub use crate::actions::find_copies::*;
        pub mod answer {
            pub use crate::actions::find_copies::answer::*;
        }
        pub mod distinct {
            pub use crate::actions::find_copies::distinct::*;
        }
    }
    pub mod multi_rename {
        pub use crate::actions::multi_rename::*;
        pub mod granted {
            pub use crate::actions::multi_rename::granted::*;
        }
    }
    pub mod same_file {
        pub use crate::actions::same_file::*;
    }
    pub mod sync {
        pub use crate::actions::sync::*;
    }
}
pub mod agent_path {
    pub use crate::agent_path::*;
    pub mod scoped {
        pub use crate::agent_path::scoped::*;
    }
}
pub mod ask_plans {
    pub use crate::ask_plans::*;
}
pub mod granted {
    pub use crate::granted::*;
    pub mod window {
        pub use crate::granted::window::*;
    }
}
pub mod hosted {
    use std::sync::Arc;

    use cmdr_agent_tools::Host;
    use tauri::{AppHandle, Runtime};

    pub use crate::hosted::*;

    /// The host an app's tools run on.
    pub fn host<R: Runtime>(app: &AppHandle<R>) -> Arc<Host> {
        crate::hosted::host(app)
    }

    pub mod index_reads {
        pub use crate::hosted::index_reads::*;
    }
    pub mod operation_credit {
        pub use crate::hosted::operation_credit::*;
    }
    pub mod settled_ops {
        pub use crate::hosted::settled_ops::*;
    }
}
pub mod read {
    pub use crate::read::*;
    pub mod inspect {
        pub use crate::read::inspect::*;
        pub mod archive {
            pub use crate::read::inspect::archive::*;
        }
        pub mod archive_entries {
            pub use crate::read::inspect::archive_entries::*;
        }
        pub mod exif {
            pub use crate::read::inspect::exif::*;
        }
        pub mod find {
            pub use crate::read::inspect::find::*;
        }
        pub mod fixture {
            pub use crate::read::inspect::fixture::*;
        }
        pub mod held {
            pub use crate::read::inspect::held::*;
        }
        pub mod one_pass {
            pub use crate::read::inspect::one_pass::*;
        }
        pub mod params {
            pub use crate::read::inspect::params::*;
        }
        pub mod photo_dates {
            pub use crate::read::inspect::photo_dates::*;
        }
        pub mod place {
            pub use crate::read::inspect::place::*;
        }
        pub mod runner {
            pub use crate::read::inspect::runner::*;
        }
        pub mod text {
            pub use crate::read::inspect::text::*;
        }
        pub mod spreadsheet {
            pub use crate::read::inspect::spreadsheet::*;
        }
    }
}
pub mod registry {
    pub use crate::registry::*;
}
pub mod table {
    pub use crate::table::*;
}

/// Every tool this OS has, in table order.
pub fn table_tools() -> Vec<Tool> {
    crate::table::table_tools()
}
pub mod resources {
    pub use crate::resources::*;
    pub mod volumes {
        pub use crate::resources::volumes::*;

        /// Every volume as the switcher lists them, and whether that gave up waiting.
        pub async fn current_listing() -> (Vec<cmdr_fs::volume::LocationInfo>, bool) {
            crate::resources::volumes::current_listing().await
        }
    }
    pub mod indexing {
        pub use crate::resources::indexing::*;
    }
    pub mod logs {
        pub use crate::resources::logs::*;
    }
    pub mod read_tool {
        pub use crate::resources::read_tool::*;
    }
}
pub mod suggestions {
    pub use crate::suggestions::*;
    pub mod list {
        pub use crate::suggestions::list::*;
    }
}
