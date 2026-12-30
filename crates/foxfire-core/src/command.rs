use crate::composer::attachment::{AttachmentOutcome, PromptAttachment};
use crate::composer::submission::Submission;
use crate::session_core::ViewAction;
use crate::session_model::{WorkspaceAccess, WorkspaceStatus};
use agent_client_protocol::RawJsonRpcId;
use agent_client_protocol::v2::schema::{
    AuthStatusResponse, CancelSessionNotification, InitialSessionConfigOption, LoginAuthResponse, NewSessionResponse,
    PromptRequest, ResumeSessionResponse, SessionId, SessionInfo, SetSessionConfigOptionRequest,
    SetSessionConfigOptionResponse,
};
use clankerdiff_client::{ClientError, ClientState, ConnectionState, DiffReviewEvent, LookupReply};
use foxfire_acp::aether::{
    PromptSearchParams, PromptSearchResponse, SessionPreviewResponse, WorkspaceListResponse, WorkspaceMoveResponse,
    WorkspaceMoveTarget,
};
use foxfire_acp::artifact::comment::ResolveCommentParams;
use foxfire_acp::artifact::{ArtifactContent, ArtifactId};
use foxfire_acp::client::AcpClientError;
use foxfire_acp::conversation::ConversationId;
use foxfire_artifacts::client::{LoadError, Loaded};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone)]
pub enum Command {
    View(ViewAction),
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
    Prompt { request_id: RequestId, request: PromptRequest },
    Cancel(CancelSessionNotification),
    SetConfigOption { conversation_id: ConversationId, request: SetSessionConfigOptionRequest },
    AuthenticateMcpServer { session_id: SessionId, server_name: String },
    Authenticate { method_id: String },
    FetchAuthStatus,
    ListSessions,
    ResumeSession { session_id: SessionId, cwd: PathBuf },
    NewSession { cwd: PathBuf, config_options: Vec<InitialSessionConfigOption> },
    SearchPrompts(PromptSearchParams),
    SessionPreview { session_id: SessionId },
    ListWorkspaces { session_id: SessionId },
    MoveWorkspace { session_id: SessionId, target: WorkspaceMoveTarget },
    ResolveComment(ResolveCommentParams),
}

#[derive(Debug, Clone)]
pub enum GitReviewCommand {
    Open(ReviewSource),
    Event(Option<RequestId>, DiffReviewEvent),
    Close,
}

/// The session's default review source when the host has no configured override.
#[derive(Debug, Clone)]
pub enum ReviewSource {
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
    Reply(Option<RequestId>, Reply),
}

#[derive(Debug)]
pub enum Reply {
    SessionsListed(Vec<SessionInfo>),
    SessionPreviewLoaded { session_id: SessionId, result: Result<SessionPreviewResponse, AcpClientError> },
    AuthenticationCompleted { method_id: String, result: Result<LoginAuthResponse, AcpClientError> },
    GitReviewAction(Result<(), ClientError>),
    GitReviewLookup(LookupReply),
    SubmissionRestored(Submission),
    ReviewSubmitted,
    ArtifactLoaded(ArtifactContent),
}

/// Terminal publication for both workspace and configured review providers.
pub fn failed_review(error: ClientError) -> Arc<ClientState> {
    Arc::new(ClientState { connection: ConnectionState::Failed(error), ..ClientState::default() })
}

impl Reply {
    /// Preserve lookup identity even when a review connection is unavailable.
    pub fn disconnected_review(event: DiffReviewEvent) -> Self {
        match event {
            DiffReviewEvent::Lookup(lookup) => {
                Self::GitReviewLookup(LookupReply::new(lookup, Err(ClientError::Disconnected.to_string())))
            }
            _ => Self::GitReviewAction(Err(ClientError::Disconnected)),
        }
    }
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
