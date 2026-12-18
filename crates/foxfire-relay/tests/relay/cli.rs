use clap::Parser;
use clap::error::{Error, ErrorKind};
use foxfire_relay::Cli;

#[test]
fn message_metadata_is_reported_only_with_events() -> Result<(), Error> {
    let reporting = ["foxfire-relay", "--events", "-", "--events-message-meta", "app/prompt,app/origin", "--", "agent"];
    assert_eq!(Cli::try_parse_from(reporting)?.events_message_meta, ["app/prompt", "app/origin"]);

    let silent = ["foxfire-relay", "--events-message-meta", "app/prompt", "--", "agent"];
    assert_eq!(Cli::try_parse_from(silent).err().map(|error| error.kind()), Some(ErrorKind::MissingRequiredArgument));
    Ok(())
}
