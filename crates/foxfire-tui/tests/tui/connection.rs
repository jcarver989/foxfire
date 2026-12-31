use agent_client_protocol::v2::schema::{
    AuthMethodId, CancelSessionNotification, CloseSessionRequest, LoginAuthRequest, PromptRequest, SessionId,
};
use foxfire_acp::testing::{FakeAgent, run_local};
use foxfire_core::connection::ConnectionError;
use foxfire_core::testing::SessionCoreConfigBuilder;
use foxfire_tui::error::AppError;
use foxfire_tui::open_session;
use foxfire_tui::testing::TestUiBuilder;
use std::cell::Cell;
use std::iter;
use std::path::PathBuf;

#[test]
fn remote_connection_loss_exits_with_error_without_resending() -> Result<(), &'static str> {
    let mut ui = TestUiBuilder::new()
        .session(SessionCoreConfigBuilder::remote_workspace)
        .agent(FakeAgent::hold::<PromptRequest>)
        .build();
    ui.submit("acceptance is uncertain");
    let _unanswered = ui.held::<PromptRequest>();

    ui.disconnect_agent();

    let error = ui.app().exit_result().and_then(Result::err).ok_or("the app exits with an error")?;
    assert!(matches!(error, AppError::ConnectionLost));
    assert!(error.to_string().contains("agent may still be running"));
    assert!(error.to_string().contains("before resubmitting"));
    assert!(!ui.app().has_modal());
    assert!(!ui.app().needs_mouse_capture());
    assert_eq!(
        iter::from_fn(|| ui.agent().received::<PromptRequest>().try_recv().ok()).count(),
        1,
        "the prompt is sent once"
    );
    assert!(ui.agent().received::<CancelSessionNotification>().try_recv().is_err());
    assert!(ui.agent().received::<CloseSessionRequest>().try_recv().is_err());
    Ok(())
}

#[test]
fn terminal_sign_in_uses_the_selected_method_and_only_retries_on_acceptance() -> Result<(), AppError> {
    run_local(async {
        for (input, accepts) in [("2\n", true), ("\n", false)] {
            let starts = Cell::new(0);
            let captured = Cell::new(None);
            let start = || {
                starts.set(starts.get() + 1);
                let (agent, requests) = FakeAgent::new("signed-in")
                    .signed_out("google", "Log in with Google")
                    .signed_out("gemini-api-key", "Gemini API key")
                    .capture();
                captured.set(Some(requests));
                agent.serve()
            };
            let mut output = Vec::new();
            let result = open_session(|| Ok(start()), PathBuf::from("."), input.as_bytes(), &mut output).await;
            let menu = String::from_utf8_lossy(&output);
            assert!(menu.contains("1. Log in with Google") && menu.contains("2. Gemini API key"), "{menu}");
            if accepts {
                assert_eq!(result?.session_id(), &SessionId::new("signed-in"));
                assert_eq!(starts.get(), 2);
                assert_eq!(
                    captured
                        .take()
                        .and_then(|mut requests| requests.received::<LoginAuthRequest>().try_recv().ok())
                        .map(|r| r.method_id),
                    Some(AuthMethodId::new("gemini-api-key"))
                );
            } else {
                assert!(matches!(result, Err(AppError::Client(ConnectionError::SignInRequired(_)))));
                assert_eq!(starts.get(), 1);
            }
        }
        Ok(())
    })
}
