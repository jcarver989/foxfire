use foxfire_desktop::remotes::{RemoteSpec, RemotesFile, STARTER};
use foxfire_desktop::testing::{DesktopHarness, DesktopHarnessBuilder, launching_remote, static_remote};
use std::error::Error;
use std::fs;

type TestResult = Result<(), Box<dyn Error>>;

#[test]
fn settings_opens_the_remotes_file_in_an_editor_in_place_of_itself() -> TestResult {
    let mut harness = patchwave();

    harness.press("secondary-,");
    harness.click("edit-remotes")?;

    assert!(harness.bounds("settings").is_none());
    assert!(editor_text(&mut harness).contains("\"name\":\"patchwave\""));
    Ok(())
}

#[test]
fn a_remotes_menu_opens_the_editor() -> TestResult {
    let mut harness = patchwave();

    harness.click("remote-patchwave-actions")?;
    harness.click("menu-edit-remotes")?;

    assert!(editor_text(&mut harness).contains("\"name\":\"patchwave\""));
    Ok(())
}

#[test]
fn saving_writes_the_text_as_typed_and_lists_the_new_remotes() -> TestResult {
    let mut harness = patchwave();
    let typed = remotes_json(&static_remote("devbox", "/devbox"))?;
    open_editor(&mut harness)?;

    replace_text(&mut harness, &typed)?;
    harness.click("remotes-save")?;

    assert!(harness.bounds("remotes-editor").is_none(), "saving closes the editor");
    assert_eq!(fs::read_to_string(harness.remotes_file())?, typed);
    assert!(harness.bounds("remote-devbox").is_some());
    assert!(harness.bounds("remote-patchwave").is_none());
    Ok(())
}

#[test]
fn the_save_shortcut_saves() -> TestResult {
    let mut harness = patchwave();
    let typed = remotes_json(&static_remote("devbox", "/devbox"))?;
    open_editor(&mut harness)?;

    replace_text(&mut harness, &typed)?;
    harness.press("secondary-s");

    assert!(harness.bounds("remotes-editor").is_none());
    assert_eq!(fs::read_to_string(harness.remotes_file())?, typed);
    Ok(())
}

#[test]
fn text_that_does_not_describe_remotes_says_why_and_is_not_saved() -> TestResult {
    let mut harness = patchwave();
    let before = fs::read_to_string(harness.remotes_file())?;
    open_editor(&mut harness)?;

    replace_text(&mut harness, r#"{"remotes": [{"nme": "devbox"}]}"#)?;
    let problem = harness.text("remotes-invalid").ok_or("the problem is shown")?;
    harness.click("remotes-save")?;
    harness.press("secondary-s");

    assert!(problem.contains("unknown field `nme`"), "{problem}");
    assert!(harness.bounds("remotes-editor").is_some());
    assert_eq!(fs::read_to_string(harness.remotes_file())?, before);
    Ok(())
}

#[test]
fn a_file_changed_on_disk_since_it_was_opened_is_only_replaced_by_saving_again() -> TestResult {
    let mut harness = patchwave();
    let typed = remotes_json(&static_remote("devbox", "/devbox"))?;
    let elsewhere = remotes_json(&static_remote("elsewhere", "/elsewhere"))?;
    open_editor(&mut harness)?;
    replace_text(&mut harness, &typed)?;

    fs::write(harness.remotes_file(), &elsewhere)?;
    harness.click("remotes-save")?;

    assert!(harness.bounds("remotes-problem").is_some());
    assert_eq!(fs::read_to_string(harness.remotes_file())?, elsewhere);

    harness.click("remotes-save")?;

    assert_eq!(fs::read_to_string(harness.remotes_file())?, typed);
    Ok(())
}

#[test]
fn escape_with_unsaved_changes_warns_once_before_discarding_them() -> TestResult {
    let mut harness = patchwave();
    let before = fs::read_to_string(harness.remotes_file())?;
    open_editor(&mut harness)?;
    replace_text(&mut harness, r#"{"remotes": []}"#)?;

    harness.press("escape");

    assert!(harness.bounds("remotes-unsaved").is_some());
    assert!(harness.bounds("remotes-editor").is_some());

    harness.press("escape");

    assert!(harness.bounds("remotes-editor").is_none());
    assert_eq!(fs::read_to_string(harness.remotes_file())?, before);
    Ok(())
}

#[test]
fn an_unedited_editor_shows_what_the_file_became_while_the_window_was_away() -> TestResult {
    let mut harness = patchwave();
    open_editor(&mut harness)?;

    harness.deactivate();
    fs::write(harness.remotes_file(), remotes_json(&static_remote("elsewhere", "/elsewhere"))?)?;
    harness.activate();

    assert!(editor_text(&mut harness).contains("\"name\":\"elsewhere\""));
    Ok(())
}

#[test]
fn a_missing_remotes_file_is_edited_from_a_starter_and_created_on_save() -> TestResult {
    let mut harness = DesktopHarnessBuilder::default().build();
    fs::remove_file(harness.remotes_file())?;
    let typed = remotes_json(&static_remote("devbox", "/devbox"))?;
    open_editor(&mut harness)?;

    assert_eq!(editor_text(&mut harness), STARTER);

    replace_text(&mut harness, &typed)?;
    harness.click("remotes-save")?;

    assert_eq!(fs::read_to_string(harness.remotes_file())?, typed);
    assert!(harness.bounds("remote-devbox").is_some());
    Ok(())
}

fn patchwave() -> DesktopHarness {
    DesktopHarnessBuilder::default().remote(launching_remote("patchwave", "/patchwave")).build()
}

fn open_editor(harness: &mut DesktopHarness) -> TestResult {
    harness.press("secondary-,");
    harness.click("edit-remotes")?;
    Ok(())
}

fn replace_text(harness: &mut DesktopHarness, text: &str) -> TestResult {
    harness.click("remotes-json")?;
    harness.press("cmd-a");
    harness.type_text(text);
    harness.advance();
    Ok(())
}

// Each line's row paints its line number after its text.
fn editor_text(harness: &mut DesktopHarness) -> String {
    let lines = (0..).map_while(|line: usize| {
        let row = harness.text(&format!("remotes-json-line-{line}"))?;
        row.strip_suffix(&(line + 1).to_string()).map(str::to_owned)
    });
    lines.collect::<Vec<_>>().join("\n")
}

fn remotes_json(remote: &RemoteSpec) -> Result<String, serde_json::Error> {
    serde_json::to_string(&RemotesFile { remotes: vec![remote.clone()] })
}
