use foxfire_review_ratatui::theme::ReviewTheme;
use foxfire_tui::settings::{
    KeyAction, ThemeSettings, UiSettings, list_theme_files, load_or_create_settings, save_settings,
};
use foxfire_tui::theme::Theme;
use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;
use std::{env, fs, io};
use tempfile::tempdir;

#[test]
fn retired_git_binding_does_not_discard_active_settings() -> serde_json::Result<()> {
    let settings: UiSettings = serde_json::from_value(json!({
        "contentPadding": 4,
        "keybindings": { "toggleGitDiff": "ctrl+d", "openPromptSearch": "ctrl+s" }
    }))?;
    assert_eq!(settings.content_padding, Some(4));
    assert_eq!(settings.keybindings.len(), 1);
    assert_eq!(settings.keybindings[&KeyAction::OpenPromptSearch], "ctrl+s");
    assert!(serde_json::from_value::<UiSettings>(json!({"keybindings": {"typo": "ctrl+s"}})).is_err());
    Ok(())
}

#[test]
fn missing_settings_are_created_with_defaults() -> io::Result<()> {
    in_settings_home("missing_settings_are_created_with_defaults", |home| {
        assert_eq!(load_or_create_settings(), UiSettings::default());
        let saved: Value = serde_json::from_slice(&fs::read(home.join("settings.json"))?)?;
        assert_eq!(serde_json::from_value::<UiSettings>(saved["tui"].clone())?, UiSettings::default());
        Ok(())
    })
}

#[test]
fn saving_keeps_the_other_sections_of_the_shared_file() -> io::Result<()> {
    in_settings_home("saving_keeps_the_other_sections_of_the_shared_file", |home| {
        fs::create_dir_all(home)?;
        let agents = json!({ "zed": { "type": "stdio", "command": "zed" } });
        fs::write(home.join("settings.json"), json!({ "agents": agents, "tui": {} }).to_string())?;

        let settings = UiSettings { content_padding: Some(4), ..UiSettings::default() };
        save_settings(&settings)?;
        assert_eq!(load_or_create_settings(), settings);

        let saved: Value = serde_json::from_slice(&fs::read(home.join("settings.json"))?)?;
        assert_eq!(saved["agents"], agents);
        assert_eq!(saved["tui"]["contentPadding"], 4);
        Ok(())
    })
}

#[test]
fn malformed_settings_fall_back_to_defaults() -> io::Result<()> {
    in_settings_home("malformed_settings_fall_back_to_defaults", |home| {
        fs::create_dir_all(home)?;
        let path = home.join("settings.json");
        fs::write(&path, "{not-json")?;
        assert_eq!(load_or_create_settings(), UiSettings::default());
        assert_eq!(fs::read_to_string(path)?, "{not-json");
        Ok(())
    })
}

#[test]
fn the_default_settings_home_is_dot_foxfire() -> io::Result<()> {
    const TEST: &str = "the_default_settings_home_is_dot_foxfire";
    const CHILD: &str = "FOXFIRE_DEFAULT_HOME_TEST_CHILD";
    if let Some(home) = env::var_os(CHILD) {
        assert_eq!(load_or_create_settings(), UiSettings::default());
        assert!(Path::new(&home).join(".foxfire/settings.json").is_file());
        return Ok(());
    }

    let root = tempdir()?;
    for override_home in [None, Some("")] {
        let mut command = Command::new(env::current_exe()?);
        command.args(["--exact", TEST, "--nocapture"]).env(CHILD, root.path()).env("HOME", root.path());
        if let Some(value) = override_home {
            command.env("FOXFIRE_HOME", value);
        } else {
            command.env_remove("FOXFIRE_HOME");
        }
        let output = command.output()?;
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}

#[test]
fn custom_themes_are_found_in_the_foxfire_home() -> io::Result<()> {
    in_settings_home("custom_themes_are_found_in_the_foxfire_home", |home| {
        let themes = home.join("themes");
        fs::create_dir_all(&themes)?;
        fs::write(themes.join("custom.json"), "{}")?;
        let nord = ReviewTheme::builtin("nord").and_then(|theme| theme.to_bytes()).map_err(io::Error::other)?;
        fs::write(themes.join("working.json"), nord)?;
        let listed: Vec<_> = list_theme_files().into_iter().map(|file| (file.name, file.theme.is_some())).collect();
        assert_eq!(listed, [("custom.json".to_owned(), false), ("working.json".to_owned(), true)]);
        let selection = ThemeSettings::File { file: "custom.json".into() };
        assert!(Theme::load_selection(&selection).is_err(), "choosing the unloadable file reports why");
        Ok(())
    })
}

fn in_settings_home(test_name: &str, check: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
    const CHILD: &str = "FOXFIRE_SETTINGS_TEST_CHILD";
    if env::var(CHILD).as_deref() == Ok(test_name) {
        let home = env::var_os("FOXFIRE_HOME").ok_or_else(|| io::Error::other("missing Foxfire home"))?;
        return check(Path::new(&home));
    }

    let root = tempdir()?;
    let output = Command::new(env::current_exe()?)
        .args(["--exact", test_name, "--nocapture"])
        .env(CHILD, test_name)
        .env("FOXFIRE_HOME", root.path().join("foxfire"))
        .output()?;
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}
