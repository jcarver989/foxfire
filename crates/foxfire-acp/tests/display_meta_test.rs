use foxfire_acp::display_meta::{
    FileDiff, PlanMeta, PlanMetaEntry, PlanMetaStatus, ToolDisplayMeta, ToolLocation, ToolResultMeta, basename,
    truncate,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Error, Value, json};
use std::fmt::Debug;

#[test]
fn metadata_travels_without_its_unset_fields() -> Result<(), Error> {
    let display = ToolDisplayMeta::new("Read file", "Cargo.toml, 156 lines");
    let display_wire = json!({ "title": "Read file", "value": "Cargo.toml, 156 lines" });
    assert_wire(&display, &display_wire)?;
    assert_wire(&ToolResultMeta::from(display), &json!({ "display": display_wire }))?;

    let entry = |content: &str, status| PlanMetaEntry { content: content.to_owned(), status };
    let plan = PlanMeta {
        entries: vec![
            entry("Research", PlanMetaStatus::Completed),
            entry("Implement", PlanMetaStatus::InProgress),
            entry("Test", PlanMetaStatus::Pending),
            entry("Announce", PlanMetaStatus::Cancelled),
        ],
    };
    assert_wire(
        &plan,
        &json!({ "entries": [
            { "content": "Research", "status": "completed" },
            { "content": "Implement", "status": "in_progress" },
            { "content": "Test", "status": "pending" },
            { "content": "Announce", "status": "cancelled" },
        ]}),
    )
}

#[test]
fn new_empty_and_deleted_files_remain_distinct() -> Result<(), Error> {
    for (old, new, wire) in [
        (Some("old"), Some("new"), json!({ "path": "/tmp/main.rs", "old_text": "old", "new_text": "new" })),
        (None, Some("new"), json!({ "path": "/tmp/main.rs", "new_text": "new" })),
        (Some("old"), Some(""), json!({ "path": "/tmp/main.rs", "old_text": "old", "new_text": "" })),
        (Some("old"), None, json!({ "path": "/tmp/main.rs", "old_text": "old" })),
    ] {
        assert_wire(&diff(old, new), &wire)?;
    }
    Ok(())
}

#[test]
fn a_file_diff_is_located_at_its_first_changed_line() {
    for (old, new, line, why) in [
        (Some("a\nb\nc\n"), "a\nb\nC\n", 3, "the first difference"),
        (None, "new\n", 1, "a new file starts at 1"),
        (Some("a\nb\n"), "a\n", 1, "never past the end"),
    ] {
        let meta = ToolResultMeta::with_file_diff(ToolDisplayMeta::new("Edit file", "main.rs"), diff(old, Some(new)));

        assert_eq!(meta.locations, [ToolLocation::new("/tmp/main.rs", Some(line))], "{why}");
    }
}

#[test]
fn truncation_counts_characters_and_includes_the_ellipsis() {
    for (text, max_length, expected) in [
        ("short", 10, "short"),
        ("cargo check --message-format=json --locked", 20, "cargo check --mes..."),
        ("こんにちは世界テスト文字列", 8, "こんにちは..."),
    ] {
        assert_eq!(truncate(text, max_length), expected);
    }
}

#[test]
fn a_basename_is_found_in_unix_and_windows_paths() {
    for (path, expected) in [
        ("/Users/josh/code/foxfire/Cargo.toml", "Cargo.toml"),
        (r"C:\Users\josh\code\foxfire\Cargo.toml", "Cargo.toml"),
        ("Cargo.toml", "Cargo.toml"),
    ] {
        assert_eq!(basename(path), expected, "path: {path}");
    }
}

fn diff(old: Option<&str>, new: Option<&str>) -> FileDiff {
    FileDiff { path: "/tmp/main.rs".to_owned(), old_text: old.map(str::to_owned), new_text: new.map(str::to_owned) }
}

fn assert_wire<T: Serialize + DeserializeOwned + PartialEq + Debug>(value: &T, wire: &Value) -> Result<(), Error> {
    assert_eq!(&serde_json::to_value(value)?, wire);
    assert_eq!(&T::deserialize(wire)?, value);
    Ok(())
}
