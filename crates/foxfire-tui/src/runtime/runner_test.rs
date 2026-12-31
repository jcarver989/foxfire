use super::{App, AppError, Event, Message, Runtimes, TuiHost};
use crate::open_local_session;
use crate::settings::UiSettings;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use foxfire_acp::testing::{FakeAgent, run_local, texts};
use foxfire_core::testing::TestWorkspace;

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
async fn open(workspace: &TestWorkspace) -> Result<(App, Runtimes<TuiHost>), AppError> {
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

async fn receive_reply(app: &mut App, runtimes: &mut Runtimes<TuiHost>) {
    while !texts(app.core().conversation()).iter().any(|text| text == "received") {
        let input = runtimes.session.next().await;
        runtimes.deliver(app, Message::Session(Box::new(input)));
    }
}
