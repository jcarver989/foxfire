use super::NoPlatform;
use agent_client_protocol::v2::schema::Implementation;
use foxfire_acp::testing::FakeAgent;
use foxfire_acp::websocket::Endpoint;
use foxfire_blocks::{
    agent::{AgentHost, TranscriptDetail},
    workspace,
};
use foxfire_core::connection::Connection;
use foxfire_core::testing::TestWorkspace;
use foxfire_runtime::testing::websocket;
use foxfire_runtime::{RpcServer, Runtime as BlockRuntime, RuntimeError};
use foxfire_ui::relay::relay_view;
use foxfire_ui::ui::ActiveReviewTheme;
use rouge::core::testing::{TestError as UiError, TestUi};
use rouge::core::{InputKind, inspect::Stage};
use rouge::persist::MemoryStorage;
use rouge::reactive::{Entered, Runtime, set_tokio};
use rouge_widgets::testing::component_test;
use std::io;
use std::rc::Rc;
use std::time::Duration;
use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::task::yield_now;

#[derive(Debug, thiserror::Error)]
pub(crate) enum TestError {
    #[error(transparent)]
    Ui(#[from] UiError),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
}

/// A relay serving one fake agent over a real socket, and the window that shows it.
pub(crate) struct BrowserBuilder {
    input: InputKind,
    size: (f32, f32),
    scale: f32,
    agent: fn() -> FakeAgent,
    workspace: TestWorkspace,
    storage: MemoryStorage,
}

pub(crate) struct Browser {
    pub(crate) ui: TestUi,
    pub(crate) theme: ActiveReviewTheme,
    input: InputKind,
    connections: watch::Sender<usize>,
    _entered: Entered,
    _workspace: TestWorkspace,
    _host: BlockRuntime,
}

impl BrowserBuilder {
    pub(crate) fn pointer() -> Self {
        Self {
            input: InputKind::Pointer,
            size: (1120.0, 840.0),
            scale: 1.0,
            agent: || FakeAgent::new("live").prompt_reply("Hello from the relay."),
            workspace: TestWorkspace::new(),
            storage: MemoryStorage::default(),
        }
    }

    pub(crate) fn touch() -> Self {
        Self { input: InputKind::Touch, size: (390.0, 780.0), ..Self::pointer() }
    }

    pub(crate) fn size(mut self, width: f32, height: f32) -> Self {
        self.size = (width, height);
        self
    }

    pub(crate) fn scale(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }

    pub(crate) fn agent(mut self, agent: fn() -> FakeAgent) -> Self {
        self.agent = agent;
        self
    }

    pub(crate) fn workspace(mut self, workspace: TestWorkspace) -> Self {
        self.workspace = workspace;
        self
    }

    pub(crate) fn storage(mut self, storage: &MemoryStorage) -> Self {
        self.storage = storage.clone();
        self
    }

    pub(crate) async fn build(self) -> Result<Browser, TestError> {
        let Self { input, size: (width, height), scale, agent, workspace, storage } = self;
        let (listener, url) = websocket::bind().await?;
        let root = workspace.root().to_owned();
        let host = AgentHost::register_with(workspace::builder(&root).await?, TranscriptDetail::default(), move || {
            let root = root.clone();
            async move {
                let connection = Connection::connect_to(Implementation::new("shell-test", "1"), agent().agent())
                    .await
                    .map_err(|error| RuntimeError::Factory(error.to_string()))?;
                connection.open(None, root).await.map_err(|error| RuntimeError::Factory(error.to_string()))
            }
        })
        .build()?;
        workspace::ensure(&host.client()).await?;
        AgentHost::ensure(&host).await?;
        let server = RpcServer::new(&host, Duration::from_secs(30));
        let (connections, mut dropped) = watch::channel(0);
        tokio::spawn(async move {
            loop {
                let transport = websocket::accept(&listener).await?;
                tokio::select! {
                    () = websocket::serve(&server, transport) => {}
                    changed = dropped.changed() => if changed.is_err() { return Ok::<_, io::Error>(()) },
                }
            }
        });
        let entered = Runtime::new().enter();
        set_tokio(Handle::current());
        let (ui, theme) = component_test().size(width, height).scale(scale).input(input).build_with(move || {
            let view = relay_view(Endpoint::new(url), Rc::new(NoPlatform), Rc::new(storage));
            (view, ActiveReviewTheme::current())
        });
        let mut browser =
            Browser { ui, theme, input, connections, _entered: entered, _workspace: workspace, _host: host };
        browser.until(|ui| ui.bounds_of("thread-relay").is_some()).await;
        Ok(browser)
    }

    /// Builds the window and opens the relay's session in it.
    pub(crate) async fn open(self) -> Result<Browser, TestError> {
        let mut browser = self.build().await?;
        browser.open_thread().await?;
        browser
            .until(|ui| ui.bounds_of("composer-text").is_some() && ui.bounds_of("new-thread-connecting").is_none())
            .await;
        browser.ui.run(1.0).await;
        Ok(browser)
    }
}

impl Browser {
    pub(crate) async fn open_thread(&mut self) -> Result<(), TestError> {
        self.press_on("thread-relay").await
    }

    /// Clicks or taps, and lets what follows settle.
    pub(crate) async fn press_on(&mut self, id: &str) -> Result<(), TestError> {
        if self.input.is_touch() {
            self.ui.tap_on(id)?;
        } else {
            self.ui.click_on(id)?;
        }
        self.ui.run(1.0).await;
        Ok(())
    }

    pub(crate) async fn until(&mut self, done: impl Fn(&mut TestUi) -> bool) {
        loop {
            self.ui.run(0.05).await;
            if done(&mut self.ui) {
                return;
            }
            yield_now().await;
        }
    }

    /// Closes the socket to the relay, which keeps its session.
    pub(crate) fn drop_connection(&self) {
        self.connections.send_modify(|dropped| *dropped += 1);
    }

    pub(crate) async fn say(&mut self, text: &str) -> Result<(), TestError> {
        self.press_on("composer-text").await?;
        self.ui.type_text(text);
        assert!(self.ui.press("enter"));
        Ok(())
    }

    pub(crate) fn theme_id(&self) -> String {
        self.theme.review_signal().get_untracked().id().to_string()
    }
}
