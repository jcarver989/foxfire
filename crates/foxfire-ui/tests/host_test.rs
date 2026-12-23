use clankerdiff_ui_core::{Appearance, AppearanceMode, ReviewTheme};
use foxfire_acp::artifact::comment::CommentStatus;
use foxfire_acp::artifact::{ArtifactSet, ArtifactSlot};
use foxfire_acp::testing::{pricing_artifact, pricing_comment, pricing_content};
use foxfire_ui::ChatPane;
use foxfire_ui::backend::{BackendError, HostedBackend, HostedState, Project, ThreadId};
use foxfire_ui::memory::MemoryBackend;
use foxfire_ui::platform::ChatPlatform;
use foxfire_ui::thread_list::ThreadList;
use foxfire_ui::ui::{
    ActiveReviewTheme, ActivityMark, ActivityMotion, ThemeChoice, ThemePair, ThemePreference, ThemeSet, Wording,
};
use rouge::core::inspect::Missing;
use rouge::core::inspect::Stage;
use rouge::core::testing::{TestError as UiError, TestUi};
use rouge::core::{Point, Styled, View, div, dynamic, view};
use rouge::persist::{MemoryStorage, Storage};
use rouge::reactive::{Entered, Runtime, untrack};
use rouge::webview::testing::FakeEngine;
use rouge::webview::{PageCommand, WebContent, WebViewEvent, provide_web_engine};
use rouge_widgets::testing::component_test;
use serde_json::{Value, json};
use std::rc::Rc;

#[tokio::test]
async fn a_host_shows_its_own_words_and_mark_in_every_state() -> Result<(), TestError> {
    let mut host = HostBuilder::default().build().await?;
    host.assert_unbranded();

    host.ui.click_on("composer-text")?;
    host.ui.type_text("/permission");
    assert!(host.ui.press("enter"));
    host.ui.run(0.2).await;
    assert!(host.ui.bounds_of("lemon").is_some(), "the host's mark shows the activity");
    host.assert_unbranded();

    host.backend.set_state(&host.thread, HostedState::Ended)?;
    host.ui.run(0.2).await;
    assert!(host.says("Lemon again"), "{:?}", host.text());
    assert!(host.says("Lemon returning") || host.says("Lemon stuck"), "{:?}", host.text());
    host.assert_unbranded();
    Ok(())
}

#[tokio::test]
async fn a_host_without_a_mark_still_shows_activity() -> Result<(), TestError> {
    let mut host = HostBuilder::default().without_mark().build().await?;
    host.ui.click_on("composer-text")?;
    host.ui.type_text("/permission");
    assert!(host.ui.press("enter"));
    host.ui.run(0.2).await;
    assert!(host.ui.bounds_of("activity").is_some());
    assert!(host.ui.bounds_of("lemon").is_none());
    Ok(())
}

#[tokio::test]
async fn an_artifact_loads_newer_versions_into_one_page_and_lets_users_revisit_earlier_ones() -> Result<(), TestError> {
    let mut host = HostBuilder::default().build().await?;
    for version in [1, 2] {
        host.backend.submit_artifact(&host.thread, &pricing_artifact(version), pricing_content(version))?;
        host.ui.run(0.2).await;
        assert_eq!(host.engine.content(0), Some(WebContent::html(format!("<h1>Pricing v{version}</h1>"))));
        assert!(host.says("pricing.html") && host.says(&format!("v{version}")), "{:?}", host.text());
    }
    assert_eq!(host.engine.opened(), 1);
    host.ui.scroll_into_view("transcript", "artifact-0-v1")?;
    host.ui.click_on("artifact-0-v1")?;
    host.ui.run(0.2).await;
    assert_eq!(host.engine.content(0), Some(WebContent::html("<h1>Pricing v1</h1>")));
    let told = host.told(0);
    assert_eq!((&told["version"], &told["latest"], &told["annotating"]), (&json!(1), &json!(2), &json!(false)));
    assert!(host.says("Viewing v1"), "{:?}", host.text());

    host.ui.scroll_into_view("transcript", "artifact-0-latest")?;
    host.ui.click_on("artifact-0-latest")?;
    host.ui.run(0.2).await;
    assert_eq!(host.engine.content(0), Some(WebContent::html("<h1>Pricing v2</h1>")));
    Ok(())
}

