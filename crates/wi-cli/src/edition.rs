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

/// The local edition answers its network commands before a vault is
/// opened: the status commands print the edition line, the others refuse.
/// `None` for every other command.
#[cfg(not(feature = "network"))]
pub(crate) fn answer(command: &super::args::Command) -> Option<anyhow::Result<super::Output>> {
    use super::args::Command;
    use super::publish_cmd::{NotionCommand, PublishCommand};
    use super::sync_cmd::SyncCommand;
    use serde_json::json;
    let status = |json| {
        Some(Ok(super::Output {
            human: LOCAL_EDITION_LINE.into(),
            json,
        }))
    };
    match command {
        Command::Sync {
            command: Some(SyncCommand::Status),
        } => status(json!({"local_only": true, "local_edition": true})),
        Command::Publish {
            command:
                PublishCommand::Notion {
                    command: Some(NotionCommand::Status),
                },
        } => status(json!({"configured": false, "local_only": true, "local_edition": true})),
        Command::Sync { .. } | Command::Publish { .. } => Some(Err(wi_store::StoreError::Invalid(
            wi_store::LOCAL_EDITION_REFUSAL.into(),
        )
        .into())),
        _ => None,
    }
}
