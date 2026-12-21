//! Which edition this binary is. The local edition is the package built
//! without the `network` feature: it cannot sync or publish.

/// Appended to `wi setup` and printed by the status commands of the local
/// edition.
pub(crate) const LOCAL_EDITION_LINE: &str =
    "Local edition: notes stay on this device; this build cannot sync or publish.";

/// The `network` detail of `wi doctor` in the local edition.
pub(crate) const LOCAL_EDITION_DOCTOR: &str =
    "Local edition: this build cannot send notes anywhere.";

/// What `wi --version` prints after the program name.
#[cfg(feature = "network")]
pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");
#[cfg(not(feature = "network"))]
pub(crate) const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), " (local edition)");
