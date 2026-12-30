//! A private review driven by the host's input loop.

use std::collections::VecDeque;
use std::future::pending;
use std::sync::Arc;

use clankerdiff_client::{ClientError, ClientState, ConnectionState, DiffReviewEvent, LookupReply};
use foxfire_core::command::{CommandResult, GitReviewCommand, Reply, RequestId, ReviewSource};
use foxfire_runtime::{CallError, Client, RuntimeError, Subscription, Watch};
use futures::future::BoxFuture;
use futures::stream::{FuturesUnordered, StreamExt};

use crate::code_review::{ReviewLease, ReviewPair, read_live};
use crate::diff::{DiffError, DiffExt, DiffState, LiveReply, LiveRequest, LiveRevision, LiveWrite};

type Request = (Option<RequestId>, DiffReviewEvent);
type Streams = (Subscription, Watch<DiffState>);
type Closing = FuturesUnordered<BoxFuture<'static, ()>>;

/// A private pair of session-owned blocks per open review.
pub struct ReviewDriver {
    client: Client,
    remote: Option<bool>,
    session: Option<Session>,
    requests: VecDeque<Request>,
    closing: Closing,
}

struct Session {
    phase: Phase,
    lease: Option<ReviewLease>,
    last: Option<Arc<ClientState>>,
}

// Persist calls across polls, but keep ownership of the pair outside subscription
// and action futures so replacement can cancel those calls and close immediately.
enum Phase {
    Start(ReviewSource),
    Opening(BoxFuture<'static, Result<ReviewPair, RuntimeError>>),
    Subscribing(ReviewPair, BoxFuture<'static, Result<Streams, CallError<DiffError>>>),
    Live(Box<Live>),
    Failed(Option<ReviewPair>),
}

struct Live {
    pair: ReviewPair,
    watch: Watch<DiffState>,
    requested: Option<LiveRevision>,
    read: Option<BoxFuture<'static, Result<Arc<ClientState>, CallError<DiffError>>>>,
    selection: Subscription,
    action: Option<BoxFuture<'static, CommandResult>>,
}

#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
impl Drop for ReviewDriver {
    fn drop(&mut self) {
        self.close();
        if !self.closing.is_empty()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let mut closing = std::mem::take(&mut self.closing);
            runtime.spawn(async move { while closing.next().await.is_some() {} });
        }
    }
}

impl ReviewDriver {
    /// Use the workspace granted to this runtime, never a caller-supplied filesystem root.
    pub fn new(client: Client) -> Self {
        Self { client, remote: None, session: None, requests: VecDeque::new(), closing: Closing::new() }
    }

    /// Rebind an open review on the next poll, without replaying any requests.
    pub fn resume(client: Client, lease: ReviewLease) -> Self {
        let mut review = Self::new(client.clone());
        let phase = Phase::Opening(Box::pin(async move { ReviewPair::resume(&client, lease).await }));
        review.session = Some(Session { phase, lease: Some(lease), last: None });
        review
    }

    /// Restrict repository writes and allow submission only with a connected agent.
    pub fn set_remote(&mut self, has_agent: bool) {
        self.remote = Some(has_agent);
    }

    /// Withdraw submission from the current review and all subsequent publications.
    pub fn agent_failed(&mut self) -> Option<CommandResult> {
        self.set_remote(false);
        self.cached()
    }

    /// Whether a review is opening, active, or displaying a failure.
    pub fn is_open(&self) -> bool {
        self.session.is_some()
    }

    /// Open once, replaying the latest publication on subsequent requests.
    pub fn open(&mut self, source: ReviewSource) -> Option<CommandResult> {
        if !self.is_open() {
            self.session = Some(Session { phase: Phase::Start(source), lease: None, last: None });
        }
        self.cached()
    }

    fn cached(&self) -> Option<CommandResult> {
        Some(publication(self.session.as_ref()?.last.as_ref()?, self.remote))
    }

