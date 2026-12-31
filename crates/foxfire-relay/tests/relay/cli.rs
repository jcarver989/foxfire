use clap::Parser;
use clap::error::Error;
use foxfire_relay::{Cli, Command, Transcripts};
use std::path::Path;

#[test]
fn serve_preserves_agent_arguments_and_blocks_options() -> Result<(), Error> {
    let cli = Cli::try_parse_from([
        "relay",
        "serve",
        "--cwd",
        ".",
        "--listen",
        "127.0.0.1:9000",
        "--allow-origin",
        "https://example.com",
        "--allow-origin",
        "https://other.example",
        "--transcripts",
        "full",
        "--",
        "aether",
        "acp",
        "--listen",
        "other",
    ])?;
    let Some(Command::Serve { options, agent, events, transcripts, .. }) = cli.command else {
        panic!("expected serve");
    };
    assert_eq!(options.cwd.as_deref(), Some(Path::new(".")));
    assert_eq!(options.listen.to_string(), "127.0.0.1:9000");
    assert!(events.is_none());
    assert_eq!(options.allow_origin, ["https://example.com", "https://other.example"]);
    assert_eq!(transcripts, Transcripts::Full);
    assert_eq!(agent, ["aether", "acp", "--listen", "other"]);
    Ok(())
}

#[test]
fn serve_requires_a_separate_agent_command() -> Result<(), Error> {
    Cli::try_parse_from(["relay", "serve", "--cwd", ".", "--", "aether", "acp"])?;
    assert!(Cli::try_parse_from(["relay", "serve"]).is_err());
    assert!(Cli::try_parse_from(["relay", "serve", "--"]).is_err());
    assert!(Cli::try_parse_from(["relay", "serve", "aether", "acp"]).is_err());
    assert!(Cli::try_parse_from(["relay", "serve", "--blocks-only", "--", "agent"]).is_err());
    let cli = Cli::try_parse_from(["relay", "serve", "--events", "-", "--", "agent"])?;
    assert!(matches!(cli.command, Some(Command::Serve { transcripts: Transcripts::Redacted, .. })));
    assert!(Cli::try_parse_from(["relay", "--blocks-only", "serve", "--", "agent"]).is_err());
    Ok(())
}

#[test]
fn metadata_keys_require_events_and_are_nonempty() {
    assert!(Cli::try_parse_from(["relay", "serve", "--events-message-meta", "key", "--", "agent"]).is_err());
    assert!(
        Cli::try_parse_from(["relay", "serve", "--events", "-", "--events-message-meta", "", "--", "agent"]).is_err()
    );
}

#[test]
fn blocks_mode_is_exclusive() -> Result<(), Error> {
    let blocks = Cli::try_parse_from(["relay", "--blocks-only", "--cwd", "."])?;
    assert!(blocks.blocks_only && blocks.options.listen.ip().is_loopback());
    assert!(Cli::try_parse_from(["relay", "--blocks-only", "--", "agent"]).is_err());
    assert!(Cli::try_parse_from(["relay", "--blocks-only", "--events", "-"]).is_err());
    assert!(Cli::try_parse_from(["relay", "--blocks-only", "--transcripts", "full"]).is_err());
    assert!(Cli::try_parse_from(["relay", "--allow-origin", "https://example.com", "--", "agent"]).is_err());
    assert!(Cli::try_parse_from(["relay"]).is_err());
    assert!(Cli::try_parse_from(["relay", "validate"])?.command.is_some());
    Ok(())
}

#[test]
fn only_runtime_invocations_are_supported() -> Result<(), Error> {
    assert!(Cli::try_parse_from(["relay", "--", "agent"]).is_err());
    assert!(Cli::try_parse_from(["relay", "--events", "-", "--", "agent"]).is_err());
    let cli = Cli::try_parse_from(["relay", "validate", "--require-agent"])?;
    assert!(
        matches!(cli.command, Some(Command::Validate {url, require_agent:true, ..}) if url == "ws://127.0.0.1:7777/blocks/v1")
    );
    Ok(())
}
