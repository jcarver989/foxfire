use super::{
    Activity, Agent, AgentConfig, AgentError, AgentState, Answer, HistoryPage, PageCursor, PendingRequest,
    SavedSession, SettingValue, launch::launch, transcript::History,
};
use crate::artifact::{Publication, Sources};
use crate::session::{Extension, Publisher};
use agent_client_protocol::v2::schema::{
    CancelSessionNotification, SessionConfigOptionCategory, SessionConfigOptionValue, SessionUpdate,
    SetSessionConfigOptionRequest,
};
use foxfire_acp::artifact::comment::ResolveCommentParams;
use foxfire_acp::client::AcpEvent;
use foxfire_acp::conversation::{ConversationContent, NoticeLevel};
use foxfire_core::command::{AgentCommand, Command, CommandResult, Reply};
use foxfire_core::composer::submission::Submission;
use foxfire_core::connection::Session;
use foxfire_core::elicitation::{Elicitation, ElicitationId, form_content};
use foxfire_core::runtime::LiveSession;
use foxfire_core::session_config_view::LocalConfigKind;
use foxfire_core::session_core::{Effect, Input, SessionCore, SessionCoreConfig, ViewAction};
use foxfire_core::session_model::SessionSetting;
use foxfire_runtime::{
    BlockHandle, BlockKey, Completion, Context, Factory, Instance, Runtime, RuntimeBuilder, RuntimeError, block_impl,
};
use std::path::PathBuf;
use tokio::sync::{mpsc, oneshot};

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

    pub(crate) async fn embed(
        builder: RuntimeBuilder,
        session: Session,
        view: Publisher,
    ) -> Result<(Runtime, BlockHandle<Agent>, SessionCoreConfig), RuntimeError> {
        let sources = Sources::default();
        let (offer, mut requests) = mpsc::unbounded_channel();
        let runtime = sources
            .register(builder)
            .register(Agent::bind(Factory::new(move |_: AgentConfig| {
                let (send, receive) = oneshot::channel::<AgentActor>();
                let _ = offer.send(send);
                async move { receive.await.map_err(|_| RuntimeError::Closed) }
            })))
            .build()?;
        let open = Self::ensure(&runtime);
        let supply = async {
            let request = requests.recv().await.ok_or(RuntimeError::Closed)?;
            let (mut actor, config) = AgentActor::from_session(session, sources);
            let mut view = view;
            while let Some(event) = actor.session.runtime.try_next_event() {
                actor.session.receive(Input::Event(event));
            }
            view.effects = actor.session.dispatch();
            actor.publication.update(actor.session.core.conversation());
            actor.history = History::private();
            actor.view = Some(view);
            actor.publish_view();
            request.send(actor).map_err(|_| RuntimeError::Closed)?;
            Ok(config)
        };
        let (agent, config) = tokio::try_join!(open, supply)?;
        Ok((runtime, agent, config))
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
    view: Option<Publisher>,
}

impl Instance for AgentActor {
    type Contract = Agent;
    fn initial_state(&self) -> AgentState {
        AgentState {
            name: self.session.core.session().agent_name().into(),
            session_id: self.session.core.session_id().to_string(),
            activity: self.activity(),
            queued: self.session.core.queued_prompts().len(),
            completed_turns: 0,
            transcript: self.session.core.conversation().id(),
            revision: self.session.core.conversation().revision(),
            pending: self.pending(),
            settings: self.session.core.session().config_options().to_vec(),
            listing_sessions: false,
            list_revision: 0,
            sessions: Vec::new(),
        }
    }

    async fn shutdown(self) {
        drop(self.publication);
        self.session.shutdown().await;
    }

    async fn next_turn(&mut self) -> Option<Completion<Self>> {
        let input = if let Some(view) = &mut self.view {
            tokio::select! {
                input = self.session.runtime.next() => input,
                request = view.commands.recv() => {
                    let request = request?;
                    return Some(Box::new(move |actor,cx| actor.native(request,cx)));
                }
                permit = view.updates.reserve(), if view.dirty => {
                    drop(permit.ok()?);
                    return Some(Box::new(|actor,_| actor.publish_view()));
                }
            }
        } else {
            self.session.runtime.next().await
        };
        if matches!(input, Input::Event(AcpEvent::ConnectionClosed)) {
            return None;
        }
        Some(Box::new(move |actor, cx| actor.receive(input, cx)))
    }
}