    /// Transfer the pair to a reconnecting view instead of closing it on drop.
    pub fn detach(mut self) -> Option<ReviewLease> {
        let lease = self.session.as_ref()?.lease?;
        self.session = None;
        Some(lease)
    }

    /// Stop following and close all private instances, including replaced reviews.
    pub async fn shutdown(mut self) {
        self.close();
        while self.closing.next().await.is_some() {}
    }

    fn close(&mut self) {
        self.requests.clear();
        if let Some(session) = self.session.take() {
            self.closing.push(Box::pin(session.phase.close()));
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
            GitReviewCommand::Event(origin, event) => {
                if !matches!(event, DiffReviewEvent::CopyFormattedReview(_))
                    && (self.is_open() || rejection(self.remote, &event).is_some())
                {
                    self.requests.push_back((origin, event));
                }
            }
        }
    }

    /// Cancellation safe: opening, subscriptions and in-flight calls survive between polls.
    pub async fn next(&mut self) -> CommandResult {
        loop {
            if let Some((origin, event)) = self.requests.front()
                && let Some(reply) = rejection(self.remote, event)
            {
                let origin = *origin;
                self.requests.pop_front();
                return CommandResult::Reply(origin, reply);
            }
            let Some(session) = &mut self.session else {
                while self.closing.next().await.is_some() {}
                return pending().await;
            };
            tokio::select! {
                Some(()) = self.closing.next() => (),
                result = session.next(&self.client, &mut self.requests, self.remote) => return result,
            }
        }
    }
}

impl Phase {
    async fn close(self) {
        // Creation may already have allocated the tree. Finish it before releasing the pair.
        let pair = match self {
            Self::Opening(opening) => opening.await.ok(),
            Self::Subscribing(pair, _) => Some(pair),
            Self::Live(live) => Some(live.pair),
            Self::Failed(pair) => pair,
            Self::Start(_) => None,
        };
        if let Some(pair) = pair {
            let _ = pair.close().await;
        }
    }
}

impl Session {
    async fn next(&mut self, client: &Client, requests: &mut VecDeque<Request>, remote: Option<bool>) -> CommandResult {
        loop {
            match &mut self.phase {
                Phase::Start(ReviewSource::Unavailable(reason)) => {
                    let reason = reason.clone();
                    return self.fail(reason, None);
                }
                Phase::Start(_) => {
                    let client = client.clone();
                    self.phase = Phase::Opening(Box::pin(async move { ReviewPair::create(&client).await }));
                }
                Phase::Opening(opening) => {
                    let pair = match opening.await {
                        Ok(pair) => pair,
                        Err(error) => return self.fail(error.to_string(), None),
                    };
                    self.lease = Some(pair.lease());
                    self.phase = Phase::Subscribing(pair.clone(), Box::pin(subscribe(client.clone(), pair)));
                }
                Phase::Subscribing(pair, setup) => match setup.await {
                    Ok((selection, watch)) => {
                        self.phase = Phase::Live(Box::new(Live {
                            pair: pair.clone(),
                            watch,
                            selection,
                            action: None,
                            requested: None,
                            read: None,
                        }));
                    }
                    Err(error) => {
                        let pair = pair.clone();
                        if matches!(error, CallError::Runtime(RuntimeError::TransportLost | RuntimeError::Closed)) {
                            return self.fail(error.to_string(), Some(pair));
                        }
                        self.lease = None;
                        return self.fail(error.to_string(), None);
                    }
                },
                Phase::Live(live) => {
                    if let Some(revision) = live.watch.current().state.live
                        && live.requested != Some(revision)
                    {
                        live.requested = Some(revision);
                        let diff = live.pair.diff.clone();
                        live.read = Some(Box::pin(async move { read_live(&diff, revision).await }));
                    }
                    if live.action.is_none()
                        && let Some((origin, event)) = requests.pop_front()
                    {
                        let pair = live.pair.clone();
                        live.action =
                            Some(Box::pin(async move { CommandResult::Reply(origin, handle(&pair, event).await) }));
                    }
                    let error = tokio::select! {
                        result = async { live.read.as_mut().expect("pending read").await }, if live.read.is_some() => {
                            live.read = None;
                            match result {
                                Ok(model) => {
                                    self.last = Some(model.clone());
                                    return publication(&model, remote);
                                }
                                Err(CallError::Domain(DiffError::StaleDocument)) => continue,
                                Err(error) => error.to_string(),
                            }
                        }
                        result = live.selection.finished() => match result {
                            Ok(()) => RuntimeError::Closed.to_string(),
                            Err(error) => error.to_string(),
                        },
                        update = live.watch.changed() => match update {
                            Ok(_) => continue,
                            Err(error) => error.to_string(),
                        },
                        result = async { live.action.as_mut().expect("pending action").await }, if live.action.is_some() => {
                            live.action = None;
                            return result;
                        }
                    };
                    let pair = live.pair.clone();
                    return self.fail(error, Some(pair));
                }
                Phase::Failed(_) => match requests.pop_front() {
                    Some((origin, event)) => return CommandResult::Reply(origin, disconnected(event)),
                    None => return pending().await,
                },
            }
        }
    }