#[tokio::test]
async fn board_members_share_neither_pages_nor_comments_and_keep_their_history() -> Result<(), TestError> {
    let mut host = HostBuilder::default().build().await?;
    let first = pricing_artifact(1);
    for version in [1, 2] {
        let mut compact = pricing_artifact(version);
        compact.slot = ArtifactSlot::new("compact");
        compact.title = "Compact".into();
        let set = ArtifactSet { first: first.clone(), related: vec![compact] };
        host.backend.submit_artifact_set(&host.thread, set, [pricing_content(1), pricing_content(version)])?;
        host.ui.run(0.2).await;
        assert_eq!(host.engine.opened(), 2);
        assert_eq!(host.engine.content(0), Some(WebContent::html("<h1>Pricing v1</h1>")));
        assert_eq!(host.engine.content(1), Some(WebContent::html(format!("<h1>Pricing v{version}</h1>"))));
    }
    host.ui.click_on("artifact-0-board-card-compact")?;
    host.ui.run(0.2).await;
    assert!(host.engine.placement(1).is_some_and(|p| p.interactive));
    assert!(host.ui.bounds_of("artifact-0-v1").is_some());
    host.ui.click_on("artifact-0-comment")?;
    host.ui.run(0.2).await;
    assert_eq!((&host.told(1)["annotating"], &host.told(0)["annotating"]), (&json!(true), &json!(false)));
    host.hear(1, &comment("For compact only"));
    host.ui.click_text("Heading “Pricing v1”")?;
    host.ui.run(0.2).await;
    assert_eq!((host.opened(1), host.opened(0)), (vec![1], vec![]));
    host.ui.click_on("artifact-0-comment")?;
    host.ui.click_on("artifact-0-v1")?;
    host.ui.run(0.2).await;
    assert_eq!(host.engine.content(1), Some(WebContent::html("<h1>Pricing v1</h1>")));
    Ok(())
}

#[tokio::test]
async fn comment_drafts_toggle_edit_renumber_and_send_with_the_message() -> Result<(), TestError> {
    let mut host = HostBuilder::default().build().await?;
    assert!(host.ui.bounds_of("composer-comment").is_none());
    host.backend.submit_artifact(&host.thread, &pricing_artifact(1), pricing_content(1))?;
    host.ui.run(0.2).await;
    assert!(host.engine.options(0).is_some_and(|o| o.content_script.is_some()));
    assert_eq!(host.placeholder().as_deref(), Some(WORDS.placeholder));

    host.ui.click_on("composer-comment")?;
    host.ui.run(0.2).await;
    assert_eq!(
        (&host.told(0)["annotating"], host.placeholder().as_deref()),
        (&json!(true), Some(WORDS.placeholder_commenting))
    );
    host.hear(0, &json!({ "foxfire": "annotating", "on": false }));
    assert_eq!(host.told(0)["annotating"], json!(false));
    host.ui.click_on("artifact-0-comment")?;
    host.ui.run(0.2).await;
    assert_eq!(host.told(0)["annotating"], json!(true));

    host.emit(0, &comment("First"));
    host.hear(0, &comment("Second"));
    host.hear(0, &json!({ "foxfire": "edit", "number": 2, "note": "Much bigger" }));
    assert_eq!(draft_pairs(&host.told(0)), [(1, "First".into()), (2, "Much bigger".into())]);
    host.hear(0, &json!({ "foxfire": "remove", "number": 1 }));
    assert_eq!(draft_pairs(&host.told(0)), [(1, "Much bigger".into())]);
    host.ui.click_on("composer-comment-1-remove")?;
    host.ui.run(0.2).await;
    assert_eq!(draft_pairs(&host.told(0)), []);
    assert!(!host.says("Heading “Pricing v1”"));

    host.ui.click_on("composer-text")?;
    host.ui.type_text("Nearly there. ");
    host.hear(0, &comment("Friendlier title"));
    assert!(host.says("Heading “Pricing v1”") && host.ui.bounds_of("artifact-0-send").is_none());
    host.ui.click_on("composer-text")?;
    assert!(host.ui.press("enter"));
    host.ui.run(0.5).await;

    assert!(host.prompt_comment(1).is_some() && host.says("Nearly there.") && host.says("Friendlier title"));
    assert_eq!((&host.told(0)["threads"][0]["status"], &host.told(0)["annotating"]), (&json!("sent"), &json!(false)));
    assert_eq!(host.placeholder().as_deref(), Some(WORDS.placeholder));
    Ok(())
}

