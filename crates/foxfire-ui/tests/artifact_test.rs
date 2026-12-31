use agent_client_protocol::Error;
use clankerdiff_ui_core::ReviewTheme;
use foxfire_acp::testing::{FakeAgent, SessionTools, pricing_comment};
use foxfire_artifacts::ArtifactHost;
use foxfire_artifacts::store::StoreError;
use foxfire_core::connection::ConnectionError;
use foxfire_ui::conversation::ChatPane;
use foxfire_ui::ui::{ActiveReviewTheme, ActivityMotion};
use rouge::core::inspect::{Missing, Stage};
use rouge::core::testing::{TestError as UiError, TestUi};
use rouge::core::{InputKind, Point, Styled, View, div, view};
use rouge::reactive::{Entered, Runtime, set_tokio};
use rouge::webview::testing::FakeEngine;
use rouge::webview::{PageCommand, WebContent, WebViewEvent, provide_web_engine};
use rouge_widgets::testing::component_test;
use serde_json::{Value, json};
use std::rc::Rc;
use std::{fs, io};
use support::{NoPlatform, connect, embed};
use tempfile::TempDir;
use tokio::runtime::Handle;
use tokio::task::yield_now;

mod support;

#[tokio::test]
async fn an_artifact_loads_newer_versions_into_one_page_and_lets_users_revisit_earlier_ones() -> Result<(), TestError> {
    let mut host = HostBuilder::default().build().await?;
    for version in [1, 2] {
        host.submit(&["pricing"], version, json!([])).await?;
        assert!(host.says("pricing.html") && host.says(&format!("v{version}")), "{:?}", host.text());
    }
    assert_eq!(host.engine.opened(), 1);
    host.ui.scroll_into_view("transcript", "artifact-0-v1")?;
    host.ui.click_on("artifact-0-v1")?;
    host.until(|host| host.engine.content(0) == Some(page(1))).await;
    let told = host.told(0);
    assert_eq!((&told["version"], &told["latest"], &told["annotating"]), (&json!(1), &json!(2), &json!(false)));
    assert!(host.says("Viewing v1"), "{:?}", host.text());

    host.ui.scroll_into_view("transcript", "artifact-0-latest")?;
    host.ui.click_on("artifact-0-latest")?;
    host.until(|host| host.engine.content(0) == Some(page(2))).await;
    Ok(())
}

#[tokio::test]
async fn board_members_share_neither_pages_nor_comments_and_keep_their_history() -> Result<(), TestError> {
    let mut host = HostBuilder::default().build().await?;
    host.submit(&["pricing", "compact"], 1, json!([])).await?;
    assert_eq!(host.engine.opened(), 2);
    host.write("compact", 2)?;
    host.submit_written(&["pricing", "compact"], json!([])).await?;
    host.until(|host| host.engine.content(1) == Some(page(2))).await;
    assert_eq!((host.engine.opened(), host.engine.content(0)), (2, Some(page(1))));
    let card = host.board_cards().pop().ok_or(TestError::Closed)?;
    host.ui.click_on(&card)?;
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
    host.until(|host| host.engine.content(1) == Some(page(1))).await;
    Ok(())
}

#[tokio::test]
async fn comment_drafts_toggle_edit_renumber_and_send_with_the_message() -> Result<(), TestError> {
    let mut host = HostBuilder::default().build().await?;
    assert!(host.ui.bounds_of("composer-comment").is_none());
    host.submit(&["pricing"], 1, json!([])).await?;
    assert!(host.engine.options(0).is_some_and(|o| o.content_script.is_some()));
    assert_eq!(host.placeholder().as_deref(), Some(PLACEHOLDER));

    host.ui.click_on("composer-comment")?;
    host.ui.run(0.2).await;
    assert_eq!((&host.told(0)["annotating"], host.placeholder().as_deref()), (&json!(true), Some(COMMENTING)));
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
    host.until(|host| host.told(0)["threads"][0]["status"] == json!("sent")).await;

    assert!(host.prompt_comment(1).is_some() && host.says("Nearly there.") && host.says("Friendlier title"));
    assert_eq!(host.told(0)["annotating"], json!(false));
    assert_eq!(host.placeholder().as_deref(), Some(PLACEHOLDER));
    Ok(())
}