    fn fail(&mut self, error: String, pair: Option<ReviewPair>) -> CommandResult {
        self.phase = Phase::Failed(pair);
        let failed = Arc::new(ClientState {
            connection: ConnectionState::Failed(ClientError::Transport(error)),
            ..ClientState::default()
        });
        self.last = Some(failed.clone());
        CommandResult::GitReview(failed)
    }
}

fn publication(state: &Arc<ClientState>, remote: Option<bool>) -> CommandResult {
    let mut state = state.clone();
    if let Some(has_agent) = remote {
        let model = Arc::make_mut(&mut state);
        model.capabilities.repository = false;
        model.capabilities.submit &= has_agent;
    }
    CommandResult::GitReview(state)
}

fn rejection(remote: Option<bool>, event: &DiffReviewEvent) -> Option<Reply> {
    let message = match (remote, event) {
        (Some(_), DiffReviewEvent::RepositoryAction(_)) => "Remote repository writes are disabled",
        (Some(false), DiffReviewEvent::SubmitReview(_)) => "Agent unavailable",
        _ => return None,
    };
    Some(Reply::GitReviewAction(Err(ClientError::Transport(message.into()))))
}

async fn subscribe(client: Client, review: ReviewPair) -> Result<Streams, CallError<DiffError>> {
    let result = async {
        let selection = review.follow(&client).await?;
        let watch = review.diff.watch().await?;
        if watch.current().state.live.is_none() {
            review.diff.review(LiveRequest::Start).await?;
        }
        Ok((selection, watch))
    }
    .await;
    if result.is_err()
        && !matches!(&result, Err(CallError::Runtime(RuntimeError::TransportLost | RuntimeError::Closed)))
    {
        let _ = review.close().await;
    }
    result
}

async fn handle(review: &ReviewPair, event: DiffReviewEvent) -> Reply {
    let result = match event.clone() {
        DiffReviewEvent::Lookup(lookup) => review.diff.review(LiveRequest::Lookup(lookup)).await,
        DiffReviewEvent::SetBase(base) => review.diff.review(LiveRequest::SetBase(base)).await,
        DiffReviewEvent::SetTarget(target) => review.diff.review(LiveRequest::SetTarget(target)).await,
        DiffReviewEvent::Refresh => review.diff.review(LiveRequest::Refresh).await,
        action => review.diff.repository_action(LiveWrite(action)).await,
    };
    match result {
        Ok(LiveReply::Lookup(reply)) => Reply::GitReviewLookup(reply),
        Ok(LiveReply::Action(reply)) => Reply::GitReviewAction(reply),
        Err(_) => disconnected(event),
    }
}

fn disconnected(event: DiffReviewEvent) -> Reply {
    match event {
        DiffReviewEvent::Lookup(lookup) => {
            Reply::GitReviewLookup(LookupReply::new(lookup, Err(ClientError::Disconnected.to_string())))
        }
        _ => Reply::GitReviewAction(Err(ClientError::Disconnected)),
    }
}