impl AgentActor {
    fn new(session: Session, sources: Sources) -> Self {
        Self::from_session(session, sources).0
    }

    fn from_session(session: Session, sources: Sources) -> (Self, SessionCoreConfig) {
        let handle = session.client().handle.clone();
        let (config, runtime) = session.into_core();
        let session = LiveSession { core: SessionCore::new(config.clone()), runtime }.concurrent_questions();
        let publication = sources.publish(session.core.conversation().id(), handle);
        (Self { session, history: History::default(), publication, view: None }, config)
    }

    fn publish_view(&mut self) {
        if let Some(view) = &mut self.view {
            view.publish(&self.session.core);
        }
    }

    fn native(&mut self, (command, source, done): Extension, cx: &mut Context<Self>) {
        if let Some(source) = source {
            self.session.runtime.set_review_override(Some(source));
        }
        let core = &mut self.session.core;
        match command {
            Command::View(action) => match action {
                ViewAction::Submit(origin, draft) => core.submit(origin, draft),
                ViewAction::Suggestion(origin, index) => core.send_suggestion(origin, index),
                ViewAction::Answer(id, answer) => core.answer_elicitation(id, answer),
                ViewAction::Notice(NoticeLevel::Info, text) => core.notify(&text),
                ViewAction::Notice(NoticeLevel::Error, text) => core.report_error(&text),
                ViewAction::CancelWorkspacePick => core.cancel_workspace_pick(),
                ViewAction::Review(..) => unreachable!("the view owns the review outbox"),
            },
            Command::Agent(AgentCommand::ResumeSession { session_id, cwd }) => core.resume_session(&session_id, &cwd),
            Command::Agent(AgentCommand::ListWorkspaces { .. }) => core.begin_workspace_move(),
            Command::Agent(AgentCommand::MoveWorkspace { target, .. }) => core.move_workspace(target),
            command => self.session.runtime.dispatch(command),
        }
        self.commit(cx);
        let _ = done.send(());
    }