#[tokio::test]
async fn a_long_sent_comment_wraps_inside_the_window() -> Result<(), TestError> {
    let mut host = HostBuilder::default().with_artifact().await?;
    host.send_comment(&"Make it a nice elegant list without competing for attention. ".repeat(8))?;

    let sent =
        host.prompt_comment(1).ok_or_else(|| UiError::NoText(Missing::new("the sent comment", &host.ui.texts())))?;
    let window = 0.0..=WINDOW_WIDTH;
    assert!(window.contains(&sent.origin.x) && window.contains(&sent.max().x), "{sent:?}");
    Ok(())
}

#[tokio::test]
async fn agent_answers_follow_ups_counts_and_resolution_stay_in_sync() -> Result<(), TestError> {
    let mut host = HostBuilder::default().with_artifact().await?;
    host.send_comment("Keep the chart?")?;

    host.backend.answer_comment(&host.thread, 1, CommentStatus::Question, "Your call.")?;
    host.ui.run(0.2).await;
    host.hear(0, &json!({ "foxfire": "reply", "number": 1, "note": "Cut it." }));
    assert_eq!(
        (&host.told(0)["drafts"][0]["number"], &host.told(0)["drafts"][0]["followUp"]),
        (&json!(1), &json!(true))
    );
    assert!(host.says("Reply"), "{:?}", host.text());

    host.backend.answer_comment(&host.thread, 1, CommentStatus::Addressed, "Retitled it.")?;
    host.ui.run(0.2).await;
    let thread = &host.told(0)["threads"][0];
    assert_eq!((&thread["status"], &thread["entries"][2]["note"]), (&json!("addressed"), &json!("Retitled it.")));
    host.hear(0, &json!({ "foxfire": "counts", "counts": [1, 0, 0, 0] }));
    assert!(host.ui.bounds_of("artifact-0-addressed").is_some());

    host.hear(0, &json!({ "foxfire": "resolve", "number": 1, "resolved": true }));
    assert_eq!(host.told(0)["threads"][0]["status"], json!("resolved"));
    Ok(())
}

#[tokio::test]
async fn an_artifact_full_screen_covers_the_window_down_to_the_composer() -> Result<(), TestError> {
    let mut host = HostBuilder::default().with_sidebar().with_artifact().await?;
    host.ui.click_on("artifact-0-expand")?;
    host.ui.run(1.0).await;
    let (screen, page) = (host.ui.rect_of("artifact-0-screen")?, host.ui.rect_of("artifact-0-screen-container")?);
    let (sidebar, composer) = (host.ui.rect_of("sidebar")?, host.ui.rect_of("composer-text")?);
    let corner = sidebar.max() - Point::new(1.0, 1.0);
    assert!(screen.contains(sidebar.origin) && screen.contains(corner), "{screen:?}");
    assert_eq!(page.origin.x, 0.0);
    assert!(page.max().y <= composer.origin.y, "{page:?} vs {composer:?}");

    host.send_comment("Friendlier title")?;
    assert_eq!(host.told(0)["threads"][0]["status"], json!("sent"));
    Ok(())
}

