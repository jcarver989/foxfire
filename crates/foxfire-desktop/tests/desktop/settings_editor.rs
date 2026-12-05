use foxfire_core::settings::EMPTY_SETTINGS;
use foxfire_desktop::remotes::RemoteSpec;
use foxfire_desktop::testing::{DesktopHarness, DesktopHarnessBuilder, launching_remote, static_remote};
use serde_json::{Value, json};
use std::error::Error;
use std::fs;

type TestResult = Result<(), Box<dyn Error>>;

#[test]
fn settings_opens_the_settings_file_in_an_editor_in_place_of_itself() -> TestResult {
    let mut harness = patchwave();

    harness.press("secondary-,");
    harness.click("edit-settings-file")?;

    assert!(harness.bounds("settings").is_none());
    assert!(editor_text(&mut harness).contains("\"name\": \"patchwave\""));
    Ok(())
}

#[test]
fn the_editor_fills_nearly_all_of_the_window_and_follows_its_size() -> TestResult {
    let mut harness = patchwave();
    open_editor(&mut harness)?;

    for (width, height) in [(1280.0, 840.0), (900.0, 700.0)] {
        harness.resize(width, height);
        let editor = harness.bounds("settings-json").ok_or("the editor is painted")?;
        assert!(editor.size.width > width * 0.85, "{editor:?} in {width}x{height}");
        assert!(editor.size.height > height * 0.7, "{editor:?} in {width}x{height}");
    }
    Ok(())
}

#[test]
fn a_remotes_menu_opens_the_settings_file() -> TestResult {
    let mut harness = patchwave();

    harness.hover_and_click("remote-patchwave-actions")?;
    harness.click("menu-edit-remotes")?;

    assert!(editor_text(&mut harness).contains("\"name\": \"patchwave\""));
    Ok(())
}

#[test]
fn saving_writes_the_text_as_typed_and_everything_picks_it_up() -> TestResult {
    let mut harness = patchwave();
    let typed = settings(&[static_remote("devbox", "/devbox")], &json!({ "reducedMotion": true }))?;
    open_editor(&mut harness)?;

    replace_text(&mut harness, &typed)?;
    harness.click("settings-file-save")?;

    assert!(harness.bounds("settings-editor").is_none(), "saving closes the editor");
    assert_eq!(fs::read_to_string(harness.settings_file())?, typed);
    assert!(harness.bounds("remote-devbox").is_some());
    assert!(harness.bounds("remote-patchwave").is_none());
    assert!(harness.preferences().with(|settings| settings.reduced_motion));
    Ok(())
}

#[test]
fn the_save_shortcut_saves() -> TestResult {
    let mut harness = patchwave();
    let typed = settings(&[static_remote("devbox", "/devbox")], &json!({}))?;
    open_editor(&mut harness)?;

    replace_text(&mut harness, &typed)?;
    harness.press("secondary-s");

    assert!(harness.bounds("settings-editor").is_none());
    assert_eq!(fs::read_to_string(harness.settings_file())?, typed);
    Ok(())
}

