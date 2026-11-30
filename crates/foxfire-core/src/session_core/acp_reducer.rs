use super::{CommandEntry, Effect, ForegroundOperation, SessionCore, TurnEnd};
use crate::elicitation::{Elicitation, PendingElicitation, form_fields};
use crate::session_model::SessionSetting;
use agent_client_protocol::v2::schema::{
    self as acp, CreateElicitationRequest, CreateElicitationResponse, ElicitationAction, ElicitationMode,
    RequestPermissionResponse, SessionUpdate,
};
use foxfire_acp::aether::McpNotification;
use foxfire_acp::aether::source_mcp_server_name;
use foxfire_acp::artifact_review::ArtifactReviewElicitationMeta;
use foxfire_acp::client::AcpEvent;
use foxfire_acp::conversation::TurnFinished;

impl SessionCore {
    pub(super) fn on_acp_event(&mut self, event: AcpEvent) {
        let current = self.is_current(&event);
        if let Some(TurnFinished { stop_reason }) = self.conversation.apply_event(&event) {
            self.end_turn(match stop_reason {
                Some(acp::StopReason::Cancelled) => TurnEnd::Cancelled,
                _ => TurnEnd::Finished,
            });
        }
        match event {
            AcpEvent::SessionUpdate(notification) if current => self.on_session_update(&notification.update),
            AcpEvent::ContextCleared(_) if current => {
                self.foreground.take_prepared_prompt();
            }
            AcpEvent::ElicitationRequest { params, responder } => {
                if let Some(elicitation) = classify(*params) {
                    self.ask(PendingElicitation::new(responder.raw_id().clone(), elicitation, move |answer| {
                        let _ = responder.respond(CreateElicitationResponse::new(answer.into_action()));
                    }));
                } else {
                    tracing::warn!("Declining an elicitation whose mode or schema is unsupported");
                    let _ = responder.respond(CreateElicitationResponse::new(ElicitationAction::Decline));
                }
            }
            AcpEvent::PermissionRequest { params, responder } => {
                self.ask(PendingElicitation::new(
                    responder.raw_id().clone(),
                    Elicitation::permission(&params),
                    move |answer| {
                        let _ = responder.respond(RequestPermissionResponse::new(answer.into_outcome()));
                    },
                ));
            }
            AcpEvent::McpNotification(notification) => self.on_mcp_notification(&notification),
            AcpEvent::AuthStatusUpdated(update) => {
                self.set_auth_status(acp::AuthStatusResponse::new(update.state).accounts(update.accounts));
            }
            AcpEvent::ConnectionClosed => {
                self.interrupt_prompts();
                self.foreground = ForegroundOperation::Idle;
                self.ended_turn = None;
                self.dismiss_elicitation();
                self.git_review = super::GitReview::Closed;
                self.effects.push(Effect::ConnectionClosed);
            }
            AcpEvent::ChatChannelEvent(payload) if payload.session_id == *self.session_id() => {
                if let Some(chat) = &mut self.chat {
                    chat.apply(payload.event);
                }
            }
            AcpEvent::GitDiffEvent(_)
            | AcpEvent::Artifact(_)
            | AcpEvent::ChatChannelEvent(_)
            | AcpEvent::SessionUpdate(_)
            | AcpEvent::ContextCleared(_) => {}
        }
        if current {
            self.announce_if_settled();
        }
    }

    pub(super) fn ask(&mut self, pending: PendingElicitation) {
        self.elicitation = Some(pending);
        self.effects.push(Effect::ElicitationRequested);
    }

    fn on_mcp_notification(&mut self, notification: &McpNotification) {
        let McpNotification::ServerStatus { servers } = notification;
        self.session.update_server_statuses(servers);
        self.settings_changed(SessionSetting::ServerStatuses);
    }

    fn is_current(&self, event: &AcpEvent) -> bool {
        event.session_id().is_none_or(|session_id| session_id == self.session_id())
            || matches!(self.foreground, ForegroundOperation::CreatingSession { .. })
    }

    fn on_session_update(&mut self, update: &SessionUpdate) {
        match update {
            SessionUpdate::AvailableCommandsUpdate(update) => {
                self.available_commands = update.available_commands.iter().map(command_entry).collect();
            }
            SessionUpdate::PromptSuggestionsUpdate(update) => {
                self.prompt_suggestions.clone_from(&update.suggestions);
            }
            SessionUpdate::ConfigOptionUpdate(update) => {
                self.session.update_config_options(update.config_options.clone());
                self.settings_changed(SessionSetting::ConfigOptions);
            }
            _ => {}
        }
    }
}

fn classify(request: CreateElicitationRequest) -> Option<Elicitation> {
    let source = source_mcp_server_name(request.meta.as_ref()).unwrap_or("Agent").to_owned();
    let message = request.message;
    match request.mode {
        ElicitationMode::Form(form) => match ArtifactReviewElicitationMeta::from_meta(request.meta.as_ref()) {
            Some(meta) => Some(Elicitation::ArtifactReview(meta)),
            None => form_fields(&form.requested_schema).map(|fields| Elicitation::Form { source, message, fields }),
        },
        ElicitationMode::Url(url) => Some(Elicitation::Url { source, message, url: url.url }),
        _ => None,
    }
}

fn command_entry(command: &acp::AvailableCommand) -> CommandEntry {
    let input = match command {
        acp::AvailableCommand::Command(command) => command.input.as_ref(),
        _ => None,
    };
    let skill = matches!(command, acp::AvailableCommand::Skill(_));
    CommandEntry {
        name: command.name().to_string(),
        description: command.description().to_string(),
        skill,
        has_input: input.is_some() || skill,
        hint: match input {
            Some(acp::AvailableCommandInput::Text(input)) => Some(input.hint.clone()),
            _ => None,
        },
    }
}
