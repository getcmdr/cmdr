//! What a caller working under a grant was given, asked by the app-path text tools speak.
//!
//! The rules are `cmdr-grants`'; which volume a path is on is the host's knowledge, so the host answers
//! both together. A tool that names places it wasn't handed asks here about each one.

/// The places one call's caller was given. Every answer goes by name: nothing is looked at.
pub trait GrantedGround: Send + Sync + std::fmt::Debug {
    /// Whether the place at `path`, absolute and with its links followed, is inside. `false` for text
    /// that names no place.
    fn holds(&self, path: &str) -> bool;

    /// Whether `path` is a folder above something inside, though not inside itself.
    fn leads_inside(&self, path: &str) -> bool;

    /// The outermost folders inside on the live volume `volume_id`: where a read of the whole volume
    /// starts. Empty when nothing on it is inside, and for a volume nobody has, alike.
    fn roots_on(&self, volume_id: &str) -> Vec<String>;

    /// Whether a folder the grant leaves out sits somewhere below `path`, so a number that adds up what's
    /// below, or is made from it, speaks of ground outside. `true` for text that names no place.
    fn leaves_out_below(&self, path: &str) -> bool;

    /// The folders of the volume `volume_id` that hold ground outside: each one above a folder the grant leaves
    /// out, and each one above the outermost folders inside.
    fn holding_ground_outside(&self, volume_id: &str) -> Vec<String>;
}
