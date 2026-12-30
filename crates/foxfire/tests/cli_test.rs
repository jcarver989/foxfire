use std::io::{self, Write};
use std::process::{Command, Output, Stdio};

#[test]
fn help_preserves_tui_options_and_separate_language_server_parser() -> io::Result<()> {
    let output = foxfire().arg("--help").output()?;
    assert!(output.status.success());
    let help = String::from_utf8_lossy(&output.stdout);
    for option in ["--agent", "aether acp", "--log-dir", "--runtime", "FOXFIRE_RUNTIME", "api", "block", "attach"] {
        assert!(help.contains(option), "missing {option}: {help}");
    }
    let output = foxfire().args(["lspd", "--help"]).output()?;
    assert!(output.status.success());
    assert!(!String::from_utf8_lossy(&output.stdout).contains("FOXFIRE_RUNTIME"));
    Ok(())
}

#[test]
fn runtime_commands_require_an_endpoint_and_prefer_flags_over_environment() -> io::Result<()> {
    for args in [["api", "list", "--json"], ["block", "list", "--json"]] {
        let output = foxfire().args(args).output()?;
        assert_failure(&output, "--runtime URL or FOXFIRE_RUNTIME");
    }
    let output = foxfire().env("FOXFIRE_RUNTIME", "not-a-url").args(["block", "list"]).output()?;
    assert_failure(&output, "invalid runtime WebSocket URL");
    let output = foxfire().env("FOXFIRE_RUNTIME", "").args(["api", "list", "--runtime", "not-a-url"]).output()?;
    assert_failure(&output, "invalid runtime WebSocket URL");
    Ok(())
}

#[test]
fn attach_requires_a_runtime_and_never_falls_back_to_an_agent() -> io::Result<()> {
    let output = foxfire().args(["--agent", "missing-agent", "attach"]).output()?;
    assert_failure(&output, "--runtime URL or FOXFIRE_RUNTIME");
    let output = foxfire().env("FOXFIRE_RUNTIME", "not-a-url").arg("attach").output()?;
    assert_failure(&output, "invalid runtime WebSocket URL");
    let output = foxfire().env("FOXFIRE_RUNTIME", "").args(["attach", "--runtime", "not-a-url"]).output()?;
    assert_failure(&output, "invalid runtime WebSocket URL");
    Ok(())
}

#[test]
fn json_arguments_and_stdin_are_parsed_before_connecting() -> io::Result<()> {
    let output = foxfire().args(["block", "create", "example.tree", "{"]).output()?;
    assert_failure(&output, "invalid value");
    let id = "00000000000000000000000000000001:00000000000000000000000000000002";
    for (input, expected) in [("{\n  \"path\": \"src\"\n}", "FOXFIRE_RUNTIME"), ("{} {}", "trailing characters")] {
        let mut child = foxfire()
            .args(["block", "call", id, "select", "-", "--json"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        child.stdin.take().ok_or_else(|| io::Error::other("missing stdin"))?.write_all(input.as_bytes())?;
        assert_failure(&child.wait_with_output()?, expected);
    }
    Ok(())
}

fn foxfire() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_foxfire"));
    command.env_remove("FOXFIRE_RUNTIME");
    command
}

fn assert_failure(output: &Output, expected: &str) {
    assert!(!output.status.success());
    assert_eq!(output.stdout, [] as [u8; 0]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(expected), "expected {expected}: {stderr}");
}
