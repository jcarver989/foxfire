use super::{
    Activity, Agent, AgentConfig, AgentError, AgentState, Answer, Attachment, Delivery, HistoryPage, LastTurn,
    PageCursor, PendingRequest, PromptSource, SavedSession, SettingValue, TranscriptDetail, TurnOutcome,
    launch::launch, transcript::History,
};
use crate::artifact::{Publication, Sources};
use crate::session::{Extension, Publisher};
use agent_client_protocol::v2::schema::{
    ContentBlock, IdempotencyKey, Meta, SessionConfigOptionCategory, SessionConfigOptionValue, SessionUpdate,
    SetSessionConfigOptionRequest,
};
use foxfire_acp::artifact::comment::ResolveCommentParams;
use foxfire_acp::client::AcpEvent;
use foxfire_acp::conversation::{ConversationContent, encoded_len};
use foxfire_acp::prompt::ComposerControls;
use foxfire_core::command::{CommandResult, Reply};
use foxfire_core::composer::submission::Submission;
use foxfire_core::connection::Session;
use foxfire_core::elicitation::{Elicitation, ElicitationId, form_content};
use foxfire_core::runtime::LiveSession;
use foxfire_core::session_config_view::LocalConfigKind;
use foxfire_core::session_core::{AgentInput, AgentSession, Effect, ForegroundOperation, SessionCoreConfig, ViewInput};
use foxfire_core::session_model::SessionSetting;
use foxfire_runtime::{
    BlockHandle, BlockKey, Completion, Context, Factory, Instance, Runtime, RuntimeBuilder, RuntimeError, block_impl,
};
use serde_json::{Map, Value};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};

/// Host-only launch settings, kept out of the catalog and instance config.
pub struct AgentHost {
    root: PathBuf,
    command: Vec<String>,
    detail: TranscriptDetail,
    activity: Option<ActivityObserver>,
}

type ActivityReport = dyn Fn(&AgentState, Option<&PromptSource>, Option<&LastTurn>) + Send + Sync;

#[derive(Clone)]
struct ActivityObserver {
    keys: Vec<String>,
    report: Arc<ActivityReport>,
    prompt: Option<PromptSource>,
    last_turn: Option<LastTurn>,
}

impl ActivityObserver {
    fn capture(&mut self, message_id: String, meta: Option<&Meta>) {
        let meta = meta.and_then(|meta| {
            let selected: Meta =
                self.keys.iter().filter_map(|key| Some((key.clone(), meta.get(key)?.clone()))).collect();
            (!selected.is_empty()).then_some(selected)
        });
        self.prompt = Some(PromptSource { message_id, meta });
    }

    fn publish(&self, state: &AgentState) {
        (self.report)(state, self.prompt.as_ref(), self.last_turn.as_ref());
    }
}

enum PromptContent {
    Draft(String, Vec<Attachment>),
    Suggestion(u64),
}

const MAX_QUEUED: usize = 64;
const MAX_RECEIPTS: usize = 256;
const MAX_META_BYTES: usize = 64 * 1024;

impl AgentHost {
    /// The command includes the executable as its first element.
    pub fn new(root: PathBuf, command: Vec<String>) -> Self {
        Self { root, command, detail: TranscriptDetail::default(), activity: None }
    }

    /// Choose what clients see of the conversation. Redacted unless set.
    pub fn transcripts(mut self, detail: TranscriptDetail) -> Self {
        self.detail = detail;
        self
    }

    /// Observe activity locally, with the current prompt and last turn holding only the requested metadata keys.
    /// The callback runs on the agent actor and must not block. It does not change client visibility.
    pub fn observe_activity(
        mut self,
        keys: Vec<String>,
        report: impl Fn(&AgentState, Option<&PromptSource>, Option<&LastTurn>) + Send + Sync + 'static,
    ) -> Self {
        self.activity = Some(ActivityObserver { keys, report: Arc::new(report), prompt: None, last_turn: None });
        self
    }

    /// Install the process factory before building the runtime.
    pub fn register(self, builder: RuntimeBuilder) -> RuntimeBuilder {
        let Self { root, command, detail, activity } = self;
        Self::register_factory(builder, detail, activity, move || launch(root.clone(), command.clone()))
    }

