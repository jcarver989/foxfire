use clap::Parser;
use clap::error::{Error, ErrorKind};
use foxfire_relay::Cli;

#[test]
fn blocks_mode_is_exclusive() -> Result<(), Error> {
    let blocks = Cli::try_parse_from(["relay", "--blocks-only", "--cwd", "."])?;
    assert!(blocks.blocks_only && blocks.agent.is_empty() && blocks.listen.ip().is_loopback());
    assert!(Cli::try_parse_from(["relay", "--blocks-only", "--", "agent"]).is_err());
    assert!(Cli::try_parse_from(["relay", "--blocks-only", "--events", "-"]).is_err());
    assert!(Cli::try_parse_from(["relay"]).is_err());
    assert!(Cli::try_parse_from(["relay", "validate"])?.command.is_some());
    Ok(())
}

#[test]
fn message_metadata_is_reported_only_with_events() -> Result<(), Error> {
    let reporting = ["foxfire-relay", "--events", "-", "--events-message-meta", "app/prompt,app/origin", "--", "agent"];
    assert_eq!(Cli::try_parse_from(reporting)?.events_message_meta, ["app/prompt", "app/origin"]);

    let silent = ["foxfire-relay", "--events-message-meta", "app/prompt", "--", "agent"];
    assert_eq!(Cli::try_parse_from(silent).err().map(|error| error.kind()), Some(ErrorKind::MissingRequiredArgument));
    Ok(())
}
