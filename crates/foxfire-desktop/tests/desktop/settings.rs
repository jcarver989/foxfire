use crate::support::TestError;
use foxfire_core::settings::SettingsFile;
use foxfire_desktop::AppearanceMode;
use foxfire_desktop::preferences::{DESKTOP_SECTION, DesktopSettings};
use foxfire_desktop::testing::{DesktopHarness, DesktopHarnessBuilder};
use rouge::core::Point;
use rouge::widgets::tokens::MotionScale;
use serde_json::json;
use std::error::Error;
use std::fs;

#[test]
fn the_shortcut_opens_settings_and_escape_closes_it() {
    let mut harness = DesktopHarnessBuilder::default().build();

    harness.press("secondary-,");
    assert!(harness.bounds("settings").is_some());

    harness.press("escape");
    assert!(harness.bounds("settings").is_none());
}

#[test]
fn reduced_motion_stills_the_panels_opened_after_it_as_well_as_the_activity_marks() -> Result<(), TestError> {
    for reduced in [false, true] {
        let mut harness = DesktopHarnessBuilder::default().motion(MotionScale::Full).build();
        harness.preferences().update(|settings| settings.reduced_motion = reduced);
        harness.advance();

        harness.press("secondary-,");
        harness.ui().draw()?;

        let frames = harness.ui().compositor_frames(1.0)?;
        assert_eq!(frames == 0, reduced, "Settings opened over {frames} frames with reduced motion {reduced}");
    }
    Ok(())
}

#[test]
fn the_interface_size_steps_and_is_typed_from_settings() -> Result<(), TestError> {
    let mut harness = DesktopHarnessBuilder::default().build();
    let size = harness.interface_size();
    harness.press("secondary-,");

    harness.click("interface-size-input")?;
    harness.press("up");
    assert_eq!(harness.interface_size(), size + 1.0);
    assert_eq!(harness.text("interface-size-input"), Some(format!("{}", size + 1.0)));

    harness.press("down down");
    assert_eq!(harness.interface_size(), size - 1.0);

    harness.press("cmd-a");
    harness.type_text("20");
    harness.press("enter");
    assert_eq!(harness.interface_size(), 20.0);

    harness.press("cmd-a");
    harness.type_text("400");
    harness.press("enter");
    assert_eq!(harness.text("interface-size-input").as_deref(), Some("32"), "a size past the largest settles on it");
    Ok(())
}

#[test]
fn clicking_outside_settings_closes_it() -> Result<(), TestError> {
    let mut harness = DesktopHarnessBuilder::default().build();

    harness.click("open-settings")?;
    harness.click("settings")?;
    assert!(harness.bounds("settings").is_some(), "a click inside keeps it open");

    click_scrim(&mut harness, "settings-backdrop");
    assert!(harness.bounds("settings").is_none());
    Ok(())
}

#[test]
fn choosing_an_appearance_shows_and_saves_it() -> Result<(), TestError> {
    let mut harness = DesktopHarnessBuilder::default().build();
    harness.press("secondary-,");

    harness.click("appearance-dark")?;
    assert_eq!(theme_id(&mut harness), "github-dark");
    assert_eq!(saved_mode(&harness), AppearanceMode::Dark);

    harness.click("appearance-system")?;
    assert_eq!(theme_id(&mut harness), "github-light", "the test window looks light");
    Ok(())
}

#[test]
fn the_light_theme_picker_previews_the_highlighted_theme_and_saves_the_chosen_one() -> Result<(), TestError> {
    let mut harness = DesktopHarnessBuilder::default().build();
    harness.press("secondary-,");
    harness.click("light-theme")?;
    assert!(harness.bounds("github-dark").is_none(), "only light themes are offered");

    harness.type_text("solarized");
    assert_eq!(theme_id(&mut harness), "solarized-light", "the whole app previews the highlighted theme");
    assert_eq!(saved_pair(&harness), ("github-light".into(), "github-dark".into()));

    harness.press("enter");
    assert_eq!(saved_pair(&harness), ("solarized-light".into(), "github-dark".into()));
    assert_eq!(theme_id(&mut harness), "solarized-light");
    assert!(harness.bounds("light-themes").is_none());
    assert!(harness.bounds("settings").is_some(), "choosing a theme keeps Settings open");
    Ok(())
}

#[test]
fn clicking_a_theme_in_the_picker_saves_it_without_closing_settings() -> Result<(), TestError> {
    let mut harness = DesktopHarnessBuilder::default().build();
    harness.press("secondary-,");
    harness.click("light-theme")?;
    harness.type_text("alaba");

    harness.click("alabaster")?;

    assert_eq!(saved_pair(&harness).0, "alabaster");
    assert_eq!(theme_id(&mut harness), "alabaster");
    assert!(harness.bounds("settings").is_some());
    Ok(())
}

#[test]
fn escape_cancels_the_theme_picker_and_then_closes_settings() -> Result<(), TestError> {
    let mut harness = DesktopHarnessBuilder::default().build();
    harness.press("secondary-,");
    harness.click("light-theme")?;

    harness.press("down");
    assert_ne!(theme_id(&mut harness), "github-light");

    harness.press("escape");
    assert_eq!(theme_id(&mut harness), "github-light", "cancelling shows the saved theme again");
    assert!(harness.bounds("light-themes").is_none());
    assert!(harness.bounds("settings").is_some());

    harness.press("escape");
    assert!(harness.bounds("settings").is_none());
    Ok(())
}

