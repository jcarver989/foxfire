use clap::{Parser, error::Error};
use foxfire_relay::Cli;
use std::iter::once;

#[test]
fn serve_defaults_to_a_local_workspace_without_an_agent() -> Result<(), Error> {
    let Cli::Serve(config) = Cli::try_parse_from(["relay", "serve"])? else { panic!("expected serve") };
    assert_eq!(config.listen.to_string(), "127.0.0.1:7777");
    assert_eq!(config.agent, Vec::<String>::new());
    assert!(!config.events);
    Ok(())
}

#[test]
fn serve_keeps_repeated_options_separate_from_agent_arguments() -> Result<(), Error> {
    let args = "relay serve --allow-origin https://a --allow-origin https://b --events \
                --events-message-meta first --events-message-meta second -- aether acp --listen other";
    let Cli::Serve(config) = Cli::try_parse_from(args.split_whitespace())? else { panic!("expected serve") };
    assert_eq!(config.allow_origin, ["https://a", "https://b"]);
    assert_eq!(config.events_message_meta, ["first", "second"]);
    assert!(config.events);
    assert_eq!(config.agent, ["aether", "acp", "--listen", "other"]);
    Ok(())
}

#[test]
fn rejects_invalid_invocations() {
    for args in [
        &[][..],
        &["--", "agent"],
        &["stdio", "--", "agent"],
        &["serve", "agent"],
        &["serve", "--events"],
        &["serve", "--events", "--"],
        &["serve", "--events", "-", "--", "agent"],
        &["serve", "--events-message-meta", "key", "--", "agent"],
        &["serve", "--events", "--events-message-meta", "", "--", "agent"],
        &["serve", "--transcripts", "full", "--", "agent"],
        &["--blocks-only"],
        &["serve", "--blocks-only"],
    ] {
        assert!(Cli::try_parse_from(once("relay").chain(args.iter().copied())).is_err(), "{args:?}");
    }
}
