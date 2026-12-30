#[cfg(all(feature = "session", not(target_arch = "wasm32")))]
use crate::files::InvalidPath;
use crate::files::RepoPath;
use foxfire_acp::artifact::comment::ArtifactComment;
#[cfg(all(feature = "session", not(target_arch = "wasm32")))]
use foxfire_core::{
    composer::attachment::PromptAttachment,
    native::{PrepareError, PreparedAttachment, prepare_client_attachment},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
#[cfg(all(feature = "session", not(target_arch = "wasm32")))]
use thiserror::Error;

/// Prompt content supplied by a client. Only workspace files are read on the host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Attachment {
    /// A file relative to the active workspace. UTF-8 text of up to 1 MiB is embedded; the agent
    /// gets a link to open anything else itself.
    File { path: RepoPath },
    /// A named UTF-8 resource up to 1 MiB. The name is a label, never a path to open.
    Text { name: RepoPath, text: String },
    /// A comment pinned to a version of a published artifact.
    Comment { comment: ArtifactComment },
    /// Something elsewhere that the agent can fetch, by absolute URI. The host never opens it, and
    /// refuses `file:` URIs. Use [`Self::File`] for workspace files.
    Link { name: String, uri: String, mime_type: Option<String>, size: Option<u64> },
    /// Standard padded base64 for a PNG, JPEG, GIF or WebP image.
    Image { mime_type: String, data: String },
}

