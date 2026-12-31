pub(crate) use agent_client_protocol::Error;
pub(crate) use agent_client_protocol::v2::schema::{
    self as acp, BooleanPropertySchema, CreateElicitationRequest, CreateElicitationResponse, ElicitationAction,
    ElicitationFormMode, ElicitationSchema, ElicitationSessionScope, ElicitationUrlMode, SessionId,
    StringPropertySchema,
};
use clankerdiff_core::{RepoPath, git_patch_from_texts};
pub(crate) use foxfire_acp::aether::SelectOptionMeta;
use foxfire_acp::aether::{AETHER_META_NAMESPACE, PromptSearchResponse};
pub(crate) use foxfire_acp::aether::{
    ContextClearedParams, McpNotification, McpRequest, McpServerAuthCapability, McpServerStatus, McpServerStatusEntry,
    PromptSearchParams, PromptSearchResult, SessionPreviewParams, WorkspaceEntry, WorkspaceListParams,
    WorkspaceListResponse, WorkspaceMoveParams, WorkspaceMoveResponse, WorkspaceMoveTarget,
};
pub(crate) use foxfire_acp::client::AcpEvent;
pub(crate) use foxfire_acp::testing::{
    FakeAgent, choices, idle_notification, mode_select, model_choice, model_picker, model_select, on_session,
    option_group, plan, prompt_search_hit, prompt_search_response, running_state, select, session_preview, spawned,
    thought_level_select, user_message,
};
use foxfire_core::composer::file_listing::{FileListing, RepoFiles};
pub(crate) use foxfire_core::session_core::CommandEntry;
use serde_json::{Value, json};
use std::sync::Arc;

pub(crate) use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
pub(crate) use foxfire_acp::artifact_review::ArtifactReviewElicitationMeta;
pub(crate) use foxfire_core::session_core::ForegroundOperation;
pub(crate) use foxfire_core::testing::{FakeGit, SessionCoreConfigBuilder};
pub(crate) use foxfire_tui::command::HostCommandResult;
pub(crate) use foxfire_tui::testing::{
    BackendEvent, ElicitationReply, InstrumentedBackend, TestUi, TestUiBuilder, buffer_text, context_cleared, has_cell,
    line_text, numbered_lines, position_of, render_surface, row_cells, row_containing, row_text, session_update,
    sub_agent_finished, sub_agent_started, sub_agent_tool_update, text_chunk, text_chunk_with_id, thought_chunk,
    tool_completed, tool_status,
};
pub(crate) use ratatui::buffer::{Buffer, Cell};
pub(crate) use ratatui::layout::Position;
pub(crate) use ratatui::style::{Color, Modifier};
use std::borrow::Cow;
pub(crate) use std::fmt::Write as FmtWrite;
pub(crate) use std::io::Write as IoWrite;
pub(crate) use std::path::{Path, PathBuf};
pub(crate) use std::time::{Duration, Instant};
pub(crate) use unicode_width::UnicodeWidthStr;

use clankerdiff_client::{ClientState, ConnectionState};
use clankerdiff_ratatui::diff::{DiffDocument, FileDiff};
pub(crate) use clankerdiff_ratatui::diff::{FileStatus, StageState};
pub(crate) use foxfire_acp::conversation::{ConversationContent, ConversationItem, ItemState, ToolCall, ToolStatus};
use foxfire_tui::screens::git_diff::GitDiffScreen;
pub(crate) use foxfire_tui::settings::UiSettings;
pub(crate) use foxfire_tui::surfaces::composer::Composer;
pub(crate) use foxfire_tui::surfaces::picker::SlashCommand;
pub(crate) use foxfire_tui::theme::Theme;
pub(crate) use foxfire_tui::view::syntax::highlight;

pub(crate) type Step = fn(&mut TestUi);

