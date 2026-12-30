use super::{Effect, ForegroundOperation, SessionCore, TurnEnd, ViewAction};
use crate::command::RequestId;
use crate::command::{AgentCommand, Command, PromptRejection, Reply};
use crate::composer::attachment::AttachmentOutcome;
use crate::composer::submission::Submission;
use agent_client_protocol::v2::schema as acp;
use clankerdiff_core::ReviewSubmission;
use foxfire_acp::aether::PromptSearchParams;
use foxfire_acp::artifact::comment::ArtifactComment;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedPrompt {
    pub request_id: RequestId,
    pub origin: Option<RequestId>,
    pub submission: Submission,
}

impl SessionCore {
    pub fn submit(&mut self, origin: Option<RequestId>, submission: Submission) {
        if !self.foreground.is_idle() {
            self.reply(origin, Reply::SubmissionRestored(submission));
            return;
        }
        if self.view.is_some() {
            return self.intent(ViewAction::Submit(origin, submission));
        }
        let attachments = submission.attachments();
        self.foreground = ForegroundOperation::PreparingPrompt(origin, submission);
        if attachments.is_empty() {
            self.finish_submission(AttachmentOutcome::default());
        } else {
            let access = self.session.workspace_access();
            self.effects.push(Effect::Dispatch(Command::PrepareSubmission { attachments, access }));
        }
    }

    /// Queue content the host has already read under its workspace grant. Never reopen its paths.
    pub fn submit_prepared(&mut self, submission: Submission, blocks: Vec<acp::ContentBlock>) -> bool {
        if self.view.is_some() || !self.foreground.is_idle() || self.session.media_support_error(&blocks).is_some() {
            return false;
        }
        self.start_prompt(None, submission, blocks);
        true
    }

    pub fn send_suggestion(&mut self, origin: Option<RequestId>, index: usize) {
        if self.view.is_some() {
            return self.intent(ViewAction::Suggestion(origin, index));
        }
        let Some(suggestion) = self.prompt_suggestions.get(index).filter(|_| self.foreground.is_idle()) else {
            return;
        };
        let (submission, content) =
            (Submission::from(prompt_suggestion_text(suggestion).as_str()), suggestion.prompt.clone());
        self.send_prompt(origin, submission, content);
    }

    pub fn submit_review(&mut self, origin: Option<RequestId>, submission: ReviewSubmission) {
        if !self.foreground.is_idle() {
            self.notify("Cannot submit review while a prompt or session transition is in progress");
            return;
        }
        if self.view.is_some() {
            return self.intent(ViewAction::Review(origin, submission));
        }
        let prompt = submission.formatted.as_str();
        self.notify(&format!("Submitted review of working tree diff.\n{prompt}"));
        self.start_prompt(origin, Submission::from(prompt), Vec::new());
        self.reply(origin, Reply::ReviewSubmitted);
    }

    pub fn search_prompts(&mut self, query: &str) {
        if self.prompt_search.set_query(query) {
            self.dispatch(AgentCommand::SearchPrompts(PromptSearchParams { query: query.to_owned(), limit: None }));
        } else {
            self.effects.push(Effect::PromptSearchUpdated);
        }
    }

    pub(super) fn finish_submission(&mut self, outcome: AttachmentOutcome) {
        let Some((origin, submission)) = self.foreground.take_prepared_prompt() else {
            return;
        };
        let media_error = self.session.media_support_error(&outcome.blocks);
        if media_error.is_some() {
            self.reply(origin, Reply::SubmissionRestored(submission));
        } else {
            self.start_prompt(origin, submission, outcome.blocks);
        }
        for warning in &outcome.warnings {
            self.notify(warning);
        }
        if let Some(message) = media_error {
            self.report_error(&message);
        }
    }

    pub(super) fn finish_prompt(&mut self, request_id: RequestId, result: Result<(), PromptRejection>) {
        let Some(index) = self.queued_prompts.iter().position(|prompt| prompt.request_id == request_id) else {
            return;
        };
        let prompt = self.queued_prompts.remove(index);
        if let Err(rejection) = result {
            self.reply(prompt.origin, Reply::SubmissionRestored(prompt.submission));
            match rejection {
                PromptRejection::Cancelled => self.end_turn(TurnEnd::Cancelled),
                PromptRejection::Failed(error) => self.report_error(&format!("Failed to send prompt: {error}")),
                PromptRejection::Interrupted => {
                    self.report_error("Failed to send prompt: the connection closed before the agent answered");
                }
            }
        }
        self.announce_if_settled();
    }

    fn start_prompt(&mut self, origin: Option<RequestId>, submission: Submission, attachments: Vec<acp::ContentBlock>) {
        let (skills, text) = self.invoked_skills(&submission.text);
        let skills = skills.into_iter().map(|name| acp::ContentBlock::Skill(acp::SkillReference::new(name)));
        let text = (!text.trim().is_empty()).then(|| acp::ContentBlock::from(text));
        let comments = submission.comments.iter().map(ArtifactComment::to_block);
        let links = submission.links.iter().cloned().map(acp::ContentBlock::ResourceLink);
        let content = skills.chain(text).chain(comments).chain(attachments).chain(links).collect();
        self.send_prompt(origin, submission, content);
    }

    fn invoked_skills<'a>(&self, text: &'a str) -> (Vec<&'a str>, &'a str) {
        if !self.session.takes_skill_references() {
            return (Vec::new(), text);
        }
        let is_skill = |name: &str| self.available_commands.iter().any(|command| command.skill && command.name == name);
        let mut names = Vec::new();
        for word in text.split_whitespace() {
            let Some(name) = word.strip_prefix('/') else { continue };
            let name = name.trim_end_matches(['.', ',', ';', ':', '!', '?', ')']);
            if is_skill(name) && !names.contains(&name) {
                names.push(name);
            }
        }
        let rest = text.strip_prefix('/').and_then(|invocation| {
            let (name, rest) = invocation.split_once(char::is_whitespace).unwrap_or((invocation, ""));
            is_skill(name).then(|| rest.trim_start())
        });
        (names, rest.unwrap_or(text))
    }

    fn send_prompt(&mut self, origin: Option<RequestId>, submission: Submission, content: Vec<acp::ContentBlock>) {
        let request_id = RequestId::next();
        let request = acp::PromptRequest::new(self.session_id().clone(), content)
            .idempotency_key(acp::IdempotencyKey::generate());
        self.dispatch(AgentCommand::Prompt { request_id, request });
        self.queued_prompts.push(QueuedPrompt { request_id, origin, submission });
    }
}

pub fn prompt_suggestion_text(suggestion: &acp::PromptSuggestion) -> String {
    let parts = suggestion.prompt.iter().filter_map(|block| match block {
        acp::ContentBlock::Text(text) => Some(text.text.trim()),
        acp::ContentBlock::ResourceLink(link) => Some(link.name.as_str()),
        _ => None,
    });
    parts.filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ")
}