    /// Install an embedded session factory with the same resource access as a process host.
    pub fn register_with<T>(
        builder: RuntimeBuilder,
        detail: TranscriptDetail,
        open: impl Fn() -> T + Send + Sync + 'static,
    ) -> RuntimeBuilder
    where
        T: Future<Output = Result<Session, RuntimeError>> + Send + 'static,
    {
        Self::register_factory(builder, detail, None, open)
    }

    fn register_factory<T>(
        builder: RuntimeBuilder,
        detail: TranscriptDetail,
        activity: Option<ActivityObserver>,
        open: impl Fn() -> T + Send + Sync + 'static,
    ) -> RuntimeBuilder
    where
        T: Future<Output = Result<Session, RuntimeError>> + Send + 'static,
    {
        let sources = Sources::default();
        sources.register(builder).register(Agent::bind(Factory::new(move |_: AgentConfig| {
            let session = open();
            let sources = sources.clone();
            let activity = activity.clone();
            async move {
                let mut actor = AgentActor::start(session.await?, sources, Some(detail)).0;
                actor.observer = activity;
                Ok(actor)
            }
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
            let (mut actor, config, effects) = AgentActor::start(session, sources, None);
            actor.view = Some(view);
            for effect in effects {
                actor.show(effect);
            }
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
    observer: Option<ActivityObserver>,
    /// Prompts the agent answered, and whether it took them.
    receipts: VecDeque<(IdempotencyKey, bool)>,
}

impl Instance for AgentActor {
    type Contract = Agent;
    fn initial_state(&self) -> AgentState {
        let state = AgentState {
            name: self.session.core.session().agent_name().into(),
            session_id: self.session.core.session_id().to_string(),
            activity: self.activity(),
            controls: self.controls(),
            prompt: None,
            last_turn: None,
            completed_turns: 0,
            transcript: self.session.core.conversation().id(),
            pending: self.pending(),
            settings: self.session.core.session().config_options().to_vec(),
            listing_sessions: false,
            list_revision: 0,
            sessions: Vec::new(),
        };
        if let Some(observer) = &self.observer {
            observer.publish(&state);
        }
        state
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
        if matches!(input, AgentInput::Event(AcpEvent::ConnectionClosed)) {
            return None;
        }
        Some(Box::new(move |actor, cx| actor.receive(input, cx)))
    }
}

impl AgentActor {
    /// Take in the history a resumed session replays, so that none of it is mistaken for news.
    fn start(
        session: Session,
        sources: Sources,
        detail: Option<TranscriptDetail>,
    ) -> (Self, SessionCoreConfig, Vec<Effect>) {
        let handle = session.client().handle.clone();
        let (config, runtime) = session.into_core();
        let mut session = LiveSession { core: AgentSession::new(config.clone()), runtime };
        while let Some(event) = session.runtime.try_next_event() {
            session.receive(AgentInput::Event(event));
        }
        let effects = session.dispatch();
        let conversation = session.core.conversation();
        let mut publication = sources.publish(conversation.id(), handle);
        publication.update(conversation);
        let history = History::new(conversation, detail);
        (Self { session, history, publication, view: None, observer: None, receipts: VecDeque::new() }, config, effects)
    }

    /// Pass an effect to the embedded view, unless the shared state already tells it.
    fn show(&mut self, effect: Effect) {
        if let Some(view) = &mut self.view
            && !matches!(
                effect,
                Effect::TurnFinished
                    | Effect::TurnEnded(_)
                    | Effect::PromptSettled { .. }
                    | Effect::SessionSettingsChanged(SessionSetting::ConfigOptions)
            )
        {
            view.effects.push(effect);
        }
    }

    fn publish_view(&mut self) {
        if let Some(view) = &mut self.view {
            view.publish(&mut self.session.core);
        }
    }

    fn native(&mut self, (action, done): Extension, cx: &mut Context<Self>) {
        action(&mut self.session);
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

    fn controls(&self) -> ComposerControls {
        let mut controls = self.session.core.controls().as_ref().clone();
        if !self.history.shows_metadata() {
            for prompt in &mut controls.queued {
                prompt.meta = None;
            }
        }
        controls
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

    fn receive(&mut self, input: AgentInput, cx: &mut Context<Self>) {
        let input = match (input, &self.view) {
            (AgentInput::Result(CommandResult::PromptSearchResults { query, result }), Some(view)) => {
                let _ = view.replies.send(ViewInput::PromptSearch { query, result });
                return;
            }
            (input, _) => input,
        };
        if matches!(input, AgentInput::Result(CommandResult::SessionsListed(_))) {
            cx.state_mut().listing_sessions = false;
            cx.state_mut().list_revision += 1;
        }
        let metadata = match &input {
            AgentInput::Event(AcpEvent::SessionUpdate(notification)) => matches!(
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
        let mut report = metadata;
        for effect in self.session.dispatch() {
            match &effect {
                Effect::TurnFinished => cx.state_mut().completed_turns += 1,
                Effect::TurnEnded(outcome) => {
                    report = true;
                    let turn = Self::record_turn(*outcome, cx.state_mut());
                    if let Some(observer) = &mut self.observer {
                        observer.last_turn = Some(LastTurn { prompt: observer.prompt.clone(), ..turn });
                    }
                }
                Effect::PromptSettled { idempotency_key, accepted } => {
                    self.receipts.push_back((idempotency_key.clone(), *accepted));
                    if self.receipts.len() > MAX_RECEIPTS {
                        self.receipts.pop_front();
                    }
                }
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
            self.show(effect);
        }
        if metadata {
            self.publish_metadata(cx);
        }
        if metadata || self.view.as_ref().is_some_and(|v| !v.effects.is_empty()) {
            self.publish_view();
        }
        let conversation = self.session.core.conversation();
        if let Some(patch) = self.history.update(conversation) {
            let switched = patch.id() != cx.state().transcript;
            if switched {
                report = true;
                let state = cx.state_mut();
                state.sessions.clear();
                state.transcript = patch.id();
                state.prompt = None;
                if let Some(observer) = &mut self.observer {
                    observer.prompt = None;
                }
            }
            // Read the original edit before redaction or a frame-size resync discards it.
            if !matches!(self.session.core.foreground(), ForegroundOperation::ResumingSession { .. })
                && let Some(item) =
                    patch.items.iter().rev().find(|item| matches!(item.content(), ConversationContent::User(_)))
                && let ConversationContent::User(blocks) = item.content()
                && let Some(id) = item.message_id()
                && (conversation.items().last().is_some_and(|last| last.id() == item.id())
                    || cx.state().prompt.as_ref().is_some_and(|prompt| prompt.message_id == id.0.as_ref()))
            {
                report = true;
                let meta = blocks.iter().find_map(block_meta);
                if let Some(observer) = &mut self.observer {
                    observer.capture(id.to_string(), meta);
                }
                cx.state_mut().prompt = Some(PromptSource {
                    message_id: id.to_string(),
                    meta: meta.filter(|_| self.history.shows_metadata()).cloned(),
                });
            }
            if switched || patch.items.iter().any(|item| matches!(item.content(), ConversationContent::Artifact(_))) {
                self.publication.update(conversation);
            }
            cx.emit(self.history.delta(patch));
        }
        let core = &self.session.core;
        if !core.questions().map(|(id, _, _)| id.0).eq(cx.state().pending.iter().map(|q| q.id)) {
            report = true;
            cx.state_mut().pending = self.pending();
        }
        let (session_id, activity) = (&*core.session_id().0, self.activity());
        let state = cx.state();
        // Streamed text changes none of these; borrowing the state mutably would copy all of it per token.
        if (state.session_id.as_str(), state.activity) != (session_id, activity) {
            let state = cx.state_mut();
            state.session_id = session_id.to_string();
            state.activity = activity;
            report = true;
        }
        if report && let Some(observer) = &self.observer {
            observer.publish(cx.state());
        }
    }

    fn publish_metadata(&self, cx: &mut Context<Self>) {
        let controls = self.session.core.controls();
        let shown = &cx.state().controls;
        if controls.commands != shown.commands
            || controls.suggestions != shown.suggestions
            || !controls.queued.iter().map(|p| &p.idempotency_key).eq(shown.queued.iter().map(|p| &p.idempotency_key))
        {
            cx.state_mut().controls = self.controls();
        }
    }

    fn record_turn(outcome: TurnOutcome, state: &mut AgentState) -> LastTurn {
        let number = state.last_turn.as_ref().map_or(1, |turn| turn.number + 1);
        state.last_turn.insert(LastTurn { number, outcome, prompt: state.prompt.clone() }).clone()
    }

    /// What became of a submission this instance has already seen.
    fn receipt(&self, key: &IdempotencyKey) -> Result<Option<Delivery>, AgentError> {
        if self.session.core.queued_prompts().iter().any(|prompt| prompt.idempotency_key == *key) {
            return Ok(Some(Delivery::Queued));
        }
        match self.receipts.iter().find(|(settled, _)| settled == key) {
            Some((_, true)) => Ok(Some(Delivery::Accepted)),
            Some((_, false)) => Err(AgentError::Rejected),
            None => Ok(None),
        }
    }

    async fn enqueue(
        &mut self,
        content: PromptContent,
        meta: Option<Meta>,
        key: Option<String>,
        cx: &mut Context<Self>,
    ) -> Result<Delivery, AgentError> {
        let key = submission_key(key, meta.as_ref())?;
        if let Some(delivery) = self.receipt(&key)? {
            return Ok(delivery);
        }
        self.require_room()?;
        let draft = Submission { meta, idempotency_key: Some(key), ..Submission::default() };
        match content {
            PromptContent::Draft(text, attachments) => {
                let draft = Submission { text, ..draft };
                if !attachments.is_empty() {
                    super::attachment::prepare(self.session.core.session(), draft, attachments)
                        .await?
                        .submit(&mut self.session.core)?;
                } else if draft.text.trim().is_empty() {
                    return Err(AgentError::InvalidInput);
                } else {
                    self.session.core.submit(None, draft);
                }
            }
            PromptContent::Suggestion(id) => {
                if !self.session.core.send_suggestion(None, id, draft) {
                    return Err(AgentError::UnknownRequest);
                }
            }
        }
        self.commit(cx);
        Ok(Delivery::Queued)
    }

    fn require_room(&self) -> Result<(), AgentError> {
        let core = &self.session.core;
        if core.foreground().is_idle() && core.queued_prompts().len() < MAX_QUEUED {
            Ok(())
        } else {
            Err(AgentError::Busy)
        }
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
    async fn prompt(&mut self, text: String, cx: &mut Context<Self>) -> Result<(), AgentError> {
        self.require_idle()?;
        self.submit(text, Vec::new(), None, None, cx).await.map(|_| ())
    }

    async fn submit(
        &mut self,
        text: String,
        attachments: Vec<Attachment>,
        meta: Option<Map<String, Value>>,
        idempotency_key: Option<String>,
        cx: &mut Context<Self>,
    ) -> Result<Delivery, AgentError> {
        self.enqueue(PromptContent::Draft(text, attachments), meta, idempotency_key, cx).await
    }

    async fn suggest(
        &mut self,
        id: u64,
        meta: Option<Map<String, Value>>,
        idempotency_key: Option<String>,
        cx: &mut Context<Self>,
    ) -> Result<Delivery, AgentError> {
        self.enqueue(PromptContent::Suggestion(id), meta, idempotency_key, cx).await
    }

    fn delivery(&mut self, idempotency_key: String) -> Result<Option<Delivery>, AgentError> {
        self.receipt(&IdempotencyKey::new(idempotency_key).map_err(|_| AgentError::InvalidInput)?)
    }

    fn cancel(&mut self, cx: &mut Context<Self>) -> Result<(), AgentError> {
        if !self.session.core.foreground().is_idle() && self.session.core.elicitation().is_none() {
            return Err(AgentError::Busy);
        }
        self.session.core.cancel();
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

fn submission_key(key: Option<String>, meta: Option<&Meta>) -> Result<IdempotencyKey, AgentError> {
    if encoded_len(&meta) > MAX_META_BYTES {
        return Err(AgentError::InvalidInput);
    }
    key.map_or_else(
        || Ok(IdempotencyKey::generate()),
        |key| IdempotencyKey::new(key).map_err(|_| AgentError::InvalidInput),
    )
}

fn block_meta(block: &ContentBlock) -> Option<&Meta> {
    match block {
        ContentBlock::Text(block) => block.meta.as_ref(),
        ContentBlock::Image(block) => block.meta.as_ref(),
        ContentBlock::Audio(block) => block.meta.as_ref(),
        ContentBlock::ResourceLink(block) => block.meta.as_ref(),
        ContentBlock::Resource(block) => block.meta.as_ref(),
        ContentBlock::Skill(block) => block.meta.as_ref(),
        _ => None,
    }
}