#[tokio::test]
async fn hovering_and_clicking_a_chip_syncs_hover_and_scrolls_its_artifact_into_view() -> Result<(), TestError> {
    let mut host = HostBuilder::default().with_artifact().await?;
    host.hear(0, &comment("Friendlier title"));
    let before = host.messages(0).len();
    let chip = host
        .ui
        .text_bounds("Heading “Pricing v1”")
        .ok_or_else(|| UiError::NoText(Missing::new("Heading “Pricing v1”", &host.ui.texts())))?;
    for step in 0..4u8 {
        host.ui.pointer_moved(chip.center() + Point::new(f32::from(step), 0.0));
    }
    host.ui.run(0.2).await;
    let mut hovered: Vec<Value> = host.messages(0)[before..].iter().map(|m| m["hovered"].clone()).collect();
    hovered.dedup();
    assert_eq!(hovered, [json!(1)]);

    for prompt in 0..8 {
        host.ui.click_on("composer-text")?;
        host.ui.type_text(&format!("Another thought {prompt}\nthat runs\nover several\nlines"));
        assert!(host.ui.press("enter"));
        host.ui.run(0.5).await;
    }
    assert!(!host.card_in_view(0));
    host.hear(0, &comment("Bring back"));
    host.ui.click_text("Heading “Pricing v1”")?;
    host.ui.run(1.0).await;
    assert!(host.card_in_view(0));
    Ok(())
}

#[tokio::test]
async fn page_bridge_resyncs_on_reload_and_ignores_untrusted_or_malformed_messages() -> Result<(), TestError> {
    let mut host = HostBuilder::default().with_artifact().await?;
    host.engine.take_calls(0);
    host.engine.emit(0, WebViewEvent::Message(comment("Delete everything").to_string()));
    host.hear(0, &json!({ "kind": "comment", "note": "malformed" }));
    assert!(host.messages(0).is_empty() && !host.says("Heading “Pricing v1”"));

    host.hear(0, &comment("Bigger"));
    host.engine.take_calls(0);
    host.hear(0, &json!({ "foxfire": "ready" }));
    assert_eq!(host.told(0)["drafts"][0]["note"], json!("Bigger"));
    assert!(
        host.messages(0)
            .iter()
            .any(|m| m["foxfire"] == "theme" && m["css"].as_str().is_some_and(|s| s.contains("--rouge-accent")))
    );

    host.engine.take_calls(0);
    host.hear(0, &json!({ "foxfire": "hover", "number": 1 }));
    assert_eq!(host.told(0)["hovered"], 1);
    assert!(!host.messages(0).iter().any(|m| m["foxfire"] == "theme"));
    Ok(())
}

#[tokio::test]
async fn an_artifact_is_still_shown_where_pages_cannot_be_commented_on() -> Result<(), TestError> {
    let host = HostBuilder::default().without_content_scripts().with_artifact().await?;
    assert_eq!(host.engine.content(0), Some(WebContent::html("<h1>Pricing v1</h1>")));
    assert!(host.ui.bounds_of("artifact-0-comment").is_none() && host.ui.bounds_of("composer-comment").is_none());
    Ok(())
}

#[tokio::test]
async fn saved_choices_from_outside_a_hosts_themes_fall_back_to_its_own() -> Result<(), TestError> {
    let _entered = Runtime::new().enter();
    let (storage, themes) = (MemoryStorage::default(), themes());
    assert_eq!(themes.load(&storage, KEY).await, themes.preference());

    let builtin = ThemePair { light: "github-light".to_owned(), dark: "lemon-dark".to_owned() };
    let saved = ThemePreference { mode: AppearanceMode::Dark, pair: builtin };
    storage.write(KEY, serde_json::to_string(&saved)?).await;
    let loaded = themes.load(&storage, KEY).await;
    assert_eq!((loaded.mode, loaded.pair.light.as_str()), (AppearanceMode::Dark, "lemon-light"));
    assert_eq!(themes.theme(&loaded, Appearance::Light).id().to_string(), "lemon-light");

    let offered: Vec<String> = themes.choices_for(Appearance::Dark).iter().map(|choice| choice.name.clone()).collect();
    assert_eq!((offered, themes.name("lemon-dark")), (vec!["Lemon Dark".to_owned()], "Lemon Dark".to_owned()));
    Ok(())
}

