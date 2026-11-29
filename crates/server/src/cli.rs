//! Command line of `vjump-manager` (FR-BE-CFG-1): `serve`, and thin clients of the loopback
//! control port (`comfy start|stop|restart|status`, `downloads import <url>`).

use clap::{Parser, Subcommand};

use crate::{build_info, client::Call};

/// `vjump-manager --version`: `1.0.2 (<commit>)`, printed after the program name by clap.
fn version() -> String {
    let build = build_info();
    format!("{} ({})", build.version, build.commit)
}

/// The Resource Manager of the vjumpkung ComfyUI image.
#[derive(Debug, Parser)]
#[command(name = "vjump-manager", version = version())]
pub struct Cli {
    /// What to run.
    #[command(subcommand)]
    pub command: Command,
}

/// Top-level commands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run the manager server (public UI/API listener and loopback control listener).
    Serve,
    /// Control the ComfyUI runtime through the loopback control port.
    Comfy {
        /// The runtime action.
        #[command(subcommand)]
        action: ComfyAction,
    },
    /// Manage downloads through the loopback control port.
    Downloads {
        /// The downloads action.
        #[command(subcommand)]
        action: DownloadsAction,
    },
}

/// `vjump-manager comfy <action>`.
#[derive(Debug, Clone, Copy, Subcommand)]
pub enum ComfyAction {
    /// Start ComfyUI.
    Start,
    /// Stop ComfyUI.
    Stop,
    /// Restart ComfyUI.
    Restart,
    /// Print the runtime status.
    Status,
}

/// `vjump-manager downloads <action>`.
#[derive(Debug, Subcommand)]
pub enum DownloadsAction {
    /// Import the resource list at a URL.
    Import {
        /// URL of a resource list JSON document.
        url: String,
    },
}

impl Command {
    /// The control-port call a client command makes, or `None` for `serve`.
    pub fn client_call(&self) -> Option<Call> {
        match self {
            Command::Serve => None,
            Command::Comfy { action } => Some(match action {
                ComfyAction::Start => Call::RuntimeStart,
                ComfyAction::Stop => Call::RuntimeStop,
                ComfyAction::Restart => Call::RuntimeRestart,
                ComfyAction::Status => Call::RuntimeStatus,
            }),
            Command::Downloads {
                action: DownloadsAction::Import { url },
            } => Some(Call::DownloadsImport { url: url.clone() }),
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::{CommandFactory, error::ErrorKind};

    use super::*;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once("vjump-manager").chain(args.iter().copied()))
    }

    #[test]
    fn version_prints_name_version_and_commit() {
        let build = build_info();
        let error = parse(&["--version"]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::DisplayVersion);
        assert_eq!(
            error.to_string().trim(),
            format!("vjump-manager {} ({})", build.version, build.commit)
        );
        assert_eq!(
            Cli::command().render_version().trim(),
            error.to_string().trim()
        );
    }

    #[test]
    fn serve_is_not_a_client_command() {
        let cli = parse(&["serve"]).unwrap();
        assert!(matches!(cli.command, Command::Serve));
        assert!(cli.command.client_call().is_none());
    }

    #[test]
    fn comfy_actions_map_to_runtime_calls() {
        for (action, expected) in [
            ("start", Call::RuntimeStart),
            ("stop", Call::RuntimeStop),
            ("restart", Call::RuntimeRestart),
            ("status", Call::RuntimeStatus),
        ] {
            let cli = parse(&["comfy", action]).unwrap();
            assert_eq!(cli.command.client_call(), Some(expected), "{action}");
        }
    }

    #[test]
    fn downloads_import_carries_the_url() {
        let cli = parse(&["downloads", "import", "https://example.test/list.json"]).unwrap();
        assert_eq!(
            cli.command.client_call(),
            Some(Call::DownloadsImport {
                url: "https://example.test/list.json".to_owned()
            })
        );
    }

    #[test]
    fn usage_errors_are_rejected() {
        for args in [
            &[][..],
            &["comfy"],
            &["comfy", "explode"],
            &["downloads", "import"],
            &["unknown"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
