//! A private review driven by the host's input loop.

use std::collections::VecDeque;
use std::future::pending;
use std::sync::Arc;

use clankerdiff_client::{ClientError, ClientState, DiffReviewEvent};
use foxfire_core::command::{CommandResult, GitReviewCommand, Reply, RequestId, ReviewSource, failed_review};
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
use foxfire_core::runtime::{ReviewOverride, ReviewProvider};
use foxfire_runtime::{BlockHandle, CallError, Client, RuntimeError, Watch};
use futures::future::{BoxFuture, OptionFuture};
use futures::stream::{FuturesUnordered, StreamExt};
use tokio::sync::{mpsc, watch};

use crate::code_review::{CodeReview, ReviewLease, read_live};
use crate::diff::{Diff, DiffError, DiffExt, DiffState, LiveReply, LiveRequest, LiveWrite};

type Request = (Option<RequestId>, DiffReviewEvent);
type Closing = FuturesUnordered<BoxFuture<'static, ()>>;

/// A private pair of session-owned blocks per open review.
pub struct ReviewDriver {
    client: Client,
    remote: watch::Sender<Option<bool>>,
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    pub(super) source: Option<ReviewOverride>,
    session: Option<Session>,
    ready: VecDeque<CommandResult>,
    closing: Closing,
}

struct Session {
    task: BoxFuture<'static, ()>,
    requests: mpsc::UnboundedSender<Request>,
    results: mpsc::Receiver<CommandResult>,
    lease: watch::Receiver<Option<ReviewLease>>,
    last: Option<Arc<ClientState>>,
}

struct Worker {
    requests: mpsc::UnboundedReceiver<Request>,
    results: mpsc::Sender<CommandResult>,
    lease: watch::Sender<Option<ReviewLease>>,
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
        Self {
            client,
            remote: watch::Sender::new(None),
            #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
            source: None,
            session: None,
            ready: VecDeque::new(),
            closing: Closing::new(),
        }
    }

    /// Rebind an open review on the next poll, without replaying any requests.
    pub fn resume(client: Client, lease: ReviewLease) -> Self {
        let mut review = Self::new(client.clone());
        let grant = review.remote.subscribe();
        review.session = Some(Session::new(Some(lease), move |worker| worker.workspace(client, grant)));
        review
    }

    /// Restrict repository writes and allow submission only with a connected agent.
    pub fn set_remote(&mut self, has_agent: bool) {
        self.remote.send_replace(Some(has_agent));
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
            let client = self.client.clone();
            let grant = self.remote.subscribe();
            #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
            let provider = self.source.clone();
            self.session = Some(Session::new(None, move |worker| async move {
                #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
                if let Some(provider) = provider {
                    return worker.provider(ReviewProvider::open(provider)).await;
                }
                match source {
                    ReviewSource::Unavailable(reason) => worker.fail(reason).await,
                    ReviewSource::Local(_) => worker.workspace(client, grant).await,
                }
            }));
        }
        self.cached()
    }

    fn cached(&self) -> Option<CommandResult> {
        Some(publication(self.session.as_ref()?.last.as_ref()?, *self.remote.borrow()))
    }

    /// Transfer the pair to a reconnecting view instead of closing it on drop.
    pub fn detach(mut self) -> Option<ReviewLease> {
        let lease = (*self.session.as_ref()?.lease.borrow())?;
        self.session = None;
        Some(lease)
    }

    /// Stop following and close all private instances, including replaced reviews.
    pub async fn shutdown(mut self) {
        self.close();
        while self.closing.next().await.is_some() {}
    }

    fn close(&mut self) {
        self.ready.clear();
        if let Some(session) = self.session.take() {
            self.closing.push(session.task);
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
                if let Some(reply) = rejection(*self.remote.borrow(), &event) {
                    self.ready.push_back(CommandResult::Reply(origin, reply));
                } else if let Some(session) = &self.session {
                    let _ = session.requests.send((origin, event));
                }
            }
        }
    }

    /// The worker is polled here, not spawned. Cancelling a poll leaves its calls intact.
    pub async fn next(&mut self) -> CommandResult {
        if let Some(result) = self.ready.pop_front() {
            return result;
        }
        let Some(session) = &mut self.session else {
            while self.closing.next().await.is_some() {}
            return pending().await;
        };
        loop {
            tokio::select! {
                Some(()) = self.closing.next() => (),
                () = &mut session.task => unreachable!("review worker exited before close"),
                Some(result) = session.results.recv() => {
                    if let CommandResult::GitReview(model) = result {
                        session.last = Some(model.clone());
                        return publication(&model, *self.remote.borrow());
                    }
                    return result;
                }
            }
        }
    }
}

impl Session {
    fn new<T: Future<Output = ()> + Send + 'static>(lease: Option<ReviewLease>, run: impl FnOnce(Worker) -> T) -> Self {
        let (requests, incoming) = mpsc::unbounded_channel();
        let (outgoing, results) = mpsc::channel(1);
        let (current, lease) = watch::channel(lease);
        let task = Box::pin(run(Worker { requests: incoming, results: outgoing, lease: current }));
        Self { task, requests, results, lease, last: None }
    }
}

