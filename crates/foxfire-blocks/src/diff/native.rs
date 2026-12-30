use super::{
    BaseSelection, ChangedFilesPage, Diff, DiffConfig, DiffError, DiffState, DiffTarget, DiffView, DocumentPage,
    DocumentRevision, LivePage, LiveReply, LiveRequest, LiveRevision, LiveWrite, RepoPath, Side,
};
use clankerdiff_client::{
    ClientError, ClientOptions, ClientState, ClientSubscription, ConnectionState, DiffClient, DiffReviewEvent,
};
use clankerdiff_core::{BaseSelection as GitBase, DiffDocument, DiffScope, FileDiff, PatchLineKind, ReviewTarget};
use clankerdiff_git::{GitError, GitRepository, ReviewStack};
use clankerdiff_server::{DiffServer, ServerOptions};
use foxfire_runtime::{Context, Definition, Factory, Instance, RuntimeError, block_impl};
use std::fmt::Write;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::fs::canonicalize;
use tokio::sync::oneshot;

static NEXT_DOCUMENT: AtomicU64 = AtomicU64::new(1);

/// A Git repository scoped to the granted workspace, shared by independent views.
pub struct Repository {
    git: GitRepository,
    prefix: PathBuf,
}

impl Repository {
    /// Discover a repository for a standalone diff host.
    pub async fn open(workspace: &Path) -> Option<Arc<Self>> {
        Self::discover(&canonicalize(workspace).await.ok()?).await
    }

    pub(crate) async fn discover(workspace: &Path) -> Option<Arc<Self>> {
        let git = GitRepository::discover(workspace).await.ok()?;
        let prefix = workspace.strip_prefix(git.root()).ok()?.to_owned();
        Some(Arc::new(Self { git, prefix }))
    }

    // Never turn a caller's selection into a filesystem path or Git pathspec.
    // Both sides of a rename must belong to the workspace.
    fn relative(&self, file: &FileDiff) -> Option<RepoPath> {
        if let Some(old) = &file.old_path {
            self.workspace_path(old.as_str())?;
        }
        self.workspace_path(file.path.as_str())
    }

    fn workspace_path(&self, path: &str) -> Option<RepoPath> {
        let path = Path::new(path).strip_prefix(&self.prefix).ok()?;
        RepoPath::parse(path.to_str()?).ok()
    }

    async fn snapshot(&self, base: &BaseSelection) -> Result<DiffDocument, DiffError> {
        let branch;
        let (repo, target) = match base {
            BaseSelection::WorkingTree => (&self.git, DiffScope::Both.into()),
            BaseSelection::Staged => (&self.git, DiffScope::Staged.into()),
            BaseSelection::Unstaged => (&self.git, DiffScope::Unstaged.into()),
            BaseSelection::Ref(name) => {
                let stack = ReviewStack::new(self.git.clone())
                    .update(Some(GitBase::Ref(name.clone())))
                    .await
                    .map_err(|error| match error {
                        GitError::UnknownBase { .. } => DiffError::InvalidBase,
                        _ => DiffError::LoadFailed,
                    })?
                    .ok_or(DiffError::InvalidBase)?;
                branch = self.git.for_review(&stack);
                (&branch, ReviewTarget::Branch)
            }
        };
        repo.snapshot(target).await.map_err(|_| DiffError::LoadFailed)
    }

    fn patch(&self, snapshot: &DiffDocument, path: &RepoPath) -> Result<String, DiffError> {
        let file = snapshot
            .files
            .iter()
            .find(|file| self.relative(file).as_ref() == Some(path))
            .ok_or(DiffError::NotChanged)?;
        let previous = file.old_path.as_ref().and_then(|p| self.workspace_path(p.as_str()));
        Ok(render_patch(file, previous.as_ref().unwrap_or(path).as_str(), path.as_str()))
    }
}

