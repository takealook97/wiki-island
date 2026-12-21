//! Explicit and background publication of committed notes into a
//! read-only Notion view. No capture, search, read or MCP path reaches this
//! module. State lives in this device's data directory only, so only the
//! device where publishing was set up ever publishes. The local edition
//! (built without `network`) keeps the commands and answers them with one
//! sentence.
use clap::Subcommand;

#[cfg(feature = "network")]
mod notion;
#[cfg(feature = "network")]
pub(crate) use notion::{configured, run, start};

#[derive(Subcommand)]
pub(crate) enum PublishCommand {
    /// Publish committed notes as a read-only Notion view.
    Notion {
        #[command(subcommand)]
        command: Option<NotionCommand>,
    },
}

#[derive(Subcommand)]
pub(crate) enum NotionCommand {
    /// Choose the parent page and store the integration token in the keychain.
    /// The token is read from standard input or a hidden prompt.
    Setup {
        /// Notion page URL or page id that will hold the published pages.
        #[arg(long)]
        parent: String,
    },
    /// Show publishing state without contacting Notion.
    Status,
}

#[cfg(not(feature = "network"))]
pub(crate) use local_edition::{configured, run, start};

/// The local edition: publishing commands answer with one sentence and
/// nothing is ever configured or started.
#[cfg(not(feature = "network"))]
mod local_edition {
    use anyhow::Result;
    use serde_json::json;
    use wi_store::Vault;

    use super::super::{Output, Session};
    use super::{NotionCommand, PublishCommand};

    /// Never constructed: the local edition starts no publisher.
    pub(crate) enum PublishHandle {}

    impl PublishHandle {
        pub(crate) fn stop(self) {
            match self {}
        }
    }

    pub(crate) fn run(_vault: &Session, command: PublishCommand) -> Result<Output> {
        let PublishCommand::Notion { command } = command;
        match command {
            Some(NotionCommand::Status) => Ok(Output {
                human: super::super::edition::LOCAL_EDITION_LINE.into(),
                json: json!({
                    "configured": false,
                    "local_only": true,
                    "local_edition": true,
                }),
            }),
            Some(NotionCommand::Setup { .. }) | None => {
                Err(wi_store::StoreError::Invalid(wi_store::LOCAL_EDITION_REFUSAL.into()).into())
            }
        }
    }

    pub(crate) fn configured(_vault: &Vault) -> Result<Option<String>> {
        Ok(None)
    }

    pub(crate) fn start(_vault: &Vault) -> Result<Option<PublishHandle>> {
        Ok(None)
    }
}
