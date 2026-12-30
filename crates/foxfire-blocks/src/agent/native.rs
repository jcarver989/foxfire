use super::{
    Activity, Agent, AgentConfig, AgentError, AgentState, Answer, Choice, HistoryPage, PageCursor, PendingRequest,
    SavedSession, Setting, SettingValue, launch::launch, transcript::History,
};
use crate::artifact::{Publication, Sources};
use agent_client_protocol::v2::schema::{
    CancelSessionNotification, SessionConfigOptionValue, SetSessionConfigOptionRequest,
};
use foxfire_acp::client::AcpEvent;

use foxfire_core::command::{CommandResult, Reply};
use foxfire_core::composer::submission::Submission;
use foxfire_core::connection::Session;
use foxfire_core::elicitation::{Elicitation, ElicitationAnswer, ElicitationId, accept_content};
use foxfire_core::runtime::LiveSession;
use foxfire_core::session_config_view::LocalConfigKind;
use foxfire_core::session_core::{Effect, Input};
use foxfire_core::session_model::SessionSetting;
use foxfire_runtime::{
    BlockHandle, BlockKey, Completion, Context, Factory, Instance, Runtime, RuntimeBuilder, RuntimeError, block_impl,
};

use std::path::PathBuf;

/// Host-only launch settings, kept out of the catalog and instance config.
pub struct AgentHost {
    root: PathBuf,
    command: Vec<String>,
}

impl AgentHost {
    /// The command includes the executable as its first element.
    pub fn new(root: PathBuf, command: Vec<String>) -> Self {
        Self { root, command }
    }

    /// Install the process factory before building the runtime.
    pub fn register(self, builder: RuntimeBuilder) -> RuntimeBuilder {
        Self::register_with(builder, move || launch(self.root.clone(), self.command.clone()))
    }

    /// Install an embedded session factory with the same resource access as a process host.
    pub fn register_with<T>(builder: RuntimeBuilder, open: impl Fn() -> T + Send + Sync + 'static) -> RuntimeBuilder
    where
        T: Future<Output = Result<Session, RuntimeError>> + Send + 'static,
    {
        let sources = Sources::default();
        sources.register(builder).register(Agent::bind(Factory::new(move |_: AgentConfig| {
            let session = open();
            let sources = sources.clone();
            async move { session.await.map(|session| AgentActor::new(session, sources)) }
        })))
    }

    /// Start the shared runtime-owned instance, or attach to the existing one.
    pub async fn ensure(runtime: &Runtime) -> Result<BlockHandle<Agent>, RuntimeError> {
        runtime.client().ensure::<Agent>(BlockKey::parse("agent/default")?, AgentConfig::default()).await
    }
}

struct AgentActor {
    session: LiveSession,
    history: History,
    publication: Publication,
}

impl Instance for AgentActor {
    type Contract = Agent;
    fn initial_state(&self) -> AgentState {
        AgentState {
            name: self.session.core.session().agent_name().into(),
            session_id: self.session.core.session_id().to_string(),
            activity: self.activity(),
            queued: self.session.core.queued_prompts().len(),
            transcript: self.history.transcript(),
            revision: self.history.revision(),
            pending: Vec::new(),
            settings: self.settings(),
            listing_sessions: false,
            sessions: Vec::new(),
        }
    }

    async fn shutdown(self) {
        drop(self.publication);
        self.session.shutdown().await;
    }

    async fn next_turn(&mut self) -> Option<Completion<Self>> {
        let input = self.session.runtime.next().await;
        if matches!(input, Input::Event(AcpEvent::ConnectionClosed)) {
            return None;
        }
        Some(Box::new(move |actor, cx| actor.receive(input, cx)))
    }
}

impl AgentActor {
    fn new(session: Session, sources: Sources) -> Self {
        let mut history = History::new();
        let publication = sources.publish(history.transcript(), &session);
        let session = LiveSession::start(session).concurrent_questions();
        history.update(session.core.conversation());
        Self { session, history, publication }
    }

    fn activity(&self) -> Activity {
        let core = &self.session.core;
        if core.elicitation().is_some() {
            return Activity::RequiresAction;
        }
        if !core.foreground().is_idle() {
            return Activity::Switching;
        }
        match core.conversation().activity() {
            Activity::Idle if core.is_agent_busy() => Activity::Working,
            activity => activity,
        }
    }

    fn settings(&self) -> Vec<Setting> {
        self.session
            .core
            .session()
            .config_options()
            .iter()
            .map(|option| {
                let (value, choices) = match &option.kind {
                    LocalConfigKind::Boolean { current_value } => (SettingValue::Boolean(*current_value), Vec::new()),
                    LocalConfigKind::Select(select) => (
                        SettingValue::Selection(select.current_value.clone()),
                        select
                            .values
                            .iter()
                            .filter(|v| !v.is_disabled)
                            .map(|v| Choice {
                                id: v.value.clone(),
                                name: v.name.clone(),
                                description: v.description.clone(),
                            })
                            .collect(),
                    ),
                };
                Setting { id: option.id.clone(), name: option.name.clone(), value, choices }
            })
            .collect()
    }