pub(crate) type ListSessions = acp::ListSessionsRequest;
pub(crate) type Resume = acp::ResumeSessionRequest;
pub(crate) type NewSession = acp::NewSessionRequest;
pub(crate) type Login = acp::LoginAuthRequest;
pub(crate) type Preview = SessionPreviewParams;
pub(crate) type Search = PromptSearchParams;
pub(crate) type ListWorkspaces = WorkspaceListParams;
pub(crate) type MoveWorkspace = WorkspaceMoveParams;

pub(crate) fn sent_prompt(ui: &mut TestUi) -> acp::PromptRequest {
    ui.agent().received::<acp::PromptRequest>().try_recv().expect("the agent received a prompt")
}

pub(crate) fn sent_any_prompt(ui: &mut TestUi) -> bool {
    ui.agent().received::<acp::PromptRequest>().try_recv().is_ok()
}

pub(crate) fn prompt_text(request: &acp::PromptRequest) -> Option<&str> {
    match request.prompt.first()? {
        acp::ContentBlock::Text(text) => Some(&text.text),
        _ => None,
    }
}

pub(crate) fn agent_error(message: &str) -> Error {
    Error::new(-32603, message)
}

pub(crate) fn form_elicitation(
    server_name: &str,
    message: &str,
    schema: ElicitationSchema,
) -> CreateElicitationRequest {
    CreateElicitationRequest::new(
        ElicitationFormMode::new(ElicitationSessionScope::new("test-session"), schema),
        message,
    )
    .meta(server_meta(server_name))
}

pub(crate) fn url_elicitation(server_name: &str, url: &str, elicitation_id: &str) -> CreateElicitationRequest {
    CreateElicitationRequest::new(
        ElicitationUrlMode::new(ElicitationSessionScope::new("test-session"), elicitation_id.to_string(), url),
        "Open this URL to authorize MCP server access.",
    )
    .meta(server_meta(server_name))
}

fn server_meta(server_name: &str) -> acp::Meta {
    acp::Meta::from_iter([(AETHER_META_NAMESPACE.to_string(), json!({ "mcpServer": server_name }))])
}

pub(crate) fn accepted_content(response: &CreateElicitationResponse) -> Value {
    let ElicitationAction::Accept(accept) = &response.action else {
        panic!("expected an accepted elicitation, got {:?}", response.action);
    };
    match &accept.content {
        Some(content) => serde_json::to_value(content).expect("elicitation content is JSON-serializable"),
        None => Value::Null,
    }
}

pub(crate) fn message_texts(app: &TestUi) -> impl Iterator<Item = String> + '_ {
    app.app().core().conversation().items().iter().filter_map(|item| match item.content() {
        ConversationContent::User(_) => item.text().map(Cow::into_owned),
        ConversationContent::Notice(notice) => Some(notice.text.clone()),
        _ => None,
    })
}

pub(crate) fn sonnet_model() -> acp::SessionConfigOption {
    model_select("claude-sonnet", &[("claude-sonnet", "Claude Sonnet")])
}

pub(crate) fn status_ui() -> TestUi {
    TestUiBuilder::new().session(|session| session.config_options(vec![sonnet_model()])).dimensions(120, 15).build()
}

pub(crate) fn config_update(options: Vec<acp::SessionConfigOption>) -> AcpEvent {
    session_update(acp::SessionUpdate::ConfigOptionUpdate(acp::ConfigOptionUpdate::new(options)))
}

pub(crate) fn mcp_notification(servers: Vec<McpServerStatusEntry>) -> AcpEvent {
    AcpEvent::McpNotification(McpNotification::ServerStatus { servers })
}

pub(crate) fn select_option(id: &str, current: &str) -> acp::SessionConfigOption {
    select(id, id, current, &unlabelled(&[current]))
}

pub(crate) fn reasoning_option(current: &str, levels: &[&str]) -> acp::SessionConfigOption {
    thought_level_select(current, &unlabelled(levels))
}

pub(crate) fn mode_option(current: &str, modes: &[&str]) -> acp::SessionConfigOption {
    mode_select(current, &unlabelled(modes))
}

