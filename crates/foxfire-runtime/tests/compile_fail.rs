#![cfg(all(feature = "authoring", feature = "host", not(target_arch = "wasm32")))]
#![allow(unexpected_cfgs)]

use std::env::consts::EXE_SUFFIX;
use std::io;
use std::io::Write;
use std::path::Path;
use std::process::Command;

use serde_json::Value;
use tempfile::NamedTempFile;

#[cfg(ui)]
#[allow(dead_code)]
mod ui {
    include!(env!("FOXFIRE_UI"));
}

const CONTROL: &str = include_str!("ui/mod.rs");

#[test]
fn authoring_diagnostics() -> io::Result<()> {
    check(CONTROL, "")?;
    for (method, expected) in [
        ("fn save() -> Result<(), Rejected>; fn save(value: u32) -> Result<(), Rejected>;", "save(value"),
        (
            r#"fn save() -> Result<(), Rejected>; #[method(name = "save")] fn store() -> Result<(), Rejected>;"#,
            "\"save\"",
        ),
        (r#"#[method(name = " ")] fn save() -> Result<(), Rejected>;"#, "\" \""),
        (r#"#[method(name = "a", name = "b")] fn save() -> Result<(), Rejected>;"#, "name = \"b\""),
        (r#"#[method(name = "a")] #[method()] fn save() -> Result<(), Rejected>;"#, "method()"),
        (r#"#[method(alias = "a")] fn save() -> Result<(), Rejected>;"#, "alias"),
        ("fn save(line_number: u32, line__number: u32) -> Result<(), Rejected>;", "line__number"),
        ("fn read_value() -> Result<(), Rejected>; fn read__value() -> Result<(), Rejected>;", "read__value"),
        ("fn watch() -> Result<(), Rejected>;", "watch"),
        (r#"#[method(name = "observe")] fn watch() -> Result<(), Rejected>;"#, "watch"),
        ("fn update(&self) -> Result<(), Rejected>;", "self"),
        ("fn update<T>(value: T) -> Result<(), Rejected>;", "<T>"),
        ("fn update(value: &str) -> Result<(), Rejected>;", "&str"),
        ("fn update(_: u32) -> Result<(), Rejected>;", "_:"),
        ("fn update(cx: Context<Actor>) -> Result<(), Rejected>;", "Context"),
        ("async fn update() -> Result<(), Rejected>;", "async"),
        ("fn update() -> Result<(), Rejected> { Ok(()) }", "fn update"),
        ("fn update() -> u32;", "-> u32"),
        ("fn update(value: std::fs::File) -> Result<(), Rejected>;", "E0277"),
    ] {
        check(
            &format!(
                "{CONTROL}\n#[block(name = \"test.bad\", version = 1, config = (), state = u32)]\npub trait Bad {{ {method} }}"
            ),
            expected,
        )?;
    }
    let (prefix, _) = CONTROL.split_once("impl Actor {").ok_or(io::ErrorKind::InvalidData)?;
    for (replacement, expected) in [
        ("", "E0046"),
        (
            "fn set(&self, value: u32) -> Result<(), Rejected> { Ok(()) } fn clear(&self) -> Result<(), Rejected> { Ok(()) }",
            "E0407 E0425 E0422",
        ),
        ("fn set(&self, amount: u32) -> Result<(), Rejected> { Ok(()) }", "E0026 E0609"),
        ("fn set(&self, value: String) -> Result<(), Rejected> { Ok(()) }", "E0308"),
        ("async fn set(&self, value: u32) -> Result<u32, Rejected> { Ok(value) }", "E0271 E0308 E0053"),
    ] {
        check(&format!("{prefix}impl Actor {{ {replacement} }}"), expected)?;
    }
    for (from, to, expected) in [
        ("other.call", "counter.call", "E0271 E0308"),
        ("counter.set(1)", "counter.set(\"one\")", "E0308"),
        ("other.events", "counter.events", "E0277"),
        ("*cx.state_mut() = value;", "cx.emit(Changed);", "E0277 E0308"),
        ("#[event(name = \"test.changed\")]", "", "Changed"),
        ("test.changed", "", "\"\""),
        ("fn reset()", "#[method(name = \"test.changed\")] fn reset()", "E0080"),
    ] {
        check(&CONTROL.replace(from, to), expected)?;
    }
    check(
        &(CONTROL.replace("events(Changed)", "events(Changed, AlsoChanged)")
            + "\n#[derive(BlockEvent, Clone, Serialize, Deserialize, JsonSchema)]\n#[event(name = \"test.changed\")] pub struct AlsoChanged;"),
        "E0080",
    )
}

// Compile separately so an early macro error cannot mask a later type error.
fn check(source: &str, expected: &str) -> io::Result<()> {
    let mut fixture = NamedTempFile::with_suffix(".rs")?;
    fixture.write_all(source.as_bytes())?;
    let path = fixture.path();
    // Nextest can run outside rustup's environment. A PATH lookup in a dependency's
    // directory can then select and update the default toolchain mid-build.
    let cargo = Path::new(env!("CARGO"));
    let rustc = cargo.with_file_name(format!("rustc{EXE_SUFFIX}"));
    let mut command = Command::new(cargo);
    if rustc.is_file() {
        command.env("RUSTC", rustc);
    }
    let output = command
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env("FOXFIRE_UI", path)
        .args([
            "rustc",
            "--profile",
            "check",
            "--test",
            "compile_fail",
            "--features",
            "authoring,host",
            "--message-format=json",
            "--quiet",
            "--",
            "--cfg",
            "ui",
        ])
        .output()?;
    let mut report = String::from_utf8_lossy(&output.stderr).into_owned();
    let mut matched = false;
    for record in serde_json::Deserializer::from_slice(&output.stdout).into_iter::<Value>() {
        let record = record?;
        let error = &record["message"];
        if error["level"] != "error" {
            continue;
        }
        report.push_str(error["rendered"].as_str().unwrap_or_default());
        if record["target"]["name"] != "compile_fail" {
            continue;
        }
        matched |= match error["code"]["code"].as_str() {
            Some(code) => expected.split_whitespace().any(|e| e == code),
            None => error["spans"].as_array().is_some_and(|spans| {
                spans.iter().any(|span| {
                    let Some(start) = span["byte_start"].as_u64() else { return false };
                    let Some(end) = span["byte_end"].as_u64() else { return false };
                    span["is_primary"] == true
                        && span["file_name"] == path.to_string_lossy().as_ref()
                        && source
                            .match_indices(expected)
                            .any(|(offset, text)| (offset as u64) < end && ((offset + text.len()) as u64) > start)
                })
            }),
        };
    }
    assert!(
        if expected.is_empty() { output.status.success() } else { !output.status.success() && matched },
        "expected `{expected}`\n{source}\n{report}"
    );
    Ok(())
}
