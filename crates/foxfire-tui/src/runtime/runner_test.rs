use super::{App, AppError, Event, Message, Runtimes, TuiHost};
use crate::open_local_session;
use crate::settings::UiSettings;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use foxfire_acp::testing::{FakeAgent, run_local, texts};
use foxfire_blocks::session::BlockSession;
use foxfire_core::runtime::SessionDriver;
use foxfire_core::testing::TestWorkspace;

#[test]
fn local_git_review_is_delivered_to_the_same_conversation() -> Result<(), AppError> {
    run_local(async {
        let workspace = TestWorkspace::new().git_init().file("lib.rs", "fn old() {}\n");
        workspace.commit("initial");
        workspace.write("lib.rs", "fn new() {}\n");
        let (mut app, mut runtimes) = open(&workspace).await?;
        let toggle = KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL);
        runtimes.deliver(&mut app, Message::Terminal(Event::Key(toggle)));
        while app.core().git_review().and_then(|s| s.snapshot.as_ref()).is_none() {
            let input = runtimes.session.next().await;
            runtimes.deliver(&mut app, Message::Session(Box::new(input)));
        }
        let keys = [KeyCode::Enter, KeyCode::Char('c')]
            .into_iter()
            .chain("feedback".chars().map(KeyCode::Char))
            .chain([KeyCode::Enter, KeyCode::Char('s')]);
        for code in keys {
            runtimes.deliver(&mut app, Message::Terminal(Event::Key(KeyEvent::new(code, KeyModifiers::NONE))));
        }
        receive_reply(&mut app, &mut runtimes).await;
        assert!(
            texts(app.core().conversation()).iter().any(|text| text.contains("lib.rs") && text.contains("feedback"))
        );
        runtimes.session.shutdown().await;
        runtimes.host.shutdown().await;
        Ok(())
    })
}

#[test]
fn local_prompt_round_trips_through_embedded_session() -> Result<(), AppError> {
    run_local(async {
        let workspace = TestWorkspace::new();
        let (mut app, mut runtimes) = open(&workspace).await?;
        let prompt = "hello from the TUI";
        runtimes.deliver(&mut app, Message::Terminal(Event::Paste(prompt.into())));
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        runtimes.deliver(&mut app, Message::Terminal(Event::Key(enter)));
        receive_reply(&mut app, &mut runtimes).await;
        assert!(texts(app.core().conversation()).iter().any(|text| text == prompt));
        runtimes.session.shutdown().await;
        runtimes.host.shutdown().await;
        Ok(())
    })
}
async fn open(workspace: &TestWorkspace) -> Result<(App, Runtimes<TuiHost, BlockSession>), AppError> {
    let (mut app, session) = open_local_session(
        || FakeAgent::new("local").prompt_reply("received").serve(),
        workspace.root().to_owned(),
        UiSettings::default(),
    )
    .await?;
    let mut runtimes = Runtimes { session, host: TuiHost::default() };
    runtimes.dispatch(app.take_commands());
    Ok((app, runtimes))
}

async fn receive_reply(app: &mut App, runtimes: &mut Runtimes<TuiHost, BlockSession>) {
    while !texts(app.core().conversation()).iter().any(|text| text == "received") {
        let input = runtimes.session.next().await;
        runtimes.deliver(app, Message::Session(Box::new(input)));
    }
}