pub(crate) fn open_mention_picker(ui: &mut TestUi) {
    ui.key(key(KeyCode::Char('@')));
    while ui.app().core().files() == FileListing::Pending {
        ui.settle_tasks();
    }
}

pub(crate) fn open_file_picker(composer: &mut Composer, files: &[&str]) {
    composer.open_file_picker();
    let mut paths: Vec<_> = files.iter().map(|file| RepoPath::new(*file).expect("a repository path")).collect();
    paths.sort();
    composer.on_files_listed(FileListing::Listed(RepoFiles { root: "/workspace".into(), paths: paths.into() }));
}

pub(crate) fn assert_shell_command_highlighted(ui: &mut TestUi, tool: &str, command: &str) {
    let conversation = ui.conversation();
    let row = row_containing(&conversation, command).expect("rendered shell command");
    let text = row_text(&conversation, row);
    assert!(text.contains(&format!("{tool} {command}")), "command should share the tool row: {text:?}");
    let start = text[..text.find(command).expect("command position")].width();
    let cells = row_cells(&conversation, row);
    assert_eq!(cells[start - 1].bg, Color::Reset, "the gap before the command should not set a background");
    let command_cells: Vec<_> =
        cells[start..start + command.width()].iter().filter(|cell| cell.symbol() != " ").collect();
    assert!(command_cells.iter().all(|cell| cell.bg == Color::Reset), "command should sit on the terminal background");
    let keyword = command_cells.iter().find(|cell| cell.symbol() == "i").expect("if keyword");
    let variable = command_cells.iter().find(|cell| cell.symbol() == "$").expect("shell variable");
    assert_ne!(keyword.fg, variable.fg, "shell keywords and variables should use distinct token colors");
}

pub(crate) fn plan_meta(markdown: &str) -> ArtifactReviewElicitationMeta {
    ArtifactReviewElicitationMeta::new(Some(PathBuf::from("/tmp/plan.md")), "Review /tmp/plan.md", markdown)
}

/// Opens `/settings` and then the menu row labelled `label`, wherever it sits.
pub(crate) fn open_settings_row(ui: &mut TestUi, label: &str) {
    ui.run_command("/settings");
    ui.click_text(label);
}

pub(crate) fn open_workspace_picker(ui: &mut TestUi, workspaces: Vec<WorkspaceEntry>) {
    ui.run_command("/move");
    ui.answer::<ListWorkspaces>(Ok(WorkspaceListResponse { workspaces }));
}

pub(crate) fn move_to_other_workspace(ui: &mut TestUi) {
    open_workspace_picker(
        ui,
        vec![workspace_entry("/home/user/code/current", true), workspace_entry("/home/user/code/other", false)],
    );
    ui.key(key(KeyCode::Enter));
}

pub(crate) fn workspace_moved(ui: &mut TestUi, new_cwd: &str) -> WorkspaceMoveParams {
    ui.answer::<MoveWorkspace>(Ok(WorkspaceMoveResponse { new_cwd: PathBuf::from(new_cwd) }))
}

pub(crate) fn session_loaded(
    ui: &mut TestUi,
    config_options: Vec<acp::SessionConfigOption>,
) -> acp::ResumeSessionRequest {
    ui.answer::<Resume>(Ok(acp::ResumeSessionResponse::new().config_options(config_options)))
}

pub(crate) fn new_session_created(ui: &mut TestUi, session_id: &str, config_options: Vec<acp::SessionConfigOption>) {
    ui.answer::<NewSession>(Ok(acp::NewSessionResponse::new(session_id.to_string()).config_options(config_options)));
}

pub(crate) fn assert_sets_config_option(ui: &mut TestUi, id: &str, value: &str) {
    let request = ui
        .agent()
        .received::<acp::SetSessionConfigOptionRequest>()
        .try_recv()
        .expect("the agent was asked to change a setting");
    assert_eq!(request.config_id, acp::SessionConfigId::new(id.to_string()));
    assert_eq!(request.value, acp::SessionConfigOptionValue::id(value));
}

