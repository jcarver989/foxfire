use crate::composer::attachment::{AttachmentOutcome, PromptAttachment};
use crate::session_model::{WorkspaceAccess, WorkspaceStatus};
use agent_client_protocol::RawJsonRpcId;
use agent_client_protocol::v2::schema::{
    AuthStatusResponse, ContentBlock, IdempotencyKey, InitialSessionConfigOption, LoginAuthResponse,
    NewSessionResponse, ResumeSessionResponse, SessionConfigOptionValue, SessionId, SessionInfo,
    SetSessionConfigOptionResponse,
};
use clankerdiff_client::{ClientError, ClientState, DiffReviewEvent, LookupReply};
use foxfire_acp::aether::{
    PromptSearchParams, PromptSearchResponse, SessionPreviewResponse, WorkspaceListResponse, WorkspaceMoveResponse,
    WorkspaceMoveTarget,
};
use foxfire_acp::artifact::comment::ResolveCommentParams;
use foxfire_acp::artifact::{ArtifactContent, ArtifactId};
use foxfire_acp::chat::{
    ChatChannelHistoryParams, ChatChannelJoinParams, ChatChannelJoinResponse, ChatChannelPage, ChatChannelPostParams,
    ChatChannelPostResponse, ChatChannelReadParams,
};
use foxfire_acp::client::AcpClientError;
use foxfire_acp::conversation::ConversationId;
use foxfire_artifacts::client::{LoadError, Loaded};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone)]
pub enum Command {
    Agent(AgentCommand),
    GitReview(GitReviewCommand),
    PrepareSubmission {
        attachments: Vec<PromptAttachment>,
        access: WorkspaceAccess,
    },
    /// Reads a local working directory's status for an agent that does not report it.
    ReadWorkspaceStatus {
        cwd: PathBuf,
    },
    LoadArtifact {
        session_id: SessionId,
        id: ArtifactId,
    },
}

#[derive(Debug, Clone)]
pub enum AgentCommand {
    Prompt {
        request_id: RequestId,
        session_id: SessionId,
        content: Vec<ContentBlock>,
        sources: Vec<i64>,
        idempotency_key: IdempotencyKey,
    },
    Cancel {
        session_id: SessionId,
    },
    SetConfigOption {
        conversation_id: ConversationId,
        session_id: SessionId,
        config_id: String,
        value: SessionConfigOptionValue,
    },
    AuthenticateMcpServer {
        session_id: SessionId,
        server_name: String,
    },
    Authenticate {
        method_id: String,
    },
    FetchAuthStatus,
    ListSessions,
    ResumeSession {
        session_id: SessionId,
        cwd: PathBuf,
    },
    NewSession {
        cwd: PathBuf,
        config_options: Vec<InitialSessionConfigOption>,
    },
    SearchPrompts(PromptSearchParams),
    SessionPreview {
        session_id: SessionId,
    },
    ListWorkspaces {
        session_id: SessionId,
    },
    MoveWorkspace {
        session_id: SessionId,
        target: WorkspaceMoveTarget,
    },
    FetchWorkspaceStatus {
        session_id: SessionId,
        cwd: PathBuf,
    },
    Chat(ChatCommand),
    ResolveComment(ResolveCommentParams),
}

#[derive(Debug, Clone)]
pub enum ChatCommand {
    Join(ChatChannelJoinParams),
    Post(ChatChannelPostParams),
    History(ChatChannelHistoryParams),
    Read(ChatChannelReadParams),
}

#[derive(Debug, Clone)]
pub enum GitReviewCommand {
    Open(ReviewSource),
    Event(DiffReviewEvent),
    Close,
}

/// The session's default review source when the host has no configured override.
#[derive(Debug, Clone)]
pub enum ReviewSource {
    Agent { session_id: SessionId },
    Local(PathBuf),
    Unavailable(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RequestId(u64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptRejection {
    Cancelled,
    Failed(String),
    Interrupted,
}

#[derive(Debug)]
pub enum CommandResult {
    Prompt {
        request_id: RequestId,
        result: Result<(), PromptRejection>,
    },
    Notified(Result<(), AcpClientError>),
    ConfigOptionsUpdated {
        conversation_id: ConversationId,
        result: Result<SetSessionConfigOptionResponse, AcpClientError>,
    },
    NewSession(Result<NewSessionResponse, AcpClientError>),
    ResumeSession {
        session_id: SessionId,
        result: Result<ResumeSessionResponse, AcpClientError>,
    },
    SessionsListed(Result<Vec<SessionInfo>, AcpClientError>),
    AuthStatusFetched(Result<AuthStatusResponse, AcpClientError>),
    PromptSearchResults {
        query: String,
        result: Result<PromptSearchResponse, AcpClientError>,
    },
    WorkspacesListed(Result<WorkspaceListResponse, AcpClientError>),
    WorkspaceMoved(Result<WorkspaceMoveResponse, AcpClientError>),
    GitReview(Arc<ClientState>),
    SubmissionPrepared(AttachmentOutcome),
    WorkspaceResolved {
        cwd: PathBuf,
        status: WorkspaceStatus,
    },
    BackgroundFailed(String),
    ElicitationWithdrawn(RawJsonRpcId),
    ArtifactLoaded {
        id: ArtifactId,
        result: Result<ArtifactContent, LoadError>,
    },
    Chat {
        session_id: SessionId,
        reply: ChatReply,
    },
    Reply(Reply),
}

#[derive(Debug)]
pub enum ChatReply {
    Joined(Result<ChatChannelJoinResponse, AcpClientError>),
    Posted { key: String, result: Result<ChatChannelPostResponse, AcpClientError> },
    History(Result<ChatChannelPage, AcpClientError>),
}

#[derive(Debug)]
pub enum Reply {
    SessionsListed(Vec<SessionInfo>),
    SessionPreviewLoaded { session_id: SessionId, result: Result<SessionPreviewResponse, AcpClientError> },
    AuthenticationCompleted { method_id: String, result: Result<LoginAuthResponse, AcpClientError> },
    GitReviewAction(Result<(), ClientError>),
    GitReviewLookup(LookupReply),
}

impl From<Loaded> for CommandResult {
    fn from(Loaded { id, result }: Loaded) -> Self {
        Self::ArtifactLoaded { id, result }
    }
}

impl RequestId {
    pub fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}
