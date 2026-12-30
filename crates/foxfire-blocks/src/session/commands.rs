use super::{Outcome, resources::read};
#[cfg(not(target_arch = "wasm32"))]
use crate::agent::UploadError;
use crate::agent::{Agent, AgentError, AgentExt, Attachment, SettingValue};
use crate::files::{InvalidPath, RepoPath};
use agent_client_protocol::v2::schema::SessionConfigOptionValue;
use foxfire_acp::artifact::ArtifactId;
use foxfire_acp::client::LoadError;
use foxfire_acp::conversation::ConversationId;
use foxfire_core::command::Reply;
use foxfire_core::composer::attachment::AttachmentOrigin;
use foxfire_core::composer::submission::Submission;
use foxfire_core::session_core::{Intent, ViewInput};
use foxfire_runtime::{BlockHandle, CallError, Client};
use thiserror::Error;
#[cfg(not(target_arch = "wasm32"))]
use tokio::task::spawn_blocking;

#[derive(Debug, Error)]
enum CommandError {
    #[error("Agent unavailable")]
    Unavailable,
    #[error(transparent)]
    Agent(#[from] CallError<AgentError>),
    #[error(transparent)]
    Path(#[from] InvalidPath),
    #[error("{0}")]
    Unsupported(&'static str),
    #[cfg(not(target_arch = "wasm32"))]
    #[error(transparent)]
    Upload(#[from] UploadError),
}

pub(super) async fn artifact(client: Client, transcript: Option<ConversationId>, id: ArtifactId) -> Option<ViewInput> {
    let result = match transcript {
        Some(transcript) => read(&client, transcript, id).await,
        None => Err(LoadError::Unavailable(CommandError::Unavailable.to_string())),
    };
    Some(ViewInput::ArtifactLoaded { id, result })
}

pub(super) async fn execute(agent: Option<BlockHandle<Agent>>, intent: Intent) -> Outcome {
    let result = match (&agent, intent) {
        (agent, Intent::Submit(origin, draft)) => match submit(agent.as_ref(), &draft).await {
            Ok(()) => Ok(Outcome::Done),
            Err(error) => {
                let restored = ViewInput::Reply(origin, Reply::SubmissionRestored(draft));
                return Outcome::Inputs(vec![restored, ViewInput::Failed(error.to_string())]);
            }
        },
        (Some(agent), intent) => run(agent, intent).await,
        (None, _) => Err(CommandError::Unavailable),
    };
    result.unwrap_or_else(|error| Outcome::Inputs(vec![ViewInput::Failed(error.to_string())]))
}

async fn submit(agent: Option<&BlockHandle<Agent>>, draft: &Submission) -> Result<(), CommandError> {
    let agent = agent.ok_or(CommandError::Unavailable)?;
    if !draft.links.is_empty() {
        return Err(CommandError::Unsupported("Remote prompts cannot include external resource links"));
    }
    let mut attachments =
        draft.comments.iter().cloned().map(|comment| Attachment::Comment { comment }).collect::<Vec<_>>();
    for file in draft.mentions.iter().chain(&draft.media) {
        if file.origin == AttachmentOrigin::Agent {
            let path = RepoPath::parse(&file.display_name)?;
            attachments.push(Attachment::File { path });
        } else {
            #[cfg(not(target_arch = "wasm32"))]
            {
                let file = file.clone();
                let attachment = spawn_blocking(move || Attachment::from_client_file(&file))
                    .await
                    .map_err(|_| CommandError::Unsupported("Could not read the attachment"))??;
                attachments.push(attachment);
            }
            #[cfg(target_arch = "wasm32")]
            return Err(CommandError::Unsupported("Browser files must be uploaded before submission"));
        }
    }
    let key = draft.idempotency_key.as_ref().map(ToString::to_string);
    agent.submit(draft.text.clone(), attachments, draft.meta.clone(), key).await?;
    Ok(())
}

async fn run(agent: &BlockHandle<Agent>, intent: Intent) -> Result<Outcome, CommandError> {
    match intent {
        Intent::Review(origin, submission) => {
            agent.submit(submission.formatted, Vec::new(), None, None).await?;
            return Ok(Outcome::Inputs(vec![ViewInput::Reply(origin, Reply::ReviewSubmitted)]));
        }
        Intent::Answer(id, answer) => agent.answer(id.0, answer).await,
        Intent::ResolveComment(params) => {
            agent.resolve_comment(params.session_id.to_string(), params.number, params.resolved).await
        }
        Intent::Cancel => agent.cancel().await,
        Intent::NewSession => agent.new_session().await,
        Intent::ResumeSession { session_id, .. } => agent.resume_session(session_id.to_string()).await,
        Intent::ListSessions => return Ok(Outcome::Listing(agent.list_sessions().await?)),
        Intent::SetConfigOption(request) => {
            let value = match request.value {
                SessionConfigOptionValue::Id { value } => SettingValue::Selection(value.to_string()),
                SessionConfigOptionValue::Boolean { value } => SettingValue::Boolean(value),
                _ => return Err(CommandError::Unsupported("Unsupported setting")),
            };
            agent.configure(request.config_id.to_string(), value).await
        }
        _ => return Err(CommandError::Unsupported("Command unavailable on this remote agent")),
    }?;
    Ok(Outcome::Done)
}