pub(crate) fn assert_authenticates_mcp_server(ui: &mut TestUi, name: &str) {
    let request = ui.agent().received::<McpRequest>().try_recv().expect("the agent was asked to authenticate a server");
    assert!(matches!(&request, McpRequest::Authenticate { server_name, .. } if server_name == name), "{request:?}");
}

pub(crate) fn take_applied_theme(ui: &mut TestUi) -> UiSettings {
    ui.applied_themes().into_iter().next().expect("the app should ask to apply a theme")
}

pub(crate) fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

pub(crate) fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

pub(crate) fn tool_call(id: &str, title: &str) -> AcpEvent {
    session_update(acp::SessionUpdate::ToolCallUpdate(acp::ToolCallUpdate::new(id.to_string()).title(title)))
}

pub(crate) fn context_usage(used: u64, limit: u64) -> AcpEvent {
    session_update(acp::SessionUpdate::UsageUpdate(acp::UsageUpdate::new().used(used).size(limit)))
}

pub(crate) fn tool_completed_with_diff_contents(id: &str, old: &str, new: &str) -> AcpEvent {
    let diff = text_diff("/src/main.rs", old, new);
    session_update(acp::SessionUpdate::ToolCallUpdate(
        acp::ToolCallUpdate::new(id.to_string()).content(vec![diff.into()]).status(acp::ToolCallStatus::Completed),
    ))
}

pub(crate) fn session_info(id: &str, cwd: &str, title: &str, updated_at: &str) -> acp::SessionInfo {
    acp::SessionInfo::new(SessionId::new(id), cwd)
        .title(Some(title.to_string()))
        .updated_at(Some(updated_at.to_string()))
}

pub(crate) fn workspace_entry(path: &str, is_current: bool) -> WorkspaceEntry {
    WorkspaceEntry { path: PathBuf::from(path), is_current }
}

pub(crate) fn search(ui: &mut TestUi, query: &str, results: Vec<PromptSearchResult>) {
    start_search(ui, query);
    answer_search(ui, query, Ok(prompt_search_response(query, results)));
}

pub(crate) fn start_search(ui: &mut TestUi, query: &str) {
    ui.key(ctrl('r'));
    ui.type_text(query);
}

pub(crate) fn answer_search(ui: &mut TestUi, query: &str, response: Result<PromptSearchResponse, Error>) {
    loop {
        let (request, responder) = ui.held::<Search>();
        if request.query == query {
            return ui.respond(responder, response);
        }
        let _ = responder.respond(prompt_search_response(&request.query, Vec::new()));
    }
}

/// A git review screen that installed `state`, the way the app installs each
/// review update.
pub(crate) fn screen_showing(state: &ClientState) -> GitDiffScreen {
    let mut screen = GitDiffScreen::new();
    screen.install(state);
    screen
}

/// A git review screen showing `files` in a connected review.
pub(crate) fn git_diff_screen(files: Vec<FileDiff>) -> GitDiffScreen {
    let document = DiffDocument { repo_root: "/workspace".into(), files, ..DiffDocument::default() };
    screen_showing(&ClientState {
        connection: ConnectionState::Connected,
        snapshot: Some(Arc::new(document)),
        ..ClientState::default()
    })
}

/// Choices whose labels are just their values.
pub(crate) fn unlabelled<'a>(values: &[&'a str]) -> Vec<(&'a str, &'a str)> {
    values.iter().map(|&value| (value, value)).collect()
}

pub(crate) fn text_diff(path: &str, old: &str, new: &str) -> acp::Diff {
    let diff_text = git_patch_from_texts(path, Some(old), Some(new)).expect("valid text diff");
    acp::Diff::new(vec![acp::DiffChange::modify(acp::AbsolutePath::new(path))])
        .with_patch(diff_text.map(acp::DiffPatch::new))
}
