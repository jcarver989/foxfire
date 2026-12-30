use foxfire_core::fs::JsonFileError;
use foxfire_core::settings::{EMPTY_SETTINGS, ReplaceError, SettingsFile};
use serde_json::{Value, json};
use std::fs;
use std::io;
use tempfile::TempDir;
use thiserror::Error;

type TestResult = Result<(), TestError>;

#[test]
fn a_missing_file_reads_as_default_sections_and_empty_text() -> TestResult {
    let home = Home::new()?;

    assert_eq!(home.file.read::<Vec<u32>>("remotes")?, Vec::<u32>::new());
    assert_eq!(home.file.read::<Option<Value>>("remotes")?, None);
    assert_eq!(home.file.text()?, EMPTY_SETTINGS);
    Ok(())
}

#[test]
fn writing_a_section_keeps_the_other_sections_and_their_order() -> TestResult {
    let home = Home::with(r#"{"tui": {"contentPadding": 4}, "agents": {"zed": {"command": "zed"}}}"#)?;

    home.file.write("remotes", &json!([{"name": "devbox"}]))?;
    home.file.write("agents", &json!({}))?;

    let text = fs::read_to_string(home.file.path())?;
    assert_eq!(
        serde_json::from_str::<Value>(&text)?,
        json!({"tui": {"contentPadding": 4}, "agents": {}, "remotes": [{"name": "devbox"}]})
    );
    let order: Vec<_> = ["\"tui\"", "\"agents\"", "\"remotes\""].iter().filter_map(|key| text.find(key)).collect();
    assert!(order.is_sorted(), "{text}");
    Ok(())
}

#[test]
fn a_broken_section_leaves_the_others_readable() -> TestResult {
    let home = Home::with(r#"{"tui": {"contentPadding": 4}, "remotes": "not a list"}"#)?;

    let broken = home.file.read::<Vec<Value>>("remotes").err().ok_or("the remotes are broken")?;

    assert!(matches!(&broken, JsonFileError::Section { key, .. } if key == "remotes"), "{broken}");
    assert!(broken.to_string().contains("`remotes`"), "{broken}");
    assert_eq!(home.file.read::<Value>("tui")?, json!({"contentPadding": 4}));
    Ok(())
}

#[test]
fn nothing_is_written_over_a_file_that_is_not_json() -> TestResult {
    let home = Home::with("{ not json")?;

    assert!(home.file.write("tui", &json!({})).is_err());
    assert!(home.file.read::<Value>("tui").is_err());
    assert_eq!(fs::read_to_string(home.file.path())?, "{ not json");
    Ok(())
}

#[test]
fn replacing_the_text_writes_it_as_given() -> TestResult {
    let home = Home::with("{}")?;
    let text = "{\n    \"remotes\": []\n}\n";

    home.file.replace(text, "{}")?;

    assert_eq!(fs::read_to_string(home.file.path())?, text);
    Ok(())
}

#[test]
fn replacing_a_file_changed_since_it_was_opened_says_what_it_holds_now() -> TestResult {
    let home = Home::with(r#"{"tui": {}}"#)?;

    let refused = home.file.replace("{}", "{}").err().ok_or("the change is noticed")?;

    assert!(matches!(&refused, ReplaceError::Changed { current, .. } if current == r#"{"tui": {}}"#));
    assert_eq!(fs::read_to_string(home.file.path())?, r#"{"tui": {}}"#);
    Ok(())
}

#[test]
fn text_that_is_not_a_json_object_is_never_written() -> TestResult {
    let home = Home::with("{}")?;

    for text in ["[]", "{ not json"] {
        assert!(matches!(home.file.replace(text, "{}"), Err(ReplaceError::File(JsonFileError::Json { .. }))));
    }
    assert_eq!(fs::read_to_string(home.file.path())?, "{}");
    Ok(())
}

struct Home {
    _dir: TempDir,
    file: SettingsFile,
}

impl Home {
    fn new() -> Result<Self, TestError> {
        let dir = tempfile::tempdir()?;
        let file = SettingsFile::new(dir.path().join("settings.json"));
        Ok(Self { _dir: dir, file })
    }

    fn with(text: &str) -> Result<Self, TestError> {
        let home = Self::new()?;
        fs::write(home.file.path(), text)?;
        Ok(home)
    }
}

#[derive(Debug, Error)]
enum TestError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    File(#[from] JsonFileError),
    #[error(transparent)]
    Replace(#[from] ReplaceError),
    #[error("missing: {0}")]
    Missing(&'static str),
}

impl From<&'static str> for TestError {
    fn from(expected: &'static str) -> Self {
        Self::Missing(expected)
    }
}