#[test]
fn closing_settings_mid_preview_shows_the_saved_theme() -> Result<(), TestError> {
    let mut harness = DesktopHarnessBuilder::default().build();
    harness.press("secondary-,");
    harness.click("dark-theme")?;
    harness.type_text("nord");
    assert_eq!(theme_id(&mut harness), "nord");

    click_scrim(&mut harness, "settings-backdrop");
    assert!(harness.bounds("dark-themes").is_none(), "the first click outside closes the picker");
    assert_eq!(theme_id(&mut harness), "github-light");
    click_scrim(&mut harness, "settings-backdrop");

    assert!(harness.bounds("settings").is_none());
    assert_eq!(theme_id(&mut harness), "github-light");
    assert_eq!(saved_pair(&harness).1, "github-dark");
    Ok(())
}

#[test]
fn saving_the_dark_theme_while_the_app_looks_light_keeps_it_light() -> Result<(), TestError> {
    let mut harness = DesktopHarnessBuilder::default().build();
    harness.press("secondary-,");
    harness.click("dark-theme")?;

    harness.type_text("nord");
    harness.press("enter");

    assert_eq!(saved_pair(&harness).1, "nord");
    assert_eq!(theme_id(&mut harness), "github-light");
    Ok(())
}

#[test]
fn the_app_starts_with_the_saved_theme() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let settings = dir.path().join("settings.json");
    fs::write(
        &settings,
        json!({ "desktop": { "theme": { "mode": "dark", "pair": { "dark": "nord" } } } }).to_string(),
    )?;

    let mut harness = DesktopHarnessBuilder::default().settings_file(&settings).build();

    assert_eq!(theme_id(&mut harness), "nord");
    Ok(())
}

#[test]
fn a_desktop_section_that_cannot_be_read_is_not_written_over() -> Result<(), Box<dyn Error>> {
    let home = tempfile::tempdir()?;
    let settings = home.path().join("settings.json");
    let broken = json!({ "desktop": { "reducedMotoin": true } }).to_string();
    fs::write(&settings, &broken)?;
    let mut harness = DesktopHarnessBuilder::default().settings_file(&settings).build();

    harness.press("secondary-,");
    harness.click("reduce-motion")?;

    assert_eq!(fs::read_to_string(&settings)?, broken);
    Ok(())
}

#[test]
fn settings_saved_with_a_display_name_still_load_and_drop_it() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let settings = dir.path().join("settings.json");
    fs::write(&settings, r#"{"desktop": {"displayName": "Maya", "interfaceSize": 20.0}}"#)?;
    let mut harness = DesktopHarnessBuilder::default().settings_file(&settings).build();
    assert_eq!(harness.interface_size(), 20.0);

    harness.press("secondary-,");
    harness.click("reduce-motion")?;
    assert!(saved(&harness).reduced_motion);
    assert!(!fs::read_to_string(&settings)?.contains("Maya"));
    Ok(())
}

#[test]
fn reduced_motion_is_live_and_remembered_after_restart() -> Result<(), TestError> {
    let dir = tempfile::tempdir()?;
    let settings = dir.path().join("settings.json");
    let (agent, mut requests) = foxfire_acp::testing::FakeAgent::new("alpha-session").capture();
    let (mut harness, thread) =
        DesktopHarnessBuilder::default().settings_file(&settings).agent("/alpha", agent).start("/alpha");
    let _turn = harness.start_turn(thread, &mut requests, "work");
    harness.press("secondary-,");
    harness.click("reduce-motion")?;
    harness.press("escape");
    harness.ui().advance(0.0);
    harness.ui().advance_frames(40);

    assert!(harness.preferences().with(|settings| settings.reduced_motion));
    assert!(!harness.ui().is_animating());
    assert!(harness.bounds("activity").is_some(), "reduced motion retains the activity indication");
    harness.quit();

    let mut harness = DesktopHarnessBuilder::default().settings_file(&settings).build();
    assert!(harness.preferences().with(|settings| settings.reduced_motion));
    harness.press("secondary-,");
    harness.click("reduce-motion")?;
    assert!(!harness.preferences().with(|settings| settings.reduced_motion));
    Ok(())
}

fn theme_id(harness: &mut DesktopHarness) -> String {
    harness.theme().id().to_string()
}

fn saved(harness: &DesktopHarness) -> DesktopSettings {
    SettingsFile::new(harness.settings_file()).read(DESKTOP_SECTION).expect("the desktop settings are readable")
}

fn saved_mode(harness: &DesktopHarness) -> AppearanceMode {
    saved(harness).theme.mode
}

fn saved_pair(harness: &DesktopHarness) -> (String, String) {
    let theme = saved(harness).theme;
    (theme.pair.light, theme.pair.dark)
}

fn click_scrim(harness: &mut DesktopHarness, backdrop: &str) {
    let bounds = harness.bounds(backdrop).expect("the scrim is painted");
    harness.click_at(Point::new(bounds.origin.x + 4.0, bounds.origin.y + 4.0));
}
