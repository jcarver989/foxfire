//! A private review driven by the host's input loop.

#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
mod connection;

#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
pub use connection::{ConnectionHeader, ConnectionHeaderError, ReviewOverride};

use crate::code_review::read_live;
use crate::diff::{Diff, DiffConfig, DiffError, DiffExt, DiffState, LiveReply, LiveRequest, LiveRevision, LiveWrite};
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
use connection::ReviewConnection;
use foxfire_core::command::{GitReviewCommand, Reply, RequestId, ReviewSource, failed_review};
use foxfire_core::session_core::ViewInput;
#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
use foxfire_core::testing::FakeReview;
use foxfire_review::{ClientError, ClientState, DiffReviewEvent};
use foxfire_runtime::{BlockHandle, BlockId, CallError, Client, Lifetime, RuntimeError, Watch};
use futures::future::{BoxFuture, OptionFuture, ready};
use futures::stream::{FuturesUnordered, StreamExt};
use std::collections::VecDeque;
use std::future::pending;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
use std::mem::take;
use std::sync::Arc;
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
use tokio::runtime::Handle;

type Request = (Option<RequestId>, DiffReviewEvent);
type Loaded = (LiveRevision, Result<Arc<ClientState>, CallError<DiffError>>);
type Closing = FuturesUnordered<BoxFuture<'static, ()>>;

/// A private, session-owned `Diff` per open review.
pub struct ReviewDriver {
    client: Client,
    remote: Option<bool>,
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    source: Option<ReviewOverride>,
    review: Option<Review>,
    ready: VecDeque<ViewInput>,
    closing: Closing,
}

struct Review {
    phase: Phase,
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    connection: Option<ReviewConnection>,
    lease: Option<BlockId>,
    diff: Option<BlockHandle<Diff>>,
    queued: VecDeque<Request>,
    action: Option<BoxFuture<'static, ViewInput>>,
    last: Option<Arc<ClientState>>,
}

