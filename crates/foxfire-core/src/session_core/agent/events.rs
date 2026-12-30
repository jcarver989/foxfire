use super::{AgentSession, TurnEnd};
use crate::elicitation::{Elicitation, PendingElicitation, form_fields, into_outcome};
use crate::session_core::{CommandEntry, Effect, ForegroundOperation, SuggestedPrompt, suggestion_label};
use crate::session_model::SessionSetting;
use agent_client_protocol::v2::schema::{
    self as acp, CreateElicitationRequest, CreateElicitationResponse, ElicitationAction, ElicitationMode,
    RequestPermissionResponse, SessionUpdate,
};
use foxfire_acp::TurnOutcome;
use foxfire_acp::aether::McpNotification;
use foxfire_acp::aether::source_mcp_server_name;
use foxfire_acp::artifact_review::ArtifactReviewElicitationMeta;
use foxfire_acp::client::AcpEvent;

impl AgentSession {
    pub(super) fn on_event(&mut self, event: AcpEvent) {
        let current = self.is_current(&event);
        let source = event.session_id().map(ToString::to_string);
        if let Some(turn) = self.state.conversation.apply_event(&event)
            && !matches!(self.state.foreground, ForegroundOperation::ResumingSession { .. })
        {
            let outcome = turn.outcome();
            self.effects.push(Effect::TurnEnded(outcome));
            self.end_turn(if outcome == TurnOutcome::Cancelled { TurnEnd::Cancelled } else { TurnEnd::Finished });
        }
        match event {
            AcpEvent::SessionUpdate(notification) if current => self.on_session_update(&notification.update),
            AcpEvent::ContextCleared(_) if current => {
                self.state.foreground.take_prepared_prompt();
            }
            AcpEvent::ElicitationRequest { params, responder } => {
                if let Some(elicitation) = classify(*params) {
                    let request_id = responder.raw_id().clone();
                    let mut question = PendingElicitation::for_acp(request_id, elicitation, move |action| {
                        let _ = responder.respond(CreateElicitationResponse::new(action));
                    });
                    question.session = source;
                    self.state.questions.push(question);
                } else {
                    tracing::warn!("Declining an elicitation whose mode or schema is unsupported");
                    let _ = responder.respond(CreateElicitationResponse::new(ElicitationAction::Decline));
                }
            }
            AcpEvent::PermissionRequest { params, responder } => {
                let request_id = responder.raw_id().clone();
                let mut question =
                    PendingElicitation::new(request_id, Elicitation::permission(&params), move |answer| {
                        let _ = responder.respond(RequestPermissionResponse::new(into_outcome(answer)));
                    });
                question.session = source;
                self.state.questions.push(question);
            }
            AcpEvent::McpNotification(McpNotification::ServerStatus { servers }) => {
                self.state.session.update_server_statuses(servers);
                self.settings_changed(SessionSetting::ServerStatuses);
            }
            AcpEvent::AuthStatusUpdated(update) => {
                self.set_auth_status(acp::AuthStatusResponse::new(update.state).accounts(update.accounts));
            }
            AcpEvent::Artifact(_)
            | AcpEvent::SessionUpdate(_)
            | AcpEvent::ContextCleared(_)
            | AcpEvent::ConnectionClosed => {}
        }
        if current {
            self.announce_if_settled();
        }
    }

    fn is_current(&self, event: &AcpEvent) -> bool {
        event.session_id().is_none_or(|session_id| session_id == self.session_id())
            || matches!(self.state.foreground, ForegroundOperation::CreatingSession { .. })
    }

    fn on_session_update(&mut self, update: &SessionUpdate) {
        match update {
            SessionUpdate::AvailableCommandsUpdate(update) => {
                self.state.available_commands = update.available_commands.iter().map(command_entry).collect();
            }
            SessionUpdate::PromptSuggestionsUpdate(update) => {
                self.suggested.clone_from(&update.suggestions);
                let ids = self.next_suggestion..;
                self.state.prompt_suggestions = ids
                    .zip(&update.suggestions)
                    .map(|(id, suggestion)| SuggestedPrompt { id, label: suggestion_label(suggestion) })
                    .collect();
                self.next_suggestion += update.suggestions.len() as u64;
            }
            SessionUpdate::ConfigOptionUpdate(update) => {
                self.set_config_options(update.config_options.clone());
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