    fn receive(&mut self, input: Input, cx: &mut Context<Self>) {
        if matches!(input, Input::Result(CommandResult::SessionsListed(_))) {
            cx.state_mut().listing_sessions = false;
        }
        self.session.receive(input);
        self.commit(cx);
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        for effect in self.session.dispatch() {
            match effect {
                Effect::SessionSettingsChanged(SessionSetting::ConfigOptions) => {
                    cx.state_mut().settings = self.settings();
                }
                Effect::Reply(_, Reply::SessionsListed(sessions)) => {
                    cx.state_mut().sessions = sessions
                        .into_iter()
                        .filter(|s| s.cwd.0 == self.session.core.session().working_dir())
                        .map(|s| SavedSession { id: s.session_id.to_string(), title: s.title })
                        .collect();
                }
                _ => {}
            }
        }
        if let Some(delta) = self.history.update(self.session.core.conversation()) {
            self.publication.update(&delta, &self.session.core);
            if delta.transcript != cx.state().transcript {
                cx.state_mut().sessions.clear();
            }
            cx.state_mut().transcript = delta.transcript.clone();
            cx.state_mut().revision = delta.to;
            cx.emit(delta);
        }
        let state = cx.state_mut();
        if !self.session.core.questions().map(|(id, _, _)| id.0).eq(state.pending.iter().map(|q| q.id)) {
            state.pending = self
                .session
                .core
                .questions()
                .map(|(id, session, question)| PendingRequest {
                    id: id.0,
                    session_id: session.map(str::to_owned),
                    question: question.clone(),
                })
                .collect();
        }
        state.session_id = self.session.core.session_id().to_string();
        state.queued = self.session.core.queued_prompts().len();
        state.activity = self.activity();
    }

    fn require_idle(&self) -> Result<(), AgentError> {
        if self.session.core.is_agent_busy()
            || !self.session.core.foreground().is_idle()
            || self.session.core.elicitation().is_some()
        {
            Err(AgentError::Busy)
        } else {
            Ok(())
        }
    }
}

#[block_impl(super::Agent)]
impl AgentActor {
    fn prompt(&mut self, text: String, cx: &mut Context<Self>) -> Result<(), AgentError> {
        self.require_idle()?;
        self.enqueue(text, cx)
    }

    fn enqueue(&mut self, text: String, cx: &mut Context<Self>) -> Result<(), AgentError> {
        if text.trim().is_empty() {
            return Err(AgentError::InvalidInput);
        }
        if !self.session.core.foreground().is_idle() || self.session.core.queued_prompts().len() >= 64 {
            return Err(AgentError::Busy);
        }
        self.session.core.submit(None, Submission { text, ..Submission::default() });
        self.commit(cx);
        Ok(())
    }

    fn cancel(&mut self, cx: &mut Context<Self>) -> Result<(), AgentError> {
        if !self.session.core.foreground().is_idle() && self.session.core.elicitation().is_none() {
            return Err(AgentError::Busy);
        }
        self.session.core.cancel(CancelSessionNotification::new(self.session.core.session_id().clone()));
        self.commit(cx);
        Ok(())
    }

    fn answer(&mut self, request_id: u64, answer: Answer, cx: &mut Context<Self>) -> Result<(), AgentError> {
        let question = cx.state().pending.iter().find(|q| q.id == request_id).ok_or(AgentError::UnknownRequest)?;
        let result = match (&question.question, answer) {
            (Elicitation::Permission { options, .. }, Answer::Choose(id)) if options.iter().any(|o| o.id == id) => {
                ElicitationAnswer::Choose(id)
            }
            (Elicitation::Form { fields, .. }, Answer::Form(inputs)) if fields.len() == inputs.len() => {
                accept_content(fields.iter().zip(inputs)).map_err(|_| AgentError::InvalidInput)?
            }
            (Elicitation::Url { .. }, Answer::Accept) => ElicitationAnswer::Accept(None),
            (Elicitation::ArtifactReview(_), Answer::Review(review)) => ElicitationAnswer::review(&review),
            (_, Answer::Decline) => ElicitationAnswer::Decline,
            (_, Answer::Cancel) => ElicitationAnswer::Cancel,
            _ => return Err(AgentError::InvalidInput),
        };
        self.session.core.answer_elicitation(ElicitationId(request_id), result);
        self.commit(cx);
        Ok(())
    }

    fn configure(&mut self, id: String, value: SettingValue, cx: &mut Context<Self>) -> Result<(), AgentError> {
        if !self.session.core.foreground().is_idle() {
            return Err(AgentError::Busy);
        }
        let option = cx.state().settings.iter().find(|s| s.id == id).ok_or(AgentError::InvalidInput)?;
        let value = match (&option.value, value) {
            (SettingValue::Selection(_), SettingValue::Selection(v)) if option.choices.iter().any(|c| c.id == v) => {
                SessionConfigOptionValue::from(v.as_str())
            }
            (SettingValue::Boolean(_), SettingValue::Boolean(b)) => SessionConfigOptionValue::from(b),
            _ => return Err(AgentError::InvalidInput),
        };
        self.session.core.set_config_option(SetSessionConfigOptionRequest::new(
            self.session.core.session_id().clone(),
            id,
            value,
        ));
        self.commit(cx);
        Ok(())
    }

    fn new_session(&mut self, cx: &mut Context<Self>) -> Result<(), AgentError> {
        self.require_idle()?;
        self.session.core.new_session();
        self.commit(cx);
        Ok(())
    }

    fn list_sessions(&mut self, cx: &mut Context<Self>) -> Result<(), AgentError> {
        if cx.state().listing_sessions {
            return Err(AgentError::Busy);
        }
        cx.state_mut().listing_sessions = true;
        self.session.core.list_sessions();
        self.commit(cx);
        Ok(())
    }

    fn resume_session(&mut self, session_id: String, cx: &mut Context<Self>) -> Result<(), AgentError> {
        self.require_idle()?;
        if !cx.state().sessions.iter().any(|s| s.id == session_id) {
            return Err(AgentError::InvalidInput);
        }
        let cwd = self.session.core.session().working_dir().to_owned();
        self.session.core.resume_session(&session_id.into(), &cwd);
        self.commit(cx);
        Ok(())
    }

    fn history(&mut self, cursor: Option<PageCursor>, limit: Option<u32>) -> Result<HistoryPage, AgentError> {
        self.history.page(cursor, limit)
    }
}
