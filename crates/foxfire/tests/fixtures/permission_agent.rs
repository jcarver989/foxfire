use agent_client_protocol::v1::schema::{
    CancelNotification, ContentBlock, ContentChunk, PermissionOption, PermissionOptionKind, PromptRequest,
    PromptResponse, RequestPermissionOutcome, RequestPermissionRequest, SessionNotification, SessionUpdate, StopReason,
    ToolCall,
};
use agent_client_protocol::{Error, Stdio, on_receive_notification, on_receive_request};
use foxfire_acp::testing::v1_agent_builder;
use tokio::sync::mpsc;

#[tokio::main(flavor = "current_thread")]
pub(super) async fn serve() -> Result<(), Error> {
    let (prompts, mut turns) = mpsc::unbounded_channel();
    let cancel = prompts.clone();
    let agent = v1_agent_builder("test")
        .on_receive_request(
            async move |request: PromptRequest, responder, cx| {
                prompts.send(Some((request, responder, cx))).map_err(|_| Error::internal_error())
            },
            on_receive_request!(),
        )
        .on_receive_notification(
            async move |_: CancelNotification, _| cancel.send(None).map_err(|_| Error::internal_error()),
            on_receive_notification!(),
        );
    let script = async {
        for expected in ["first", "second", "exit"] {
            let (request, responder, cx) = turns.recv().await.flatten().ok_or_else(Error::invalid_request)?;
            let [ContentBlock::Text(text)] = request.prompt.as_slice() else { return Err(Error::invalid_params()) };
            assert_eq!(text.text, expected);
            if expected == "exit" {
                return Ok(responder);
            }
            let option = PermissionOption::new("allow", "Allow", PermissionOptionKind::AllowOnce);
            let tool = ToolCall::new(expected, "Continue?");
            let permission = cx.prepare_request(RequestPermissionRequest::new(
                request.session_id.clone(),
                tool.into(),
                vec![option],
            ));
            if expected == "second" {
                permission.detach()?;
                assert!(matches!(turns.recv().await, Some(None)));
                responder.respond(PromptResponse::new(StopReason::Cancelled))?;
                continue;
            }
            let RequestPermissionOutcome::Selected(choice) = permission.block_task().await?.outcome else {
                return Err(Error::invalid_request());
            };
            assert_eq!(choice.option_id.0.as_ref(), "allow");
            let update = SessionUpdate::AgentMessageChunk(ContentChunk::new("allowed".into()));
            cx.send_notification(SessionNotification::new(request.session_id, update))?;
            responder.respond(PromptResponse::new(StopReason::EndTurn))?;
        }
        Err(Error::invalid_request())
    };
    // Keep the final responder alive until the connection has been dropped.
    let exit = tokio::select! {
        result = agent.connect_to(Stdio::new()) => return result,
        result = script => result?,
    };
    drop(exit);
    Ok(())
}
