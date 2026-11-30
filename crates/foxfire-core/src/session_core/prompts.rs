use super::{Effect, ForegroundOperation, SessionCore, TurnEnd};
use crate::command::RequestId;
use crate::command::{AgentCommand, Command, PromptRejection};
use crate::composer::attachment::AttachmentOutcome;
use crate::composer::submission::Submission;
use agent_client_protocol::v2::schema as acp;
use foxfire_acp::aether::PromptSearchParams;
use foxfire_acp::artifact::comment::ArtifactComment;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedPrompt {
    pub request_id: RequestId,
    pub submission: Submission,
    pub content: Vec<acp::ContentBlock>,
    pub idempotency_key: acp::IdempotencyKey,
}

impl SessionCore {
    pub fn submit(&mut self, submission: Submission) {
        if !self.foreground.is_idle() {
            self.effects.push(Effect::RestoreSubmission(submission));
            return;
        }
        let attachments = submission.attachments();
        self.foreground = ForegroundOperation::PreparingPrompt(submission);
        if attachments.is_empty() {
            self.finish_submission(AttachmentOutcome::default());
        } else {
            let access = self.session.workspace_access();
            self.effects.push(Effect::Dispatch(Command::PrepareSubmission { attachments, access }));
        }
    }

    pub fn submit_review(&mut self, prompt: &str) {
        if !self.foreground.is_idle() {
            self.notify("Cannot submit review while a prompt or session transition is in progress");
            return;
        }
        self.notify(&format!("Submitted review of working tree diff.\n{prompt}"));
        self.start_prompt(Submission::from(prompt), Vec::new());
        self.effects.push(Effect::ReviewSubmitted);
    }

    pub fn search_prompts(&mut self, query: &str) {
        if self.prompt_search.set_query(query) {
            self.dispatch(AgentCommand::SearchPrompts(PromptSearchParams { query: query.to_owned(), limit: None }));
        } else {
            self.effects.push(Effect::PromptSearchUpdated);
        }
    }

    pub(super) fn finish_submission(&mut self, outcome: AttachmentOutcome) {
        let Some(submission) = self.foreground.take_prepared_prompt() else {
            return;
        };
        let media_error = self.session.media_support_error(&outcome.blocks);
        if media_error.is_some() {
            self.effects.push(Effect::RestoreSubmission(submission));
        } else {
            self.start_prompt(submission, outcome.blocks);
        }
        for warning in &outcome.warnings {
            self.notify(warning);
        }
        if let Some(message) = media_error {
            self.report_error(&message);
        }
    }

    pub fn retry_prompts(&mut self, prompts: Vec<QueuedPrompt>) {
        for prompt in prompts {
            self.send_prompt(QueuedPrompt { request_id: RequestId::next(), ..prompt });
        }
    }

    pub fn take_interrupted_prompts(&mut self) -> Vec<QueuedPrompt> {
        std::mem::take(&mut self.interrupted_prompts)
    }

    pub(super) fn finish_prompt(&mut self, request_id: RequestId, result: Result<(), PromptRejection>) {
        let Some(index) = self.queued_prompts.iter().position(|prompt| prompt.request_id == request_id) else {
            return;
        };
        let prompt = self.queued_prompts.remove(index);
        match result {
            Ok(()) => {}
            Err(PromptRejection::Interrupted) if self.session.retries_prompts() => {
                self.interrupted_prompts.push(prompt);
            }
            Err(rejection) => {
                self.effects.push(Effect::RestoreSubmission(prompt.submission));
                match rejection {
                    PromptRejection::Cancelled => self.end_turn(TurnEnd::Cancelled),
                    PromptRejection::Failed(error) => self.report_error(&format!("Failed to send prompt: {error}")),
                    PromptRejection::Interrupted => {
                        self.report_error("Failed to send prompt: the connection closed before the agent answered");
                    }
                }
            }
        }
        self.announce_if_settled();
    }

    pub(super) fn interrupt_prompts(&mut self) {
        if self.session.retries_prompts() {
            self.interrupted_prompts.append(&mut self.queued_prompts);
        }
    }

    fn start_prompt(&mut self, submission: Submission, attachments: Vec<acp::ContentBlock>) {
        let (skill, text) = match self.invoked_skill(&submission.text) {
            Some((name, rest)) => (Some(acp::ContentBlock::Skill(acp::SkillReference::new(name))), rest),
            None => (None, submission.text.as_str()),
        };
        let text = (!text.trim().is_empty()).then(|| acp::ContentBlock::from(text));
        let quoted = self.chat.as_ref().and_then(|chat| chat.quote(&submission.sources));
        let comments = submission.comments.iter().map(ArtifactComment::to_block);
        let content = skill.into_iter().chain(text).chain(quoted).chain(comments).chain(attachments).collect();
        let idempotency_key = acp::IdempotencyKey::generate();
        self.send_prompt(QueuedPrompt { request_id: RequestId::next(), submission, content, idempotency_key });
    }

    fn invoked_skill<'a>(&self, text: &'a str) -> Option<(&'a str, &'a str)> {
        let invocation = text.strip_prefix('/')?;
        let (name, rest) = invocation.split_once(char::is_whitespace).unwrap_or((invocation, ""));
        let known = self.available_commands.iter().any(|command| command.skill && command.name == name);
        (known && self.session.takes_skill_references()).then(|| (name, rest.trim_start()))
    }

    fn send_prompt(&mut self, prompt: QueuedPrompt) {
        self.dispatch(AgentCommand::Prompt {
            request_id: prompt.request_id,
            session_id: self.session_id().clone(),
            content: prompt.content.clone(),
            sources: prompt.submission.sources.clone(),
            idempotency_key: prompt.idempotency_key.clone(),
        });
        self.queued_prompts.push(prompt);
    }
}