#[test]
fn text_that_breaks_a_section_the_desktop_reads_says_why_and_is_not_saved() -> TestResult {
    for (broken, why) in [
        (r#"{"remotes": [{"nme": "devbox"}]}"#, "unknown field `nme`"),
        (r#"{"desktop": {"reducedMotoin": true}}"#, "unknown field `reducedMotoin`"),
        (r#"{"agents": {"zed": {"type": "carrier-pigeon"}}}"#, "carrier-pigeon"),
        ("{ not json", "key must be a string"),
    ] {
        let mut harness = patchwave();
        let before = fs::read_to_string(harness.settings_file())?;
        open_editor(&mut harness)?;

        replace_text(&mut harness, broken)?;
        let problem = harness.text("settings-file-invalid").ok_or("the problem is shown")?;
        harness.click("settings-file-save")?;
        harness.press("secondary-s");

        assert!(problem.contains(why), "{problem}");
        assert!(harness.bounds("settings-editor").is_some());
        assert_eq!(fs::read_to_string(harness.settings_file())?, before);
    }
    Ok(())
}

#[test]
fn sections_the_desktop_does_not_read_are_saved_as_they_are() -> TestResult {
    let mut harness = patchwave();
    let typed = r#"{"tui": {"contentPadding": 4, "anythingAtAll": true}}"#;
    open_editor(&mut harness)?;

    replace_text(&mut harness, typed)?;
    harness.click("settings-file-save")?;

    assert_eq!(fs::read_to_string(harness.settings_file())?, typed);
    Ok(())
}

#[test]
fn a_file_changed_on_disk_since_it_was_opened_is_only_replaced_by_saving_again() -> TestResult {
    let mut harness = patchwave();
    let typed = settings(&[static_remote("devbox", "/devbox")], &json!({}))?;
    let elsewhere = settings(&[static_remote("elsewhere", "/elsewhere")], &json!({}))?;
    open_editor(&mut harness)?;
    replace_text(&mut harness, &typed)?;

    fs::write(harness.settings_file(), &elsewhere)?;
    harness.click("settings-file-save")?;

    assert!(harness.bounds("settings-file-problem").is_some());
    assert_eq!(fs::read_to_string(harness.settings_file())?, elsewhere);

    harness.click("settings-file-save")?;

    assert_eq!(fs::read_to_string(harness.settings_file())?, typed);
    Ok(())
}

#[test]
fn escape_with_unsaved_changes_warns_once_before_discarding_them() -> TestResult {
    let mut harness = patchwave();
    let before = fs::read_to_string(harness.settings_file())?;
    open_editor(&mut harness)?;
    replace_text(&mut harness, r#"{"remotes": []}"#)?;

    harness.press("escape");

    assert!(harness.bounds("settings-file-unsaved").is_some());
    assert!(harness.bounds("settings-editor").is_some());

    harness.press("escape");

    assert!(harness.bounds("settings-editor").is_none());
    assert_eq!(fs::read_to_string(harness.settings_file())?, before);
    Ok(())
}

#[test]
fn an_unedited_editor_shows_what_the_file_became_while_the_window_was_away() -> TestResult {
    let mut harness = patchwave();
    open_editor(&mut harness)?;

    harness.deactivate();
    fs::write(harness.settings_file(), settings(&[static_remote("elsewhere", "/elsewhere")], &json!({}))?)?;
    harness.activate();

    assert!(editor_text(&mut harness).contains(r#""name":"elsewhere""#));
    Ok(())
}

#[test]
fn a_missing_settings_file_is_edited_from_an_empty_one_and_created_on_save() -> TestResult {
    let mut harness = DesktopHarnessBuilder::default().build();
    let typed = settings(&[static_remote("devbox", "/devbox")], &json!({}))?;
    open_editor(&mut harness)?;

    assert_eq!(editor_text(&mut harness), EMPTY_SETTINGS);

    replace_text(&mut harness, &typed)?;
    harness.click("settings-file-save")?;

    assert_eq!(fs::read_to_string(harness.settings_file())?, typed);
    assert!(harness.bounds("remote-devbox").is_some());
    Ok(())
}

#[test]
fn the_file_can_be_opened_in_another_app() -> TestResult {
    let mut harness = patchwave();
    open_editor(&mut harness)?;

    harness.click("settings-file-open-elsewhere")?;

    assert_eq!(harness.platform().opened(), [harness.settings_file().display().to_string()]);
    Ok(())
}

fn patchwave() -> DesktopHarness {
    DesktopHarnessBuilder::default().remote(launching_remote("patchwave", "/patchwave")).build()
}

fn open_editor(harness: &mut DesktopHarness) -> TestResult {
    harness.press("secondary-,");
    harness.click("edit-settings-file")?;
    Ok(())
}

fn replace_text(harness: &mut DesktopHarness, text: &str) -> TestResult {
    harness.click("settings-json")?;
    harness.press("cmd-a");
    harness.type_text(text);
    harness.advance();
    Ok(())
}

fn editor_text(harness: &mut DesktopHarness) -> String {
    let lines = (0..).map_while(|line: usize| {
        let row = harness.text(&format!("settings-json-line-{line}"))?;
        row.strip_suffix(&(line + 1).to_string()).map(str::to_owned)
    });
    lines.collect::<Vec<_>>().join("\n")
}

fn settings(remotes: &[RemoteSpec], desktop: &Value) -> Result<String, serde_json::Error> {
    serde_json::to_string(&json!({ "desktop": desktop, "remotes": remotes }))
}