impl Worker {
    #[cfg(all(feature = "host", not(target_arch = "wasm32")))]
    async fn provider(mut self, mut provider: ReviewProvider) {
        loop {
            let result = tokio::select! {
                biased;
                () = self.results.closed() => return,
                request = self.requests.recv() => {
                    let Some((origin, event)) = request else { return };
                    let Some(reply) = provider.dispatch(GitReviewCommand::Event(origin, event)) else { continue };
                    reply
                }
                result = provider.next() => result,
            };
            if self.results.send(result).await.is_err() {
                return;
            }
        }
    }

    async fn workspace(mut self, client: Client, grant: watch::Receiver<Option<bool>>) {
        // Finish interrupted allocations before closing, but cancel subscriptions and actions promptly.
        let lease = *self.lease.borrow();
        if lease.is_none() && self.results.is_closed() {
            return;
        }
        let opened = match lease {
            Some(ids) => CodeReview::resume(&client, ids).await,
            None => CodeReview::create(&client).await,
        };
        let mut review = match opened {
            Ok(review) => review,
            Err(error) => return self.fail(error.to_string()).await,
        };
        self.lease.send_replace(Some(review.lease()));
        let started = tokio::select! {
            biased;
            () = self.results.closed() => None,
            result = start(&review.diff) => Some(result),
        };
        match started {
            None => (),
            Some(Ok(watch)) => {
                let error = tokio::select! {
                    biased;
                    () = self.results.closed() => None,
                    result = review.selection.finished() => Some(match result {
                        Ok(()) => RuntimeError::Closed.to_string(),
                        Err(error) => error.to_string(),
                    }),
                    error = publications(&review.diff, watch, &self.results) => Some(error),
                    () = actions(&review.diff, &mut self.requests, &self.results, grant) => None,
                };
                if let Some(error) = error {
                    self.fail(error).await;
                }
            }
            Some(Err(error @ CallError::Runtime(RuntimeError::TransportLost | RuntimeError::Closed))) => {
                self.fail(error.to_string()).await;
            }
            Some(Err(error)) => {
                self.lease.send_replace(None);
                let _ = review.close().await;
                return self.fail(error.to_string()).await;
            }
        }
        let _ = review.close().await;
    }

    async fn fail(mut self, reason: String) {
        let state = failed_review(ClientError::Transport(reason));
        if self.results.send(CommandResult::GitReview(state)).await.is_err() {
            return;
        }
        while let Some((origin, event)) = self.requests.recv().await {
            let reply = CommandResult::Reply(origin, Reply::disconnected_review(event));
            if self.results.send(reply).await.is_err() {
                break;
            }
        }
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

async fn start(diff: &BlockHandle<Diff>) -> Result<Watch<DiffState>, CallError<DiffError>> {
    let watch = diff.watch().await?;
    if watch.current().state.live.is_none() {
        diff.review(LiveRequest::Start).await?;
    }
    Ok(watch)
}

async fn publications(
    diff: &BlockHandle<Diff>,
    mut watch: Watch<DiffState>,
    results: &mpsc::Sender<CommandResult>,
) -> String {
    let mut requested = None;
    loop {
        let revision = watch.current().state.live;
        let read = revision.filter(|id| Some(*id) != requested).map(|id| read_live(diff, id));
        tokio::select! {
            biased;
            update = watch.changed() => if let Err(error) = update { return error.to_string(); },
            Some(result) = OptionFuture::from(read) => {
                requested = revision;
                match result {
                    Ok(model) => { let _ = results.send(CommandResult::GitReview(model)).await; }
                    Err(CallError::Domain(DiffError::StaleDocument)) => (),
                    Err(error) => return error.to_string(),
                }
            }
        }
    }
}

async fn actions(
    diff: &BlockHandle<Diff>,
    requests: &mut mpsc::UnboundedReceiver<Request>,
    results: &mpsc::Sender<CommandResult>,
    grant: watch::Receiver<Option<bool>>,
) {
    while let Some((origin, event)) = requests.recv().await {
        // A queued request may outlive its grant.
        let remote = *grant.borrow();
        let reply = handle(diff, event, remote).await;
        if results.send(CommandResult::Reply(origin, reply)).await.is_err() {
            break;
        }
    }
}

async fn handle(diff: &BlockHandle<Diff>, event: DiffReviewEvent, remote: Option<bool>) -> Reply {
    if let Some(reply) = rejection(remote, &event) {
        return reply;
    }
    let result = match event.clone() {
        DiffReviewEvent::Lookup(lookup) => diff.review(LiveRequest::Lookup(lookup)).await,
        DiffReviewEvent::SetBase(base) => diff.review(LiveRequest::SetBase(base)).await,
        DiffReviewEvent::SetTarget(target) => diff.review(LiveRequest::SetTarget(target)).await,
        DiffReviewEvent::Refresh => diff.review(LiveRequest::Refresh).await,
        action => diff.repository_action(LiveWrite(action)).await,
    };
    match result {
        Ok(LiveReply::Lookup(reply)) => Reply::GitReviewLookup(reply),
        Ok(LiveReply::Action(reply)) => Reply::GitReviewAction(reply),
        Err(_) => Reply::disconnected_review(event),
    }
}
