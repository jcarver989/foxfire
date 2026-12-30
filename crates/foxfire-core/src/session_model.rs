use crate::session_config_view::{LocalConfigKind, LocalConfigOption, LocalConfigView};
use crate::session_core::SessionCoreConfig;
use agent_client_protocol::v2::schema as acp;
use foxfire_acp::aether::{AetherCapabilities, McpServerStatus, McpServerStatusEntry};
use std::path::{Path, PathBuf};

/// Workspace presentation supplied by the host, independently of ACP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceStatus {
    pub display_dir: String,
    pub git_ref: Option<String>,
}

#[derive(Clone)]
pub struct SessionModel {
    agent_name: String,
    working_dir: PathBuf,
    workspace_access: WorkspaceAccess,
    workspace_status: WorkspaceStatus,
    session_capabilities: Option<acp::SessionCapabilities>,
    capabilities: AetherCapabilities,
    config_options: Vec<LocalConfigOption>,
    auth_methods: Vec<acp::AuthMethod>,
    supports_auth_status: bool,
    auth_status: Option<acp::AuthStatusResponse>,
    server_statuses: Vec<McpServerStatusEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionSetting {
    ConfigOptions,
    AuthStatus,
    ServerStatuses,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WorkspaceAccess {
    #[default]
    Local,
    Remote,
}

pub fn initial_workspace_status(cwd: &Path) -> WorkspaceStatus {
    WorkspaceStatus { display_dir: cwd.display().to_string(), git_ref: None }
}

/// Sign-in methods the agent can complete without a separate terminal.
pub fn agent_sign_in_methods(methods: &[acp::AuthMethod]) -> impl Iterator<Item = &acp::AuthMethodAgent> {
    methods.iter().filter_map(|method| match method {
        acp::AuthMethod::Agent(method) => Some(method),
        _ => None,
    })
}

impl SessionModel {
    pub fn agent_name(&self) -> &str {
        &self.agent_name
    }

    pub fn workspace_access(&self) -> WorkspaceAccess {
        self.workspace_access
    }

    pub fn working_dir(&self) -> &Path {
        &self.working_dir
    }

    pub fn capabilities(&self) -> &AetherCapabilities {
        &self.capabilities
    }

    pub fn config_options(&self) -> &[LocalConfigOption] {
        &self.config_options
    }

    pub fn auth_methods(&self) -> &[acp::AuthMethod] {
        &self.auth_methods
    }

    pub fn supports_auth_status(&self) -> bool {
        self.supports_auth_status
    }

    pub fn auth_status(&self) -> Option<&acp::AuthStatusResponse> {
        self.auth_status.as_ref()
    }

    pub fn workspace_status(&self) -> &WorkspaceStatus {
        &self.workspace_status
    }

    pub fn server_statuses(&self) -> &[McpServerStatusEntry] {
        &self.server_statuses
    }

    pub fn unhealthy_server_count(&self) -> usize {
        self.server_statuses.iter().filter(|server| !matches!(server.status, McpServerStatus::Connected { .. })).count()
    }

    pub(crate) fn takes_initial_config_options(&self) -> bool {
        self.session_capabilities.as_ref().is_some_and(|session| session.options.is_some())
    }

    pub(crate) fn takes_skill_references(&self) -> bool {
        self.prompt_capabilities().is_some_and(|prompt| prompt.skill.is_some())
    }

    fn prompt_capabilities(&self) -> Option<&acp::PromptCapabilities> {
        self.session_capabilities.as_ref()?.prompt.as_ref()
    }

    pub(crate) fn media_support_error(&self, blocks: &[acp::ContentBlock]) -> Option<String> {
        let requires_image = blocks.iter().any(|block| matches!(block, acp::ContentBlock::Image(_)));
        let requires_audio = blocks.iter().any(|block| matches!(block, acp::ContentBlock::Audio(_)));

        if !requires_image && !requires_audio {
            return None;
        }

        if requires_image && self.prompt_capabilities().is_none_or(|prompt| prompt.image.is_none()) {
            return Some("ACP agent does not support image input.".to_string());
        }
        if requires_audio && self.prompt_capabilities().is_none_or(|prompt| prompt.audio.is_none()) {
            return Some("ACP agent does not support audio input.".to_string());
        }

        let selected_meta = LocalConfigView::new(&self.config_options).selected_model_metadata();
        if requires_image && selected_meta.iter().any(|meta| meta.supports_image == Some(false)) {
            return Some("Current model selection does not support image input.".to_string());
        }
        if requires_audio && selected_meta.iter().any(|meta| meta.supports_audio == Some(false)) {
            return Some("Current model selection does not support audio input.".to_string());
        }

        None
    }

    /// An attached workspace does not expose the host's credentials or native capabilities.
    pub fn remote(
        agent_name: String,
        config_options: Vec<LocalConfigOption>,
        workspace_status: WorkspaceStatus,
    ) -> Self {
        Self {
            agent_name,
            working_dir: workspace_status.display_dir.clone().into(),
            workspace_access: WorkspaceAccess::Remote,
            workspace_status,
            session_capabilities: None,
            capabilities: AetherCapabilities::default(),
            config_options,
            auth_methods: Vec::new(),
            supports_auth_status: false,
            auth_status: None,
            server_statuses: Vec::new(),
        }
    }

    pub(crate) fn from_config(config: SessionCoreConfig) -> Self {
        let SessionCoreConfig {
            initialize_response,
            session_response,
            working_dir,
            workspace_status,
            workspace_access,
        } = config;
        Self {
            capabilities: AetherCapabilities::of(&initialize_response.capabilities),
            supports_auth_status: initialize_response
                .capabilities
                .auth
                .as_ref()
                .is_some_and(|auth| auth.status.is_some()),
            workspace_access,
            agent_name: initialize_response.info.title.unwrap_or(initialize_response.info.name),
            working_dir,
            workspace_status,
            session_capabilities: initialize_response.capabilities.session,
            config_options: session_response.config_options.into_iter().map(LocalConfigOption::from_acp).collect(),
            auth_methods: initialize_response.auth_methods,
            auth_status: None,
            server_statuses: Vec::new(),
        }
    }

    pub(crate) fn update_server_statuses(&mut self, statuses: Vec<McpServerStatusEntry>) {
        self.server_statuses = statuses;
    }

    pub(crate) fn set_auth_status(&mut self, auth_status: acp::AuthStatusResponse) {
        self.auth_status = Some(auth_status);
    }

    pub(crate) fn set_config_options(&mut self, options: Vec<LocalConfigOption>) {
        self.config_options = options;
    }

    pub(crate) fn update_config_options(&mut self, config_options: Vec<acp::SessionConfigOption>) {
        self.config_options = config_options.into_iter().map(LocalConfigOption::from_acp).collect();
    }

    pub(crate) fn update_config_option_value(&mut self, config_id: &str, value: &str) -> bool {
        let select = self.config_options.iter_mut().find(|option| option.id == config_id).and_then(|option| {
            match &mut option.kind {
                LocalConfigKind::Select(select) => Some(select),
                LocalConfigKind::Boolean { .. } => None,
            }
        });
        let Some(select) = select else {
            return false;
        };
        value.clone_into(&mut select.current_value);
        true
    }

    pub(crate) fn set_working_dir(&mut self, working_dir: PathBuf) {
        self.workspace_status = initial_workspace_status(&working_dir);
        self.working_dir = working_dir;
    }

    pub fn set_workspace_status(&mut self, workspace_status: WorkspaceStatus) {
        self.workspace_status = workspace_status;
    }
}