fn render_patch(file: &FileDiff, old: &str, new: &str) -> String {
    let mut text = format!("diff --git a/{old} b/{new}\n");
    if let Some(mode) = &file.mode {
        let _ = match (&mode.old, &mode.new) {
            (Some(a), Some(b)) => writeln!(text, "old mode {a}\nnew mode {b}"),
            (None, Some(b)) => writeln!(text, "new file mode {b}"),
            (Some(a), None) => writeln!(text, "deleted file mode {a}"),
            (None, None) => Ok(()),
        };
    }
    if file.binary {
        text.push_str("Binary files differ\n");
    }
    if file.omitted_bytes.is_some() {
        text.push_str("Contents omitted\n");
    }
    for hunk in &file.hunks {
        let _ = writeln!(text, "{}", hunk.header);
        for line in &hunk.lines {
            match line.kind {
                PatchLineKind::Added => text.push('+'),
                PatchLineKind::Removed => text.push('-'),
                PatchLineKind::Context => text.push(' '),
                PatchLineKind::Meta => (),
                PatchLineKind::HunkHeader => continue,
            }
            let _ = writeln!(text, "{}", line.text);
            if line.no_newline {
                text.push_str("\\ No newline at end of file\n");
            }
        }
    }
    text
}

/// Register this definition once; each creation gets its own view and patch.
pub fn definition(repository: Option<Arc<Repository>>) -> Definition<DiffActor> {
    Diff::bind(Factory::new(move |config: DiffConfig| {
        let repository = repository.clone();
        async move {
            validate_base(&config.base).map_err(|error| RuntimeError::Factory(error.to_string()))?;
            Ok(DiffActor { repository, initial: config.base, ..DiffActor::default() })
        }
    }))
}

