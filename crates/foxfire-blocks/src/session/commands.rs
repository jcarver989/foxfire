use super::{
    Outcome, failed,
    resources::{read, submit_review},
};
use crate::agent::{Agent, AgentError, AgentExt, Attachment, SettingValue};
use crate::files::{InvalidPath, RepoPath};
use crate::review::DeliveryError;
use agent_client_protocol::v2::schema::SessionConfigOptionValue;
use foxfire_acp::artifact::ArtifactId;
use foxfire_artifacts::client::LoadError;
use foxfire_core::command::{AgentCommand, Command, CommandResult, Reply};
use foxfire_core::composer::attachment::AttachmentOrigin;
use foxfire_core::composer::submission::Submission;
use foxfire_core::session_core::{Input, ViewAction};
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
    Review(#[from] DeliveryError),
    #[error(transparent)]
    Path(#[from] InvalidPath),
    #[error("{0}")]
    Unsupported(&'static str),
    #[cfg(not(target_arch = "wasm32"))]
    #[error("{0}")]
    Upload(String),
}

pub(super) async fn artifact(client: Client, agent: Option<BlockHandle<Agent>>, id: ArtifactId) -> Option<Input> {
    let result = match agent {
        Some(agent) => read(&client, &agent, id).await,
        None => Err(LoadError::Unavailable(CommandError::Unavailable.to_string())),
    };
    Some(Input::Result(CommandResult::ArtifactLoaded { id, result }))
}

pub(super) async fn execute(client: Client, agent: Option<BlockHandle<Agent>>, command: Command) -> Outcome {
    match command {
        Command::View(ViewAction::Submit(origin, draft)) => {
            Outcome::Inputs(match submit(agent.as_ref(), &draft).await {
                Ok(()) => Vec::new(),
                Err(error) => {
                    vec![Input::Result(CommandResult::Reply(origin, Reply::SubmissionRestored(draft))), failed(&error)]
                }
            })
        }
        command => {
            run(&client, agent.as_ref(), command).await.unwrap_or_else(|error| Outcome::Inputs(vec![failed(&error)]))
        }
    }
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
                    .map_err(|_| CommandError::Unsupported("Could not read the attachment"))?
                    .map_err(CommandError::Upload)?;
                attachments.push(attachment);
            }
            #[cfg(target_arch = "wasm32")]
            return Err(CommandError::Unsupported("Browser files must be uploaded before submission"));
        }
    }
    agent.submit(draft.text.clone(), attachments).await?;
    Ok(())
}

async fn run(client: &Client, agent: Option<&BlockHandle<Agent>>, command: Command) -> Result<Outcome, CommandError> {
    let agent = agent.ok_or(CommandError::Unavailable)?;
    match command {
        Command::View(ViewAction::Review(origin, submission)) => {
            submit_review(client, agent, submission).await?;
            return Ok(Outcome::Inputs(vec![Input::Result(CommandResult::Reply(origin, Reply::ReviewSubmitted))]));
        }
        Command::View(ViewAction::Answer(id, answer)) => agent.answer(id.0, answer).await,
        Command::Agent(AgentCommand::ResolveComment(params)) => {
            agent.resolve_comment(params.session_id.to_string(), params.number, params.resolved).await
        }
        Command::Agent(AgentCommand::Cancel(_)) => agent.cancel().await,
        Command::Agent(AgentCommand::NewSession { .. }) => agent.new_session().await,
        Command::Agent(AgentCommand::ResumeSession { session_id, .. }) => {
            agent.resume_session(session_id.to_string()).await
        }
        Command::Agent(AgentCommand::ListSessions) => return Ok(Outcome::Listing(agent.list_sessions().await?)),
        Command::Agent(AgentCommand::SetConfigOption { request, .. }) => {
            let value = match request.value {
                SessionConfigOptionValue::Id { value } => SettingValue::Selection(value.to_string()),
                SessionConfigOptionValue::Boolean { value } => SettingValue::Boolean(value),
                _ => return Err(CommandError::Unsupported("Unsupported setting")),
            };
            agent.configure(request.config_id.to_string(), value).await
        }
        _ => return Err(CommandError::Unsupported("Command unavailable on this remote agent")),
    }?;
    Ok(Outcome::Inputs(Vec::new()))
}
