use rouge::core::inspect::{Missing, Stage};
use rouge::core::testing::TestError as UiError;
use rouge::core::{Appearance, Point};
use rouge::persist::MemoryStorage;
use support::browser::{BrowserBuilder, TestError};

mod support;

const KEY: &str = "hosted-appearance";

#[tokio::test]
async fn appearance_follows_the_system_until_overridden_and_saves_both_palettes() -> Result<(), TestError> {
    let storage = MemoryStorage::default();
    let mut browser = BrowserBuilder::pointer().storage(&storage).build().await?;
    assert_eq!(browser.theme_id(), "github-light");
    browser.ui.set_appearance(Appearance::Dark);
    browser.ui.run(0.0).await;
    assert_eq!(browser.theme_id(), "github-dark");
    assert_eq!(storage.get(KEY), None);

    browser.ui.click_on("open-settings")?;
    assert!(browser.ui.bounds_of("settings").is_some());
    assert!(browser.ui.bounds_of("reduce-motion").is_none());
    assert!(browser.ui.bounds_of("interface-size").is_none());
    browser.ui.click_on("appearance-light")?;
    assert_eq!(browser.theme_id(), "github-light");
    let saved = storage.get(KEY);
    browser.ui.set_appearance(Appearance::Light);
    browser.ui.set_appearance(Appearance::Dark);
    browser.ui.run(0.0).await;
    assert_eq!(browser.theme_id(), "github-light");
    assert_eq!(storage.get(KEY), saved);

    browser.ui.click_on("dark-theme")?;
    browser.ui.type_text("nord");
    assert_eq!(browser.theme_id(), "nord");
    assert_eq!(storage.get(KEY), saved, "a preview is not saved");
    assert!(browser.ui.press("escape"));
    assert_eq!(browser.theme_id(), "github-light");
    assert!(browser.ui.bounds_of("settings").is_some());
    assert!(browser.ui.bounds_of("dark-themes").is_none());

    browser.ui.click_on("dark-theme")?;
    browser.ui.type_text("nord");
    assert!(browser.ui.press("enter"));
    assert_eq!(browser.theme_id(), "github-light", "committing an inactive palette restores the active one");
    browser.ui.click_on("appearance-dark")?;
    assert_eq!(browser.theme_id(), "nord");
    browser.ui.click_on("light-theme")?;
    browser.ui.type_text("alabaster");
    assert!(browser.ui.press("enter"));
    assert_eq!(browser.theme_id(), "nord");
    assert!(browser.ui.press("escape"));
    assert!(browser.ui.bounds_of("settings").is_none());
    drop(browser);

    let mut browser = BrowserBuilder::pointer().storage(&storage).build().await?;
    assert_eq!(browser.theme_id(), "nord", "the first frame uses the saved choice");
    browser.ui.click_on("open-settings")?;
    browser.ui.click_on("appearance-system")?;
    assert_eq!(browser.theme_id(), "alabaster");
    browser.ui.set_appearance(Appearance::Dark);
    browser.ui.advance(0.0);
    assert_eq!(browser.theme_id(), "nord");
    Ok(())
}

#[tokio::test]
async fn the_touch_sheet_scrolls_and_leaves_the_conversation_draft_intact() -> Result<(), TestError> {
    let storage = MemoryStorage::default();
    let mut browser = BrowserBuilder::touch().size(390.0, 650.0).storage(&storage).open().await?;
    browser.ui.tap_on("composer-text")?;
    assert!(browser.ui.has_focus(), "the composer takes focus on tap");
    browser.ui.type_text("unsent draft");
    assert!(browser.ui.text_bounds("unsent draft").is_some(), "draft is visible before entering Settings");
    browser.ui.tap_on("conversation-nav-back")?;
    browser.ui.run(0.5).await;
    browser.ui.tap_on("open-settings")?;
    browser.ui.run(0.5).await;
    assert!(browser.ui.rect_of("settings")?.contains(browser.ui.center_of("settings-done")?));
    browser.ui.tap_on("appearance-dark")?;
    assert_eq!(browser.theme_id(), "github-dark");
    let saved = storage.get(KEY);
    browser.ui.tap_on("light-theme")?;
    assert!(browser.ui.bounds_of("picker-query").is_none(), "the touch picker doesn't summon a keyboard");
    browser.ui.tap_on("settings-back")?;
    assert!(browser.ui.bounds_of("light-themes").is_none());
    assert_eq!(storage.get(KEY), saved);

    browser.ui.tap_on("dark-theme")?;
    let list = browser.ui.rect_of("picker-results")?;
    let before = browser.ui.bounds_of("github-dark");
    let start = Point::new(list.center().x, (list.origin.y + list.size.height) - 16.0);
    let end = Point::new(start.x, list.origin.y + 16.0);
    browser.ui.swipe(start, end);
    browser.ui.run(0.5).await;
    assert_ne!(browser.ui.bounds_of("github-dark"), before, "the picker rows scroll");
    let option = ["nord", "one-dark", "solarized-dark", "tokyo-night", "vesper"]
        .into_iter()
        .find(|id| browser.ui.bounds_of(id).is_some_and(|row| list.contains(row.center())))
        .ok_or_else(|| UiError::NoTestId(Missing::new("a visible dark theme", &[])))?;
    browser.ui.tap_on(option)?;
    assert_eq!(browser.theme_id(), option);
    assert!(browser.ui.bounds_of("dark-themes").is_none());
    browser.ui.tap_on("settings-done")?;
    browser.ui.run(0.5).await;
    assert!(browser.ui.bounds_of("settings").is_none());
    browser.ui.tap_on("thread-relay")?;
    browser.ui.run(0.5).await;
    assert!(browser.ui.text_bounds("unsent draft").is_some());
    drop(browser);

    let browser = BrowserBuilder::touch().storage(&storage).build().await?;
    assert_eq!(browser.theme_id(), option, "the touch selection is saved for the next launch");
    Ok(())
}

#[tokio::test]
async fn unreadable_preferences_and_invalid_palette_ids_fall_back_without_writing() -> Result<(), TestError> {
    for (saved, dark) in [
        ("invalid json", "github-dark"),
        (r#"{"pair":{"light":"missing-theme","dark":"nord"}}"#, "nord"),
        (r#"{"pair":{"light":"nord","dark":"github-light"}}"#, "github-dark"),
    ] {
        let storage = MemoryStorage::default();
        storage.insert(KEY, saved);
        let mut browser = BrowserBuilder::pointer().storage(&storage).build().await?;
        assert_eq!(browser.theme_id(), "github-light");
        browser.ui.set_appearance(Appearance::Dark);
        browser.ui.run(0.0).await;
        assert_eq!(browser.theme_id(), dark);
        assert_eq!(storage.get(KEY).as_deref(), Some(saved));
    }
    Ok(())
}
