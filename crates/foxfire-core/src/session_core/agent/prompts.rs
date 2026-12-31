use super::AgentSession;
use crate::command::{AgentCommand, PromptRejection, Reply, RequestId};
use crate::composer::attachment::AttachmentOutcome;
use crate::composer::submission::Submission;
use crate::session_core::{Effect, ForegroundOperation, QueuedPrompt, QueuedPromptPreview};
use agent_client_protocol::v2::schema as acp;
use foxfire_acp::TurnOutcome;
use foxfire_acp::artifact::comment::ArtifactComment;

impl AgentSession {
    pub fn submit(&mut self, origin: Option<RequestId>, submission: Submission) {
        if !self.state.foreground.is_idle() {
            self.reply(origin, Reply::SubmissionRestored(submission));
            return;
        }
        let attachments = submission.attachments();
        self.state.foreground = ForegroundOperation::PreparingPrompt(origin, submission);
        if attachments.is_empty() {
            self.finish_submission(AttachmentOutcome::default());
        } else {
            let access = self.state.session.workspace_access();
            self.dispatch(AgentCommand::PrepareSubmission { attachments, access });
        }
    }

    /// Queue content the host has already read under its workspace grant. Never reopen its paths.
    pub fn submit_prepared(&mut self, submission: Submission, blocks: Vec<acp::ContentBlock>) -> bool {
        if !self.state.foreground.is_idle() || self.state.session.media_support_error(&blocks).is_some() {
            return false;
        }
        self.start_prompt(None, submission, blocks);
        true
    }

    /// Send a suggestion exactly as the agent wrote it. False if the agent no longer offers it.
    pub fn send_suggestion(&mut self, origin: Option<RequestId>, id: u64, mut submission: Submission) -> bool {
        let offered = self.state.prompt_suggestions().iter().position(|suggestion| suggestion.id == id);
        let Some(index) = offered.filter(|_| self.state.foreground.is_idle()) else { return false };
        submission.text.clone_from(&self.state.prompt_suggestions()[index].label);
        let content = self.suggested[index].prompt.clone();
        self.send_prompt(origin, submission, content);
        true
    }

    pub(super) fn finish_submission(&mut self, outcome: AttachmentOutcome) {
        let Some((origin, submission)) = self.state.foreground.take_prepared_prompt() else {
            return;
        };
        let media_error = self.state.session.media_support_error(&outcome.blocks);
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
        let Some(index) = self.state.queued_prompts.iter().position(|prompt| prompt.request_id == request_id) else {
            return;
        };
        let prompt = self.state.queued_prompts.remove(index);
        self.state.controls_mut().queued.remove(index);
        self.effects.push(Effect::PromptSettled { idempotency_key: prompt.idempotency_key, accepted: result.is_ok() });
        if let Err(rejection) = result {
            self.reply(prompt.origin, Reply::SubmissionRestored(prompt.submission));
            match rejection {
                PromptRejection::Cancelled => self.end_turn(TurnOutcome::Cancelled),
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
        if !self.state.session.takes_skill_references() {
            return (Vec::new(), text);
        }
        let is_skill =
            |name: &str| self.state.available_commands().iter().any(|command| command.skill && command.name == name);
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

    fn send_prompt(&mut self, origin: Option<RequestId>, submission: Submission, mut content: Vec<acp::ContentBlock>) {
        if let Some(meta) = &submission.meta
            && let Some(slot) = content.iter_mut().find_map(meta_mut)
        {
            for (key, value) in meta {
                slot.get_or_insert_default().entry(key).or_insert_with(|| value.clone());
            }
        }
        let key = submission.idempotency_key.clone().unwrap_or_else(acp::IdempotencyKey::generate);
        let request_id = RequestId::next();
        let request = acp::PromptRequest::new(self.session_id().clone(), content).idempotency_key(key.clone());
        self.dispatch(AgentCommand::Prompt { request_id, request });
        self.state.controls_mut().queued.push(QueuedPromptPreview {
            idempotency_key: key.to_string(),
            preview: preview(&submission),
            meta: submission.meta.clone(),
        });
        self.state.queued_prompts.push(QueuedPrompt { request_id, origin, idempotency_key: key, submission });
    }
}

fn meta_mut(block: &mut acp::ContentBlock) -> Option<&mut Option<acp::Meta>> {
    match block {
        acp::ContentBlock::Text(block) => Some(&mut block.meta),
        acp::ContentBlock::Image(block) => Some(&mut block.meta),
        acp::ContentBlock::Audio(block) => Some(&mut block.meta),
        acp::ContentBlock::ResourceLink(block) => Some(&mut block.meta),
        acp::ContentBlock::Resource(block) => Some(&mut block.meta),
        acp::ContentBlock::Skill(block) => Some(&mut block.meta),
        _ => None,
    }
}

fn preview(submission: &Submission) -> String {
    const PREVIEW_CHARS: usize = 256;
    let text = submission.text.trim();
    if !text.is_empty() {
        return text.chars().take(PREVIEW_CHARS).collect();
    }
    let files = submission.mentions.iter().chain(&submission.media).map(|file| file.display_name.as_str());
    let links = submission.links.iter().map(|link| link.name.as_str());
    let comments = submission.comments.iter().map(|comment| comment.note.as_str());
    files
        .chain(links)
        .chain(comments)
        .enumerate()
        .flat_map(|(index, name)| if index == 0 { "" } else { ", " }.chars().chain(name.chars()))
        .take(PREVIEW_CHARS)
        .collect()
}
