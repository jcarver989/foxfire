use super::{Outcome, resources::read};
#[cfg(not(target_arch = "wasm32"))]
use crate::agent::UploadError;
use crate::agent::{Agent, AgentError, AgentExt, Attachment, Delivery, SettingValue};
use crate::files::{InvalidPath, RepoPath};
use agent_client_protocol::v2::schema::SessionConfigOptionValue;
use foxfire_acp::artifact::ArtifactId;
use foxfire_acp::client::LoadError;
use foxfire_acp::conversation::ConversationId;
use foxfire_core::composer::attachment::AttachmentOrigin;
use foxfire_core::composer::submission::Submission;
use foxfire_core::session_core::{Intent, ViewInput};
use foxfire_runtime::{BlockHandle, CallError, Client};
use thiserror::Error;
#[cfg(not(target_arch = "wasm32"))]
use tokio::task::spawn_blocking;

#[derive(Debug, Error)]
pub(super) enum CommandError {
    #[error("Delivery unknown. Check the conversation before sending again.")]
    UnknownDelivery,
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
    let result = match agent {
        Some(agent) => run(&agent, intent).await,
        None => Err(CommandError::Unavailable),
    };
    result.unwrap_or_else(|error| Outcome::Inputs(vec![ViewInput::Failed(error.to_string())]))
}

pub(super) async fn submit(
    agent: &BlockHandle<Agent>,
    draft: Submission,
    key: String,
) -> Result<Delivery, CommandError> {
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
    attachments.extend(draft.links.into_iter().map(|link| Attachment::Link {
        name: link.name,
        uri: link.uri,
        mime_type: link.mime_type.map(|mime_type| mime_type.to_string()),
        size: link.size,
    }));
    Ok(agent.submit(draft.text, attachments, draft.meta, Some(key)).await?)
}

async fn run(agent: &BlockHandle<Agent>, intent: Intent) -> Result<Outcome, CommandError> {
    match intent {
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