#[derive(Debug, thiserror::Error)]
enum TestError {
    #[error(transparent)]
    Ui(#[from] UiError),
    #[error(transparent)]
    Backend(#[from] BackendError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

const KEY: &str = "lemon-appearance";
const WINDOW_WIDTH: f32 = 900.0;
const WORDS: Wording = Wording {
    untitled: "Lemon new",
    unprompted: "Lemon ready",
    connecting: "Lemon waking",
    connecting_detail: "Lemon wakes",
    stopped: "Lemon resting",
    stopped_detail: "Lemon rests",
    cannot_start: "Lemon stuck",
    reconnecting: "Lemon returning",
    disconnected: "Lemon went quiet",
    disconnected_detail: "Lemon will be back",
    reconnect: "Lemon again",
    placeholder: "Ask Lemon",
    placeholder_commenting: "Point Lemon at the page",
    files_waiting: "Lemon reads",
    files_stopped: "Lemon rests",
    files_stopped_detail: "Lemon put the files away",
    room: "Lemon lounge",
    room_detail: "Lemon lounges",
};

struct HostBuilder {
    mark: bool,
    content_scripts: bool,
    sidebar: bool,
}

struct Host {
    ui: TestUi,
    backend: MemoryBackend,
    thread: ThreadId,
    engine: FakeEngine,
    _entered: Entered,
}

struct NoPlatform;

impl ChatPlatform for NoPlatform {
    fn open(&self, _: &str) {}
}

impl Default for HostBuilder {
    fn default() -> Self {
        Self { mark: true, content_scripts: true, sidebar: false }
    }
}

impl HostBuilder {
    fn without_mark(mut self) -> Self {
        self.mark = false;
        self
    }

    fn without_content_scripts(mut self) -> Self {
        self.content_scripts = false;
        self
    }

    fn with_sidebar(mut self) -> Self {
        self.sidebar = true;
        self
    }

    async fn with_artifact(self) -> Result<Host, TestError> {
        let mut host = self.build().await?;
        host.backend.submit_artifact(&host.thread, &pricing_artifact(1), pricing_content(1))?;
        host.ui.run(0.2).await;
        Ok(host)
    }

    async fn build(self) -> Result<Host, TestError> {
        let entered = Runtime::new().enter();
        let backend = MemoryBackend::new(vec![Project { id: "demo".to_owned(), name: "Demo".to_owned() }])
            .with_permission("/permission");
        let thread = backend.launch("demo".to_owned()).await?.id;
        let (listed, shown) = (backend.clone(), thread.clone());
        let engine = if self.content_scripts { FakeEngine::new() } else { FakeEngine::new().without_content_scripts() };
        let pages = engine.clone();
        let mut ui = component_test().size(WINDOW_WIDTH, 700.0).build(move || {
            WORDS.provide();
            provide_web_engine(pages);
            if self.mark {
                ActivityMark::provide(|_| div().test_id("lemon").size_full());
            }
            let _ = ActivityMotion::install(false);
            let themes = themes();
            let _ = ActiveReviewTheme::install(themes.theme(&themes.preference(), Appearance::Light));
            let list =
                ThreadList::new(Rc::new(listed), |thread| ChatPane::new(thread, Rc::new(NoPlatform), |_| {}, || {}));
            dynamic(move || {
                list.can_open(&shown)
                    .then(|| untrack(|| list.open(&shown).map(|(_, pane)| lay_out(&pane, self.sidebar))))
            })
        });
        ui.run(0.5).await;
        Ok(Host { ui, backend, thread, engine, _entered: entered })
    }
}

impl Host {
    fn hear(&mut self, page: usize, message: &Value) {
        self.emit(page, message);
        self.ui.advance(0.0);
        self.ui.advance_frames(4);
    }

    fn emit(&self, page: usize, message: &Value) {
        self.engine.emit(page, WebViewEvent::ScriptMessage(message.to_string()));
    }

    fn messages(&self, page: usize) -> Vec<Value> {
        self.engine
            .calls(page)
            .into_iter()
            .filter_map(|call| match call {
                PageCommand::PostToScript(msg) => serde_json::from_str(&msg).ok(),
                _ => None,
            })
            .collect()
    }

    fn opened(&self, page: usize) -> Vec<u64> {
        self.messages(page)
            .into_iter()
            .filter(|m| m["foxfire"] == "open")
            .filter_map(|m| m["number"].as_u64())
            .collect()
    }

    fn told(&self, page: usize) -> Value {
        self.messages(page).into_iter().rev().find(|m| m["foxfire"] == "sync").unwrap_or_default()
    }

    fn send_comment(&mut self, note: &str) -> Result<(), TestError> {
        self.hear(0, &comment(note));
        self.ui.click_on("composer-text")?;
        assert!(self.ui.press("enter"));
        self.ui.advance(0.0);
        self.ui.advance_frames(10);
        Ok(())
    }

    fn prompt_comment(&mut self, number: u32) -> Option<rouge::core::Rect> {
        (0..8).find_map(|row| self.ui.bounds_of(&format!("prompt-{row}-comment-{number}")))
    }

    fn text(&mut self) -> Vec<String> {
        self.ui.access_nodes().into_iter().map(|node| node.name).filter(|name| !name.is_empty()).collect()
    }

    fn card_in_view(&mut self, index: usize) -> bool {
        let Ok(card) = self.ui.visible_rect_of(&format!("artifact-{index}")) else { return false };
        let composer = self.ui.rect_of("composer-text").map_or(f32::MAX, |c| c.origin.y);
        card.size.height > 0.0 && card.max().y <= composer
    }

    fn placeholder(&mut self) -> Option<String> {
        self.ui.access_nodes().into_iter().find_map(|node| node.placeholder)
    }

    fn says(&mut self, words: &str) -> bool {
        self.ui.text_bounds(words).is_some() || self.text().iter().any(|text| text.contains(words))
    }

    fn assert_unbranded(&mut self) {
        let default = Wording::default();
        for words in [
            "Foxfire",
            "What do you want to build?",
            default.connecting_detail,
            default.disconnected,
            default.disconnected_detail,
            default.reconnect,
        ] {
            assert!(!self.says(words), "{words:?} in {:?}", self.text());
        }
        assert!(self.ui.bounds_of("kindling").is_none());
    }
}

fn comment(note: &str) -> Value {
    json!({ "foxfire": "comment", "anchor": pricing_comment(0, note).anchor, "note": note })
}

fn draft_pairs(told: &Value) -> Vec<(u64, String)> {
    told["drafts"].as_array().map_or_default(|ds| {
        ds.iter().filter_map(|d| Some((d["number"].as_u64()?, d["note"].as_str()?.to_owned()))).collect()
    })
}

fn lay_out(pane: &ChatPane, sidebar: bool) -> impl View + use<> {
    let conversation = view! {
        <div flex_1 min_w=0.0 h_full flex col anchor={pane.stage()}>
            <div relative flex_1 min_h=0.0>{pane.transcript()}</div>
            <div flex_none flex col anchor={pane.dock()}>
                {pane.reconnect_banner()}
                {pane.elicitation()}
                <div anchor={pane.composer_bounds()}>{pane.composer().view()}</div>
                <div flex items_center>{pane.options()}{pane.status()}</div>
            </div>
        </div>
    };
    view! {
        <div size_full flex>
            <div test_id="sidebar" flex_none w={if sidebar { 200.0 } else { 0.0 }} h_full/>
            {conversation}
        </div>
    }
}

fn themes() -> ThemeSet {
    let theme = |id: &str, base: &str| {
        let base = ReviewTheme::builtin(base).unwrap_or_default();
        ReviewTheme::builder(id).diff(base.diff).ui(base.ui).markdown(base.markdown).build()
    };
    let choices = vec![
        ThemeChoice::new("Lemon Light", theme("lemon-light", "github-light")),
        ThemeChoice::new("Lemon Dark", theme("lemon-dark", "github-dark")),
    ];
    ThemeSet::new(choices, ThemePair { light: "lemon-light".to_owned(), dark: "lemon-dark".to_owned() })
}
