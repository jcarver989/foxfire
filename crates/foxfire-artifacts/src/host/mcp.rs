use super::artifacts::ArtifactsHandle;
use super::file::ArtifactFile;
use agent_client_protocol::mcp_server::McpServer;
use agent_client_protocol::v2::schema::SessionId;
use agent_client_protocol::{Conductor, Error, RunWithConnectionTo, tool_fn};
use agent_client_protocol_rmcp::rmcp_3::McpServerExt;
use foxfire_acp::artifact::comment::CommentStatus;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, OnceLock};

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Submit {
    /// The files to show together, in presentation order.
    artifacts: Vec<File>,
    /// Answers to the user's comments, by number.
    #[serde(default)]
    replies: Vec<Reply>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct File {
    /// An absolute path or file:// URL on the agent's machine, to an HTML, PNG, JPEG, GIF or WebP file.
    url: String,
    /// What to call the artifact. Defaults to the file name.
    title: Option<String>,
}

/// The agent's answer to one of the user's comments.
#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct Reply {
    /// The comment's number.
    pub(crate) comment: u32,
    pub(crate) status: ReplyStatus,
    /// What to tell the user, shown beside the comment.
    pub(crate) note: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ReplyStatus {
    /// The change the comment asked for is made.
    Addressed,
    /// The user needs to decide, or answer a question, before it can be done.
    Question,
}

impl From<ReplyStatus> for CommentStatus {
    fn from(status: ReplyStatus) -> Self {
        match status {
            ReplyStatus::Addressed => Self::Addressed,
            ReplyStatus::Question => Self::Question,
        }
    }
}

/// Receipt returned by `submit_artifact`; the content itself goes only to the clients.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct Submitted {
    /// Each file's version, in submission order.
    pub(crate) versions: Vec<u32>,
    /// Comments still waiting for an answer.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) unanswered: Vec<u32>,
}

pub(crate) fn tool(
    session: Arc<OnceLock<SessionId>>,
    artifacts: ArtifactsHandle,
) -> McpServer<Conductor, impl RunWithConnectionTo<Conductor>> {
    McpServer::builder("foxfire")
        .tool_fn(
            "submit_artifact",
            include_str!("submit_artifact.md"),
            async move |input: Submit, _| {
                let id = session.get().ok_or_else(|| Error::invalid_request().data("the session is not open"))?;
                let mut snapshots = Vec::with_capacity(input.artifacts.len());
                for file in input.artifacts {
                    snapshots.push(ArtifactFile::locate(&file.url).await?.read(file.title).await?);
                }
                artifacts.submit(id.clone(), snapshots, input.replies).await
            },
            tool_fn!(),
        )
        .build()
}