    fn pending(&self) -> Vec<PendingRequest> {
        self.session
            .core
            .questions()
            .map(|(id, session, question)| PendingRequest {
                id: id.0,
                session_id: session.map(str::to_owned),
                question: question.clone(),
            })
            .collect()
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
            Activity::Idle if core.waiting_for_response() => Activity::Working,
            activity => activity,
        }
    }

    fn receive(&mut self, input: Input, cx: &mut Context<Self>) {
        if matches!(input, Input::Result(CommandResult::PromptSearchResults { .. } | CommandResult::GitReview(_)))
            && let Some(view) = &self.view
        {
            let _ = view.replies.send(input);
            return;
        }
        if matches!(input, Input::Result(CommandResult::SessionsListed(_))) {
            cx.state_mut().listing_sessions = false;
            cx.state_mut().list_revision += 1;
        }
        let metadata = match &input {
            Input::Event(AcpEvent::SessionUpdate(notification)) => matches!(
                notification.update,
                SessionUpdate::AvailableCommandsUpdate(_) | SessionUpdate::PromptSuggestionsUpdate(_)
            ),
            _ => true,
        };
        self.session.receive(input);
        self.publish(cx, metadata);
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        self.publish(cx, true);
    }

    fn publish(&mut self, cx: &mut Context<Self>, metadata: bool) {
        for effect in self.session.dispatch() {
            match &effect {
                Effect::TurnFinished => cx.state_mut().completed_turns += 1,
                Effect::SessionSettingsChanged(SessionSetting::ConfigOptions) => {
                    cx.state_mut().settings = self.session.core.session().config_options().to_vec();
                }
                Effect::Reply(_, Reply::SessionsListed(sessions)) => {
                    cx.state_mut().sessions = sessions
                        .iter()
                        .filter(|s| s.cwd.0 == self.session.core.session().working_dir())
                        .map(|s| SavedSession { id: s.session_id.to_string(), title: s.title.clone() })
                        .collect();
                }
                _ => {}
            }
            if let Some(view) = &mut self.view
                && !matches!(
                    effect,
                    Effect::TurnFinished
                        | Effect::SessionChanged
                        | Effect::SessionSettingsChanged(SessionSetting::ConfigOptions)
                        | Effect::ElicitationRequested
                        | Effect::ElicitationDismissed
                )
            {
                view.effects.push(effect);
            }
        }
        if metadata || self.view.as_ref().is_some_and(|v| !v.effects.is_empty()) {
            self.publish_view();
        }
        let conversation = self.session.core.conversation();
        if let Some(delta) = self.history.update(conversation, cx.state()) {
            let switched = delta.patch.id() != cx.state().transcript;
            if switched {
                cx.state_mut().sessions.clear();
            }
            if switched
                || delta.patch.items.iter().any(|item| matches!(item.content(), ConversationContent::Artifact(_)))
            {
                self.publication.update(conversation);
            }
            cx.state_mut().transcript = delta.patch.id();
            cx.state_mut().revision = delta.patch.revision();
            cx.emit(delta);
        }
        let state = cx.state_mut();
        if !self.session.core.questions().map(|(id, _, _)| id.0).eq(state.pending.iter().map(|q| q.id)) {
            state.pending = self.pending();
        }
        state.session_id = self.session.core.session_id().to_string();
        state.queued = self.session.core.queued_prompts().len();
        state.activity = self.activity();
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

    async fn submit(
        &mut self,
        text: String,
        attachments: Vec<super::Attachment>,
        cx: &mut Context<Self>,
    ) -> Result<(), AgentError> {
        if attachments.is_empty() {
            return self.enqueue(text, cx);
        }
        if !self.session.core.foreground().is_idle() || self.session.core.queued_prompts().len() >= 64 {
            return Err(AgentError::Busy);
        }
        let prepared = super::attachment::prepare(self.session.core.session(), text, attachments).await?;
        let result = prepared.submit(&mut self.session.core);
        self.commit(cx);
        result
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
        let valid = match (&question.question, &answer) {
            (Elicitation::Permission { options, .. }, Answer::Choose(id)) => options.iter().any(|o| &o.id == id),
            (Elicitation::Form { fields, .. }, Answer::Form(inputs)) => form_content(fields, inputs).is_some(),
            (Elicitation::Url { .. }, Answer::Accept)
            | (Elicitation::ArtifactReview(_), Answer::Review(_))
            | (_, Answer::Decline | Answer::Cancel) => true,
            _ => false,
        };
        if !valid {
            return Err(AgentError::InvalidInput);
        }
        self.session.core.answer_elicitation(ElicitationId(request_id), answer);
        self.commit(cx);
        Ok(())
    }

    fn resolve_comment(
        &mut self,
        session_id: String,
        number: u32,
        resolved: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), AgentError> {
        if session_id != cx.state().session_id {
            return Err(AgentError::InvalidInput);
        }
        self.session.core.resolve_comment(ResolveCommentParams { session_id: session_id.into(), number, resolved });
        self.commit(cx);
        Ok(())
    }

    fn configure(&mut self, id: String, value: SettingValue, cx: &mut Context<Self>) -> Result<(), AgentError> {
        if !self.session.core.foreground().is_idle() {
            return Err(AgentError::Busy);
        }
        let option = cx.state().settings.iter().find(|s| s.id == id).ok_or(AgentError::InvalidInput)?;
        let value = match (&option.kind, value) {
            (LocalConfigKind::Select(select), SettingValue::Selection(v))
                if select.accepts(&v)
                    || (option.category == Some(SessionConfigOptionCategory::ThoughtLevel)
                        && v == "default"
                        && !select.values.iter().any(|c| c.value == v)) =>
            {
                SessionConfigOptionValue::from(v.as_str())
            }
            (LocalConfigKind::Boolean { .. }, SettingValue::Boolean(b)) => SessionConfigOptionValue::from(b),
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

    fn list_sessions(&mut self, cx: &mut Context<Self>) -> Result<u64, AgentError> {
        if cx.state().listing_sessions {
            return Err(AgentError::Busy);
        }
        cx.state_mut().listing_sessions = true;
        self.session.core.list_sessions();
        self.commit(cx);
        Ok(cx.state().list_revision + 1)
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
        self.history.page(self.session.core.conversation(), cursor, limit)
    }
}