/// Why a client's own file could not be uploaded with a prompt.
#[cfg(all(feature = "session", not(target_arch = "wasm32")))]
#[derive(Debug, Error)]
pub(crate) enum UploadError {
    #[error(transparent)]
    Name(#[from] InvalidPath),
    #[error(transparent)]
    Contents(#[from] PrepareError),
    #[error("Remote uploads must be images or UTF-8 text")]
    Audio,
}

#[cfg(all(feature = "session", not(target_arch = "wasm32")))]
impl Attachment {
    pub(crate) fn from_client_file(file: &PromptAttachment) -> Result<Self, UploadError> {
        let name = RepoPath::parse(&file.display_name)?;
        match prepare_client_attachment(file)? {
            PreparedAttachment::Text { text, .. } => Ok(Self::Text { name, text }),
            PreparedAttachment::Image { mime_type, data } => Ok(Self::Image { mime_type, data }),
            PreparedAttachment::Audio { .. } => Err(UploadError::Audio),
        }
    }
}

#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
pub(super) use host::prepare;

#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
mod host {
    use super::Attachment;
    use crate::agent::AgentError;
    use crate::file_tree::WorkspaceFs;
    use crate::files::RepoPath;
    use agent_client_protocol::v2::schema::{ContentBlock, ImageContent, MediaType, ResourceLink};
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use foxfire_core::composer::attachment::{
        MAX_EMBED_TEXT_BYTES, MAX_MEDIA_BYTES, PromptAttachment, is_image_mime_type,
    };
    use foxfire_core::composer::submission::Submission;
    use foxfire_core::native::{
        AttachmentError, attached_uri, read_attachment_text, text_resource, validate_attachment_text,
        workspace_file_link,
    };
    use foxfire_core::session_core::AgentSession;
    use foxfire_core::session_model::{SessionModel, WorkspaceAccess};
    use std::path::Path;
    use tokio::task::spawn_blocking;
    use url::Url;

    const MAX_LINK_BYTES: usize = 8 * 1024;
    const MAX_ATTACHMENTS: usize = 32;
    const MAX_TOTAL: usize = MAX_MEDIA_BYTES;

    pub(in crate::agent) struct Prepared {
        submission: Submission,
        blocks: Vec<ContentBlock>,
    }

    pub(in crate::agent) async fn prepare(
        session: &SessionModel,
        mut submission: Submission,
        attachments: Vec<Attachment>,
    ) -> Result<Prepared, AgentError> {
        if attachments.len() > MAX_ATTACHMENTS || submission.text.len() > MAX_EMBED_TEXT_BYTES {
            return Err(AgentError::InvalidInput);
        }
        let root = (session.workspace_access() == WorkspaceAccess::Local).then(|| session.working_dir().to_owned());
        spawn_blocking(move || {
            let mut blocks = Vec::with_capacity(attachments.len());
            let mut remaining = MAX_TOTAL;
            let workspace = if attachments.iter().any(|a| matches!(a, Attachment::File { .. })) {
                let root = root.as_deref().ok_or(AgentError::InvalidInput)?;
                let fs = WorkspaceFs::open(root).map_err(|_| AgentError::InvalidInput)?;
                Some((root, fs))
            } else {
                None
            };
            for attachment in attachments {
                let (block, size) = match attachment {
                    Attachment::File { path } => {
                        let (root, fs) = workspace.as_ref().ok_or(AgentError::InvalidInput)?;
                        let file = fs.open_file(&path).map_err(|_| AgentError::InvalidInput)?;
                        let on_disk = root.join(path.as_str());
                        let content = match read_attachment_text(file, MAX_EMBED_TEXT_BYTES.min(remaining)) {
                            Ok(text) => resource(&path, text),
                            Err(AttachmentError::Read(_)) => return Err(AgentError::InvalidInput),
                            Err(AttachmentError::TooLarge | AttachmentError::InvalidUtf8 | AttachmentError::Nul) => {
                                let link = workspace_file_link(&on_disk, path.as_str().into());
                                (link.map_err(|_| AgentError::InvalidInput)?, 0)
                            }
                        };
                        submission.mentions.push(PromptAttachment::in_workspace(on_disk, root));
                        content
                    }
                    Attachment::Text { name, text } => {
                        submission.mentions.push(PromptAttachment::new(name.as_str().into(), Path::new("")));
                        validate_attachment_text(&text, MAX_EMBED_TEXT_BYTES).map_err(|_| AgentError::InvalidInput)?;
                        resource(&name, text)
                    }
                    Attachment::Comment { comment } => {
                        let size = serde_json::to_vec(&comment).map_err(|_| AgentError::InvalidInput)?.len();
                        if size > MAX_EMBED_TEXT_BYTES || comment.note.trim().is_empty() {
                            return Err(AgentError::InvalidInput);
                        }
                        remaining = remaining.checked_sub(size).ok_or(AgentError::InvalidInput)?;
                        submission.comments.push(comment);
                        continue;
                    }
                    Attachment::Link { name, uri, mime_type, size } => {
                        let length = name.len() + uri.len() + mime_type.as_ref().map_or(0, String::len);
                        let remote = Url::parse(&uri).is_ok_and(|uri| uri.scheme() != "file");
                        if name.trim().is_empty() || !remote || length > MAX_LINK_BYTES {
                            return Err(AgentError::InvalidInput);
                        }
                        let link = ResourceLink::new(name, uri).mime_type(mime_type.map(MediaType::new)).size(size);
                        submission.links.push(link);
                        continue;
                    }
                    Attachment::Image { mime_type, data } => {
                        if !is_image_mime_type(&mime_type) || data.is_empty() || data.len() > remaining.div_ceil(3) * 4
                        {
                            return Err(AgentError::InvalidInput);
                        }
                        let size = STANDARD.decode(&data).map_err(|_| AgentError::InvalidInput)?.len();
                        let block = ContentBlock::Image(ImageContent::new(data, mime_type));
                        submission.media.push(PromptAttachment::new("image".into(), Path::new("")));
                        (block, size)
                    }
                };
                remaining = remaining.checked_sub(size).ok_or(AgentError::InvalidInput)?;
                blocks.push(block);
            }
            Ok(Prepared { submission, blocks })
        })
        .await
        .map_err(|_| AgentError::InvalidInput)?
    }

    impl Prepared {
        pub(in crate::agent) fn submit(self, core: &mut AgentSession) -> Result<(), AgentError> {
            core.submit_prepared(self.submission, self.blocks).then_some(()).ok_or(AgentError::InvalidInput)
        }
    }

    fn resource(name: &RepoPath, text: String) -> (ContentBlock, usize) {
        let size = text.len();
        (text_resource(text, attached_uri(name.as_str()), "text/plain"), size)
    }
}

#[cfg(all(test, feature = "session", not(target_arch = "wasm32")))]
mod tests {
    use super::{Attachment, UploadError};
    use foxfire_core::composer::attachment::PromptAttachment;
    use foxfire_core::native::PrepareError;
    use foxfire_core::testing::TestWorkspace;

    #[test]
    fn uploads_use_only_the_validated_label_and_reject_audio_and_truncation() -> Result<(), UploadError> {
        let workspace = TestWorkspace::new();
        let file = |name: &str, bytes: &[u8]| PromptAttachment::new(workspace.write(name, bytes), workspace.root());
        let mut note = file("private/note.txt", b"hello");
        note.display_name = "note.txt".into();
        let Attachment::Text { name, text } = Attachment::from_client_file(&note)? else {
            panic!("expected text upload");
        };
        assert_eq!(name.as_str(), "note.txt");
        assert_eq!(text, "hello");
        note.display_name = "../note.txt".into();
        assert!(Attachment::from_client_file(&note).is_err());
        let audio = file("voice.wav", &[1]);
        assert!(matches!(Attachment::from_client_file(&audio), Err(UploadError::Audio)));
        let large = file("large.txt", &vec![b'x'; 1024 * 1024 + 1]);
        assert!(matches!(
            Attachment::from_client_file(&large),
            Err(UploadError::Contents(PrepareError::Truncated(name))) if name == "large.txt"
        ));
        Ok(())
    }
}
