use crate::support::{RelayBuilder, SESSION, TestError, TestRelay, prompt, until};
use agent_client_protocol::Error;
use agent_client_protocol::v2::schema::{NewSessionRequest, NewSessionResponse, PromptRequest};
use foxfire_acp::client::AcpEvent;
use foxfire_acp::enqueue_prompt::EnqueuePromptParams;
use foxfire_acp::testing::{FakeAgent, run_local};
use foxfire_relay::{Relay, RelayError};
use std::env::current_dir;
use tokio::process::{Child, Command};

#[test]
fn the_relay_disconnects_every_client_and_stops_when_the_agent_exits() -> Result<(), TestError> {
    run_local(async {
        let mut relay = RelayBuilder::new(FakeAgent::new(SESSION).hold::<PromptRequest>()).build().await?;
        let mut clients = [relay.creator().await?, relay.client().await?];
        clients[1].handle.request(EnqueuePromptParams(prompt("pending"))).await?;
        relay.agent.prompt.recv().await.ok_or(TestError::Closed)?;

        relay.stop_agent().await;

        for client in &mut clients {
            until(client, |event| matches!(event, AcpEvent::ConnectionClosed).then_some(())).await?;
        }
        assert!(matches!(relay.stopped().await, Err(RelayError::AgentExited)));
        Ok(())
    })
}

#[cfg(unix)]
#[test]
fn reports_the_agent_exit_status_even_when_a_descendant_keeps_stdout_open() -> Result<(), TestError> {
    run_local(async {
        let mut agent = Command::new("sh");
        agent.args(["-c", "exec 3<&0; cat <&3 & exit 23"]);
        let result = Relay::new(current_dir()?).run("127.0.0.1:0".parse().expect("loopback"), agent).await;
        assert!(matches!(result, Err(RelayError::AgentFailed(status)) if status.code() == Some(23)));
        Ok(())
    })
}

#[test]
fn validate_opens_a_session_in_the_relays_workspace() -> Result<(), TestError> {
    run_local(async {
        let agent = FakeAgent::default().hold::<NewSessionRequest>();
        let mut relay = RelayBuilder::new(agent).build().await?;
        let mut probe = validate(&relay)?;
        let (request, response) = tokio::select! {
            request = relay.agent.held::<NewSessionRequest>().recv() => request.ok_or(TestError::Closed)?,
            status = probe.wait() => panic!("validation exited before session/new: {status:?}"),
        };
        assert_eq!(request.cwd.into_inner(), relay.cwd());
        response.respond(NewSessionResponse::new("validated"))?;
        assert!(probe.wait().await?.success());
        Ok(())
    })
}

#[test]
fn validate_fails_when_the_agent_refuses_the_session() -> Result<(), TestError> {
    run_local(async {
        let agent = FakeAgent::default().hold::<NewSessionRequest>();
        let mut relay = RelayBuilder::new(agent).build().await?;
        let mut probe = validate(&relay)?;
        let (_, response) = relay.agent.held::<NewSessionRequest>().recv().await.ok_or(TestError::Closed)?;
        response.respond_with_error(Error::internal_error())?;
        assert!(!probe.wait().await?.success());
        Ok(())
    })
}

fn validate(relay: &TestRelay) -> Result<Child, TestError> {
    Ok(Command::new(env!("CARGO_BIN_EXE_foxfire-relay")).args(["validate", &relay.url]).kill_on_drop(true).spawn()?)
}