fn validate_base(base: &BaseSelection) -> Result<(), DiffError> {
    if let BaseSelection::Ref(name) = base
        && (name.is_empty()
            || name.len() > 255
            || name.starts_with('-')
            || name.contains("..")
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_/.".contains(&b)))
    {
        return Err(DiffError::InvalidBase);
    }
    Ok(())
}

/// Per-view host state.
#[derive(Default)]
pub struct DiffActor {
    repository: Option<Arc<Repository>>,
    initial: BaseSelection,
    load: Option<(DocumentRevision, oneshot::Sender<()>)>,
    document: Option<(DocumentRevision, String)>,
    live: Option<(DiffClient, DiffServer)>,
    publication: Option<Arc<ClientState>>,
    encoded: Option<String>,
}

impl Instance for DiffActor {
    type Contract = Diff;
    fn initial_state(&self) -> DiffState {
        DiffState { base: self.initial.clone(), view: DiffView::Empty, live: None }
    }
}

impl DiffActor {
    fn publish(&mut self, state: Arc<ClientState>, cx: &mut Context<Self>) {
        let changed = self.publication.as_ref().is_none_or(|old| !old.same_snapshot(&state));
        self.publication = Some(state);
        self.encoded = None;
        cx.state_mut().live = Some(LiveRevision(NEXT_DOCUMENT.fetch_add(1, Ordering::Relaxed)));
        if changed {
            let _ = self.request(cx.state().view.target(), cx);
        }
    }

    fn follow(mut updates: ClientSubscription, cx: &mut Context<Self>) -> Result<(), DiffError> {
        cx.spawn(async move { (updates.changed().await, updates) }, |actor, (result, updates), cx| {
            let state = result
                .and_then(|state| {
                    Self::follow(updates, cx).map_err(|_| ClientError::Disconnected)?;
                    Ok(state)
                })
                .unwrap_or_else(|error| {
                    Arc::new(ClientState { connection: ConnectionState::Failed(error), ..ClientState::default() })
                });
            actor.publish(state, cx);
        })
        .map_err(|_| DiffError::Busy)
    }

    fn request(&mut self, target: Option<DiffTarget>, cx: &mut Context<Self>) -> Result<(), DiffError> {
        let repository = self.repository.clone().ok_or(DiffError::Unavailable)?;
        let Some(target) = target else {
            return Ok(());
        };
        // Reserve a unique generation even for a reopen. Only publish it on success.
        let revision = DocumentRevision(NEXT_DOCUMENT.fetch_add(1, Ordering::Relaxed));
        // FileSelected must use the renderer's exact target, including a commit or branch.
        if let Some(live) = &self.publication {
            let result = live
                .snapshot
                .as_deref()
                .ok_or(DiffError::Unavailable)
                .and_then(|snapshot| repository.patch(snapshot, &target.path));
            self.load = None;
            self.document = None;
            self.install(revision, target, result, &mut cx.state_mut().view);
            return Ok(());
        }
        let (cancel, cancelled) = oneshot::channel();
        let path = target.path.clone();
        let comparison = cx.state().base.clone();
        let work = async move {
            tokio::select! {
                biased;
                _ = cancelled => None,
                snapshot = repository.snapshot(&comparison) => Some((revision, snapshot.and_then(|doc| repository.patch(&doc, &path)))),
            }
        };
        cx.spawn(work, |actor, completion, cx| {
            if let Some((id, result)) = completion {
                actor.complete(id, result, &mut cx.state_mut().view);
            }
        })
        .map_err(|_| DiffError::Busy)?;
        // Drop the previous sender only after admission succeeds.
        self.load = Some((revision, cancel));
        self.document = None;
        cx.state_mut().view = DiffView::Loading { target };
        Ok(())
    }

    fn complete(&mut self, document: DocumentRevision, result: Result<String, DiffError>, view: &mut DiffView) {
        // A superseded task may already have queued its completion before cancellation.
        if self.load.take_if(|(id, _)| *id == document).is_none() {
            return;
        }
        let DiffView::Loading { target } = view else { return };
        self.install(document, target.clone(), result, view);
    }

    fn install(
        &mut self,
        document: DocumentRevision,
        target: DiffTarget,
        result: Result<String, DiffError>,
        view: &mut DiffView,
    ) {
        *view = match result {
            Ok(text) => {
                self.document = Some((document, text));
                DiffView::Ready { target, document }
            }
            Err(error) => DiffView::Failed { target, error },
        };
    }
}

impl DiffView {
    fn target(&self) -> Option<DiffTarget> {
        match self {
            Self::Empty => None,
            Self::Loading { target } | Self::Ready { target, .. } | Self::Failed { target, .. } => Some(target.clone()),
        }
    }
}

#[block_impl(super::Diff)]
impl DiffActor {
    async fn review(&mut self, request: LiveRequest, cx: &mut Context<Self>) -> Result<LiveReply, DiffError> {
        if matches!(request, LiveRequest::Start) && self.live.is_none() {
            // The live engine serves a whole repository, never widen a subtree grant.
            let repo =
                self.repository.as_ref().filter(|r| r.prefix.as_os_str().is_empty()).ok_or(DiffError::Unavailable)?;
            let server =
                DiffServer::open(repo.git.root(), ServerOptions::default()).await.map_err(|_| DiffError::LoadFailed)?;
            let transport = server.connect().map_err(|_| DiffError::LoadFailed)?;
            let client = DiffClient::from_transport(transport, ClientOptions::default())
                .await
                .map_err(|_| DiffError::LoadFailed)?;
            Self::follow(client.subscribe(), cx)?;
            self.publish(client.state(), cx);
            self.live = Some((client, server));
        }
        let (client, _) = self.live.as_ref().ok_or(DiffError::Unavailable)?;
        let event = match request {
            LiveRequest::Start => return Ok(LiveReply::Action(Ok(()))),
            LiveRequest::Lookup(lookup) => return Ok(LiveReply::Lookup(client.lookup(lookup).await)),
            LiveRequest::SetBase(base) => DiffReviewEvent::SetBase(base),
            LiveRequest::SetTarget(target) => DiffReviewEvent::SetTarget(target),
            LiveRequest::Refresh => DiffReviewEvent::Refresh,
        };
        Ok(LiveReply::Action(client.handle(event).await))
    }

    async fn repository_action(&mut self, request: LiveWrite) -> Result<LiveReply, DiffError> {
        let (client, _) = self.live.as_ref().ok_or(DiffError::Unavailable)?;
        match request.0 {
            event @ (DiffReviewEvent::RepositoryAction(_)
            | DiffReviewEvent::SubmitReview(_)
            | DiffReviewEvent::Cancel) => Ok(LiveReply::Action(client.handle(event).await)),
            _ => Err(DiffError::Unavailable),
        }
    }

    fn live_page(
        &mut self,
        revision: LiveRevision,
        offset: u64,
        cx: &mut Context<Self>,
    ) -> Result<LivePage, DiffError> {
        if cx.state().live != Some(revision) {
            return Err(DiffError::StaleDocument);
        }
        let state = self.publication.as_ref().ok_or(DiffError::StaleDocument)?;
        if self.encoded.is_none() {
            self.encoded = Some(serde_json::to_string(state).map_err(|_| DiffError::LoadFailed)?);
        }
        let text = self.encoded.as_deref().ok_or(DiffError::LoadFailed)?;
        if text.len() <= 65536 {
            return if offset == 0 { Ok(LivePage::Complete(state.clone())) } else { Err(DiffError::InvalidPage) };
        }
        page(text, offset, 65536).map(LivePage::Fragment)
    }

    fn open(&mut self, path: RepoPath, line: u32, side: Side, cx: &mut Context<Self>) -> Result<(), DiffError> {
        let line = NonZeroU32::new(line).ok_or(DiffError::InvalidLine)?;
        self.request(Some(DiffTarget { path, line, side }), cx)
    }

    fn set_base(&mut self, base: BaseSelection, cx: &mut Context<Self>) -> Result<(), DiffError> {
        validate_base(&base)?;
        cx.state_mut().base = base;
        self.refresh(cx)
    }

    fn refresh(&mut self, cx: &mut Context<Self>) -> Result<(), DiffError> {
        self.request(cx.state().view.target(), cx)
    }

    async fn changed_files(
        &self,
        offset: u32,
        limit: u32,
        cx: &mut Context<Self>,
    ) -> Result<ChangedFilesPage, DiffError> {
        if !(1..=256).contains(&limit) {
            return Err(DiffError::InvalidPage);
        }
        let repo = self.repository.as_ref().ok_or(DiffError::Unavailable)?;
        let snapshot = repo.snapshot(&cx.state().base).await?;
        let mut files = snapshot.files.iter().filter_map(|file| repo.relative(file)).skip(offset as usize);
        let paths = files.by_ref().take(limit as usize).collect();
        let next = files.next().and_then(|_| offset.checked_add(limit));
        Ok(ChangedFilesPage { paths, next })
    }

    fn document(&self, revision: DocumentRevision, offset: u64, limit: u32) -> Result<DocumentPage, DiffError> {
        let (_, text) =
            self.document.as_ref().filter(|(current, _)| *current == revision).ok_or(DiffError::StaleDocument)?;
        page(text, offset, limit)
    }
}

fn page(text: &str, offset: u64, limit: u32) -> Result<DocumentPage, DiffError> {
    let start = usize::try_from(offset).map_err(|_| DiffError::InvalidPage)?;
    if !(4..=65536).contains(&limit) || !text.is_char_boundary(start) {
        return Err(DiffError::InvalidPage);
    }
    let end = text.floor_char_boundary(start.saturating_add(limit as usize));
    Ok(DocumentPage { text: text[start..end].to_owned(), next: (end < text.len()).then_some(end as u64) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::InvalidPath;

    #[test]
    fn queued_success_and_failure_cannot_replace_a_newer_load() -> Result<(), InvalidPath> {
        let current = DocumentRevision(2);
        let target = DiffTarget { path: RepoPath::parse("b")?, line: NonZeroU32::MIN, side: Side::New };
        let mut view = DiffView::Loading { target: target.clone() };
        let mut actor = DiffActor { load: Some((current, oneshot::channel().0)), ..DiffActor::default() };
        for result in [Ok("stale".into()), Err(DiffError::LoadFailed)] {
            actor.complete(DocumentRevision(1), result, &mut view);
            assert!(matches!(view, DiffView::Loading { .. }));
            assert!(actor.document.is_none());
        }
        actor.complete(current, Ok("current".into()), &mut view);
        actor.complete(DocumentRevision(1), Err(DiffError::NotChanged), &mut view);
        assert_eq!(view, DiffView::Ready { target, document: current });
        assert_eq!(actor.document, Some((current, "current".into())));
        Ok(())
    }
}