#[tokio::test]
async fn a_long_sent_comment_wraps_inside_the_window() -> Result<(), TestError> {
    let mut host = HostBuilder::default().with_artifact().await?;
    host.send_comment(&"Make it a nice elegant list without competing for attention. ".repeat(8)).await?;

    let sent =
        host.prompt_comment(1).ok_or_else(|| UiError::NoText(Missing::new("the sent comment", &host.ui.texts())))?;
    let window = 0.0..=WINDOW_WIDTH;
    assert!(window.contains(&sent.origin.x) && window.contains(&sent.max().x), "{sent:?}");
    Ok(())
}

#[tokio::test]
async fn agent_answers_follow_ups_counts_and_resolution_stay_in_sync() -> Result<(), TestError> {
    let mut host = HostBuilder::default().with_artifact().await?;
    host.send_comment("Keep the chart?").await?;

    host.submit_written(&["pricing"], json!([{ "comment": 1, "status": "question", "note": "Your call." }])).await?;
    host.until(|host| host.told(0)["threads"][0]["status"] == json!("question")).await;
    host.hear(0, &json!({ "foxfire": "reply", "number": 1, "note": "Cut it." }));
    assert_eq!(
        (&host.told(0)["drafts"][0]["number"], &host.told(0)["drafts"][0]["followUp"]),
        (&json!(1), &json!(true))
    );
    assert!(host.says("Reply"), "{:?}", host.text());

    host.submit_written(&["pricing"], json!([{ "comment": 1, "status": "addressed", "note": "Retitled it." }])).await?;
    host.until(|host| host.told(0)["threads"][0]["status"] == json!("addressed")).await;
    assert_eq!(host.told(0)["threads"][0]["entries"][2]["note"], json!("Retitled it."));
    host.hear(0, &json!({ "foxfire": "counts", "counts": [1, 0, 0, 0] }));
    assert!(host.ui.bounds_of("artifact-0-addressed").is_some());

    host.hear(0, &json!({ "foxfire": "resolve", "number": 1, "resolved": true }));
    host.until(|host| host.told(0)["threads"][0]["status"] == json!("resolved")).await;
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

    host.send_comment("Friendlier title").await?;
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

    for prompt in 0..16 {
        host.ui.click_on("composer-text")?;
        host.ui.type_text(&format!("Another thought {prompt}"));
        assert!(host.ui.press("enter"));
        let reply = format!("reply-{}", 2 * prompt + 2);
        host.until(|host| host.ui.bounds_of(&reply).is_some()).await;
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
    assert_eq!(host.engine.content(0), Some(page(1)));
    assert!(host.ui.bounds_of("artifact-0-comment").is_none() && host.ui.bounds_of("composer-comment").is_none());
    Ok(())
}

#[derive(Debug, thiserror::Error)]
enum TestError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Ui(#[from] UiError),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Connection(#[from] ConnectionError),
    #[error("the tool refused: {0}")]
    Tool(#[from] Error),
    #[error("the agent closed")]
    Closed,
}

const WINDOW_WIDTH: f32 = 900.0;
const PLACEHOLDER: &str = "Message the agent…  / for commands, @ for files";
const COMMENTING: &str = "Click the page to comment, or message the agent…";

struct HostBuilder {
    content_scripts: bool,
    sidebar: bool,
}

struct Host {
    ui: TestUi,
    engine: FakeEngine,
    tools: SessionTools,
    workspace: TempDir,
    _entered: Entered,
}

impl Default for HostBuilder {
    fn default() -> Self {
        Self { content_scripts: true, sidebar: false }
    }
}

impl HostBuilder {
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
        host.submit(&["pricing"], 1, json!([])).await?;
        Ok(host)
    }

    async fn build(self) -> Result<Host, TestError> {
        let entered = Runtime::new().enter();
        set_tokio(Handle::current());
        let workspace = TempDir::new()?;
        let (agent, mut requests) = FakeAgent::new("demo").mcp_acp().prompt_reply("Done.").capture();
        let agent = ArtifactHost::temporary(agent.agent())?;
        let session = connect(agent, None, workspace.path().to_owned()).await?;
        let tools = requests.opened_tools().await.ok_or(TestError::Closed)?;
        let engine = if self.content_scripts { FakeEngine::new() } else { FakeEngine::new().without_content_scripts() };
        let pages = engine.clone();
        let ui = component_test().size(WINDOW_WIDTH, 700.0).input(InputKind::Pointer).build(move || {
            provide_web_engine(pages);
            let _ = ActivityMotion::install(false);
            let _ = ActiveReviewTheme::install(ReviewTheme::default());
            lay_out(&ChatPane::new(embed(session), Rc::new(NoPlatform), |_| {}, || {}), self.sidebar)
        });
        let mut host = Host { ui, engine, tools, workspace, _entered: entered };
        host.until(|host| host.ui.bounds_of("composer-text").is_some()).await;
        Ok(host)
    }
}

impl Host {
    /// Writes a version of each named page and submits them as one set.
    async fn submit(&mut self, names: &[&str], version: u32, replies: Value) -> Result<(), TestError> {
        for name in names {
            self.write(name, version)?;
        }
        self.submit_written(names, replies).await?;
        self.until(|host| (0..names.len()).all(|index| host.engine.content(index) == Some(page(version)))).await;
        Ok(())
    }

    async fn submit_written(&self, names: &[&str], replies: Value) -> Result<(), TestError> {
        let artifacts: Vec<Value> =
            names.iter().map(|name| json!({ "url": self.workspace.path().join(format!("{name}.html")) })).collect();
        self.tools.call("submit_artifact", json!({ "artifacts": artifacts, "replies": replies })).await?;
        Ok(())
    }

    fn write(&self, name: &str, version: u32) -> Result<(), TestError> {
        Ok(fs::write(self.workspace.path().join(format!("{name}.html")), markup(version))?)
    }

    fn board_cards(&mut self) -> Vec<String> {
        let outline = self.ui.outline();
        let labels = outline.test_ids().filter_map(|id| id.strip_suffix("-label"));
        labels.filter(|id| id.starts_with("artifact-0-board-card-")).map(str::to_owned).collect()
    }

    async fn until(&mut self, done: impl Fn(&mut Self) -> bool) {
        loop {
            self.ui.run(0.1).await;
            if done(self) {
                return;
            }
            yield_now().await;
        }
    }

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

    async fn send_comment(&mut self, note: &str) -> Result<(), TestError> {
        self.hear(0, &comment(note));
        self.ui.click_on("composer-text")?;
        assert!(self.ui.press("enter"));
        self.until(|host| host.told(0)["threads"][0]["status"] == json!("sent")).await;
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
        <div flex_1 min_w=0.0 h_full flex col anchor={pane.stage}>
            <div relative flex_1 min_h=0.0>{pane.transcript.view()}</div>
            <div flex_none flex col anchor={pane.dock}>
                {pane.reconnect_banner()}
                {pane.elicitation.view()}
                <div anchor={pane.composer_bounds}>{pane.composer.view()}</div>
                <div flex items_center>{pane.options.view()}{pane.status.view()}</div>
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

fn page(version: u32) -> WebContent {
    WebContent::html(markup(version))
}

fn markup(version: u32) -> String {
    format!("<h1>Pricing v{version}</h1>")
}