/// Every pending step is kept here, so cancelling a poll loses nothing.
enum Phase {
    Opening(BoxFuture<'static, Result<BlockHandle<Diff>, ClientError>>),
    Starting(BoxFuture<'static, Result<Watch<DiffState>, CallError<DiffError>>>),
    Following(Following),
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    Connecting(BoxFuture<'static, Result<ReviewConnection, ClientError>>),
    #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
    InMemory(Box<FakeReview>),
    Failed,
}

struct Following {
    watch: Watch<DiffState>,
    read: Option<BoxFuture<'static, Loaded>>,
    published: Option<LiveRevision>,
}

#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
impl Drop for ReviewDriver {
    fn drop(&mut self) {
        self.close();
        if !self.closing.is_empty()
            && let Ok(runtime) = Handle::try_current()
        {
            let mut closing = take(&mut self.closing);
            runtime.spawn(async move { while closing.next().await.is_some() {} });
        }
    }
}

impl ReviewDriver {
    /// Use the workspace granted to this runtime, never a caller-supplied filesystem root.
    pub fn new(client: Client) -> Self {
        Self {
            client,
            remote: None,
            #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
            source: None,
            review: None,
            ready: VecDeque::new(),
            closing: Closing::new(),
        }
    }

    /// Rebind an open review on the next poll, without replaying any requests.
    pub fn resume(client: Client, lease: BlockId) -> Self {
        let mut driver = Self::new(client.clone());
        driver.review = Some(Review::workspace(client, Some(lease)));
        driver
    }

    /// Review what a host-configured endpoint serves from the next open, or the workspace with `None`.
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    pub fn set_override(&mut self, source: Option<ReviewOverride>) {
        self.source = source;
    }

    /// Restrict repository writes and allow submission only with a connected agent.
    pub fn set_remote(&mut self, has_agent: bool) {
        self.remote = Some(has_agent);
    }

    /// Withdraw submission from the current review and all subsequent publications.
    pub fn agent_failed(&mut self) -> Option<ViewInput> {
        self.set_remote(false);
        self.cached()
    }

    /// Whether a review is opening, active, or displaying a failure.
    pub fn is_open(&self) -> bool {
        self.review.is_some()
    }

    /// Open once, replaying the latest publication on subsequent requests.
    pub fn open(&mut self, source: ReviewSource) -> Option<ViewInput> {
        if !self.is_open() {
            self.review = Some(self.start(source));
        }
        self.cached()
    }

    fn start(&self, source: ReviewSource) -> Review {
        #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
        if let Some(configured) = self.source.clone() {
            return configured.open();
        }
        match source {
            ReviewSource::Workspace => Review::workspace(self.client.clone(), None),
            ReviewSource::Unavailable(reason) => Review::unavailable(ClientError::Transport(reason)),
        }
    }

    fn cached(&self) -> Option<ViewInput> {
        Some(publication(self.review.as_ref()?.last.as_ref()?, self.remote))
    }

    /// Transfer the review to a reconnecting view instead of closing it on drop.
    pub fn detach(mut self) -> Option<BlockId> {
        #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
        if self.review.as_ref()?.connection.is_some() {
            return None;
        }
        self.review.take()?.lease
    }

    /// Stop following and close all private instances, including replaced reviews.
    pub async fn shutdown(mut self) {
        self.close();
        while self.closing.next().await.is_some() {}
    }

    fn close(&mut self) {
        self.ready.clear();
        if let Some(review) = self.review.take() {
            self.closing.push(review.close());
        }
    }

    /// Native opens replace the current review and discard its outstanding requests.
    pub fn dispatch(&mut self, command: GitReviewCommand) {
        match command {
            GitReviewCommand::Close => self.close(),
            GitReviewCommand::Open(source) => {
                self.close();
                self.open(source);
            }
            GitReviewCommand::Event(_, DiffReviewEvent::CopyFormattedReview(_)) => (),
            GitReviewCommand::Event(origin, event) => {
                if let Some(reply) = rejection(self.remote, &event) {
                    self.ready.push_back(ViewInput::Reply(origin, reply));
                } else if let Some(review) = &mut self.review {
                    review.queued.push_back((origin, event));
                }
            }
        }
    }

    /// Drives the open review and any that are closing. Cancelling a poll leaves its calls intact.
    pub async fn next(&mut self) -> ViewInput {
        if let Some(result) = self.ready.pop_front() {
            return result;
        }
        let Some(review) = &mut self.review else {
            while self.closing.next().await.is_some() {}
            return pending().await;
        };
        loop {
            let input = tokio::select! {
                Some(()) = self.closing.next() => continue,
                input = review.next(self.remote) => input,
            };
            let ViewInput::GitReview(state) = input else { return input };
            let shown = publication(&state, self.remote);
            review.last = Some(state);
            return shown;
        }
    }
}

impl Review {
    fn new(phase: Phase) -> Self {
        Self {
            phase,
            #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
            connection: None,
            lease: None,
            diff: None,
            queued: VecDeque::new(),
            action: None,
            last: None,
        }
    }

    fn unavailable(error: ClientError) -> Self {
        Self::new(Phase::Opening(Box::pin(ready(Err(error)))))
    }

    fn workspace(client: Client, lease: Option<BlockId>) -> Self {
        Self { lease, ..Self::new(Phase::Opening(Box::pin(open_diff(client, lease)))) }
    }

    async fn next(&mut self, remote: Option<bool>) -> ViewInput {
        loop {
            match &mut self.phase {
                Phase::Opening(opening) => match opening.await {
                    Ok(diff) => {
                        self.lease = Some(*diff.id());
                        self.phase = Phase::Starting(Box::pin(start(diff.clone())));
                        self.diff = Some(diff);
                    }
                    Err(error) => return self.fail(error),
                },
                Phase::Starting(starting) => match starting.await {
                    Ok(watch) => self.phase = Phase::Following(Following { watch, read: None, published: None }),
                    Err(error) => {
                        if !is_lost(&error) {
                            (self.lease, self.diff) = (None, None);
                        }
                        return self.fail(ClientError::Transport(error.to_string()));
                    }
                },
                Phase::Following(following) => {
                    if self.action.is_none()
                        && let Some(diff) = &self.diff
                        && let Some((origin, event)) = self.queued.pop_front()
                    {
                        self.action = Some(Box::pin(act(diff.clone(), origin, event, remote)));
                    }
                    tokio::select! {
                        biased;
                        published = following.next(self.diff.as_ref()) => match published {
                            Ok(state) => return ViewInput::GitReview(state),
                            Err(error) => return self.fail(error),
                        },
                        Some(reply) = OptionFuture::from(self.action.as_mut()) => {
                            self.action = None;
                            return reply;
                        }
                    }
                }
                #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
                Phase::Connecting(connecting) => match connecting.await {
                    Ok(connection) => {
                        self.phase = Phase::Opening(Box::pin(open_diff(connection.client.clone(), None)));
                        self.connection = Some(connection);
                    }
                    Err(error) => return self.fail(error),
                },
                #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
                Phase::InMemory(review) => {
                    if let Some((origin, event)) = self.queued.pop_front() {
                        let reply = rejection(remote, &event).unwrap_or_else(|| review.dispatch(event));
                        return ViewInput::Reply(origin, reply);
                    }
                    return ViewInput::GitReview(review.next_state().await);
                }
                Phase::Failed => {
                    if let Some(action) = &mut self.action {
                        let reply = action.await;
                        self.action = None;
                        return reply;
                    }
                    let Some((origin, event)) = self.queued.pop_front() else { return pending().await };
                    return ViewInput::Reply(origin, Reply::disconnected_review(event));
                }
            }
        }
    }

    fn fail(&mut self, error: ClientError) -> ViewInput {
        self.phase = Phase::Failed;
        ViewInput::GitReview(failed_review(error))
    }

    /// Finish an interrupted allocation before closing it, but cancel subscriptions and actions at once.
    fn close(self) -> BoxFuture<'static, ()> {
        #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
        let connection = self.connection;
        let Self { phase, diff, .. } = self;
        let opening = if let Phase::Opening(opening) = phase { Some(opening) } else { None };
        Box::pin(async move {
            let opened = OptionFuture::from(opening).await.and_then(Result::ok);
            if let Some(diff) = diff.or(opened) {
                let _ = diff.close().await;
            }
            #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
            drop(connection);
        })
    }
}

impl Following {
    /// The next publication the review has not shown.
    async fn next(&mut self, diff: Option<&BlockHandle<Diff>>) -> Result<Arc<ClientState>, ClientError> {
        let lost = |error: &dyn ToString| ClientError::Transport(error.to_string());
        loop {
            if self.read.is_none()
                && let Some(diff) = diff.cloned()
                && let Some(revision) = self.watch.current().state.live
                && self.published != Some(revision)
            {
                self.read = Some(Box::pin(async move { (revision, read_live(&diff, revision).await) }));
            }
            tokio::select! {
                biased;
                update = self.watch.changed() => {
                    update.map_err(|error| lost(&error))?;
                    self.read = None;
                }
                Some((revision, result)) = OptionFuture::from(self.read.as_mut()) => {
                    self.read = None;
                    self.published = Some(revision);
                    match result {
                        Err(CallError::Domain(DiffError::StaleDocument)) => (),
                        result => return result.map_err(|error| lost(&error)),
                    }
                }
            }
        }
    }
}

fn publication(state: &Arc<ClientState>, remote: Option<bool>) -> ViewInput {
    let mut state = state.clone();
    if let Some(has_agent) = remote {
        let model = Arc::make_mut(&mut state);
        model.capabilities.repository = false;
        model.capabilities.submit &= has_agent;
    }
    ViewInput::GitReview(state)
}

fn writes_disabled() -> Reply {
    Reply::GitReviewAction(Err(ClientError::Transport("Remote repository writes are disabled".into())))
}

fn rejection(remote: Option<bool>, event: &DiffReviewEvent) -> Option<Reply> {
    match (remote, event) {
        (Some(_), DiffReviewEvent::RepositoryAction(_)) => Some(writes_disabled()),
        (Some(false), DiffReviewEvent::SubmitReview(_)) => {
            Some(Reply::GitReviewAction(Err(ClientError::Transport("Agent unavailable".into()))))
        }
        _ => None,
    }
}

/// Attach to the review a lease refers to, unless it has expired.
async fn open_diff(client: Client, lease: Option<BlockId>) -> Result<BlockHandle<Diff>, ClientError> {
    let attached = match lease {
        Some(id) => client.attach::<Diff>(id).await,
        None => Err(RuntimeError::NotFound),
    };
    let opened = match attached {
        Err(RuntimeError::NotFound) => client.create::<Diff>(DiffConfig::default()).lifetime(Lifetime::Session).await,
        attached => attached,
    };
    opened.map_err(|error| ClientError::Transport(error.to_string()))
}

/// Follow a review, closing one that can never be shown. A review whose connection was lost can be resumed.
async fn start(diff: BlockHandle<Diff>) -> Result<Watch<DiffState>, CallError<DiffError>> {
    let started = async {
        let watch = diff.watch().await?;
        if watch.current().state.live.is_none() {
            diff.review(LiveRequest::Start).await?;
        }
        Ok(watch)
    };
    let started = started.await;
    if started.as_ref().is_err_and(|error| !is_lost(error)) {
        let _ = diff.close().await;
    }
    started
}

fn is_lost(error: &CallError<DiffError>) -> bool {
    matches!(error, CallError::Runtime(RuntimeError::TransportLost | RuntimeError::Closed))
}

/// Checks the grant again, because a queued request may outlive it.
async fn act(
    diff: BlockHandle<Diff>,
    origin: Option<RequestId>,
    event: DiffReviewEvent,
    remote: Option<bool>,
) -> ViewInput {
    if let Some(reply) = rejection(remote, &event) {
        return ViewInput::Reply(origin, reply);
    }
    let result = match event.clone() {
        DiffReviewEvent::Lookup(lookup) => diff.review(LiveRequest::Lookup(lookup)).await,
        DiffReviewEvent::SetBase(base) => diff.review(LiveRequest::SetBase(base)).await,
        DiffReviewEvent::SetTarget(target) => diff.review(LiveRequest::SetTarget(target)).await,
        DiffReviewEvent::Refresh => diff.review(LiveRequest::Refresh).await,
        action => diff.repository_action(LiveWrite(action)).await,
    };
    let reply = match result {
        Ok(LiveReply::Lookup(reply)) => Reply::GitReviewLookup(reply),
        Ok(LiveReply::Action(reply)) => Reply::GitReviewAction(reply),
        Err(CallError::Runtime(RuntimeError::Forbidden)) if matches!(event, DiffReviewEvent::RepositoryAction(_)) => {
            writes_disabled()
        }
        Err(_) => Reply::disconnected_review(event),
    };
    ViewInput::Reply(origin, reply)
}
