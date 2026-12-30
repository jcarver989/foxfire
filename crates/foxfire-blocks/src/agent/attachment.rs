use crate::files::RepoPath;
use foxfire_acp::artifact::comment::ArtifactComment;
#[cfg(all(feature = "client", not(target_arch = "wasm32")))]
use foxfire_core::{
    composer::attachment::PromptAttachment,
    native::{PreparedAttachment, prepare_client_attachment},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Prompt content supplied by a client. Only workspace files are read on the host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Attachment {
    /// A UTF-8 file relative to the active workspace. At most 1 MiB.
    File { path: RepoPath },
    /// A named UTF-8 resource up to 1 MiB. The name is a label, never a path to open.
    Text { name: RepoPath, text: String },
    /// A comment pinned to a version of a published artifact.
    Comment { comment: ArtifactComment },
    /// Standard padded base64 for a PNG, JPEG, GIF or WebP image.
    Image { mime_type: String, data: String },
}

#[cfg(all(feature = "client", not(target_arch = "wasm32")))]
impl Attachment {
    pub(crate) fn from_client_file(file: &PromptAttachment) -> Result<Self, String> {
        let name = RepoPath::parse(&file.display_name).map_err(|e| e.to_string())?;
        match prepare_client_attachment(file)? {
            PreparedAttachment::Text { text, .. } => Ok(Self::Text { name, text }),
            PreparedAttachment::Image { mime_type, data } => Ok(Self::Image { mime_type, data }),
            PreparedAttachment::Audio { .. } => Err("Remote uploads must be images or UTF-8 text".into()),
        }
    }
}

#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
pub(super) use host::prepare;

#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
mod host {
    use super::Attachment;
    use crate::agent::AgentError;
    use crate::files::RepoPath;
    use agent_client_protocol::v2::schema::{
        ContentBlock, EmbeddedResource, EmbeddedResourceResource, ImageContent, TextResourceContents,
    };
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use cap_std::{ambient_authority, fs::Dir};
    use foxfire_core::composer::attachment::PromptAttachment;
    use foxfire_core::composer::submission::Submission;
    use foxfire_core::session_core::SessionCore;
    use foxfire_core::session_model::{SessionModel, WorkspaceAccess};
    use std::fmt::Write;
    use std::io::Read;
    use std::path::Path;
    use tokio::task::spawn_blocking;

    const MAX_TEXT: usize = 1024 * 1024;
    const MAX_TOTAL: usize = 5 * 1024 * 1024;

    pub(in crate::agent) struct Prepared {
        submission: Submission,
        blocks: Vec<ContentBlock>,
    }

    pub(in crate::agent) async fn prepare(
        session: &SessionModel,
        text: String,
        attachments: Vec<Attachment>,
    ) -> Result<Prepared, AgentError> {
        if attachments.len() > 32 || text.len() > MAX_TEXT {
            return Err(AgentError::InvalidInput);
        }
        let root = (session.workspace_access() == WorkspaceAccess::Local).then(|| session.working_dir().to_owned());
        spawn_blocking(move || {
            let mut submission = Submission { text, ..Submission::default() };
            let mut blocks = Vec::with_capacity(attachments.len());
            let mut remaining = MAX_TOTAL;
            let workspace = if attachments.iter().any(|a| matches!(a, Attachment::File { .. })) {
                let root = root.as_deref().ok_or(AgentError::InvalidInput)?;
                let dir = Dir::open_ambient_dir(root, ambient_authority()).map_err(|_| AgentError::InvalidInput)?;
                Some((root, dir))
            } else {
                None
            };
            for attachment in attachments {
                let (block, size) = match attachment {
                    Attachment::File { path } => {
                        let (root, dir) = workspace.as_ref().ok_or(AgentError::InvalidInput)?;
                        let text = read_file(dir, &path)?;
                        submission.mentions.push(PromptAttachment::in_workspace(root.join(path.as_str()), root));
                        resource(&path, text)?
                    }
                    Attachment::Text { name, text } => {
                        submission.mentions.push(PromptAttachment::new(name.as_str().into(), Path::new("")));
                        resource(&name, text)?
                    }
                    Attachment::Comment { comment } => {
                        let size = serde_json::to_vec(&comment).map_err(|_| AgentError::InvalidInput)?.len();
                        if size > MAX_TEXT || comment.note.trim().is_empty() {
                            return Err(AgentError::InvalidInput);
                        }
                        remaining = remaining.checked_sub(size).ok_or(AgentError::InvalidInput)?;
                        submission.comments.push(comment);
                        continue;
                    }
                    Attachment::Image { mime_type, data } => {
                        if !matches!(mime_type.as_str(), "image/png" | "image/jpeg" | "image/gif" | "image/webp")
                            || data.is_empty()
                            || data.len() > remaining.div_ceil(3) * 4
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
        pub(in crate::agent) fn submit(self, core: &mut SessionCore) -> Result<(), AgentError> {
            core.submit_prepared(self.submission, self.blocks).then_some(()).ok_or(AgentError::InvalidInput)
        }
    }

    fn read_file(dir: &Dir, path: &RepoPath) -> Result<String, AgentError> {
        let path = path.as_str();
        if !dir.metadata(path).is_ok_and(|meta| meta.is_file()) {
            return Err(AgentError::InvalidInput);
        }
        let file = dir.open(path).map_err(|_| AgentError::InvalidInput)?;
        if !file.metadata().is_ok_and(|meta| meta.is_file()) {
            return Err(AgentError::InvalidInput);
        }
        let mut text = String::new();
        file.take(MAX_TEXT as u64 + 1).read_to_string(&mut text).map_err(|_| AgentError::InvalidInput)?;
        Ok(text)
    }

    fn resource(name: &RepoPath, text: String) -> Result<(ContentBlock, usize), AgentError> {
        if text.len() > MAX_TEXT || text.contains('\0') {
            return Err(AgentError::InvalidInput);
        }
        let mut uri = String::from("attachment:///");
        for byte in name.as_str().bytes() {
            if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
                uri.push(char::from(byte));
            } else {
                write!(uri, "%{byte:02X}").map_err(|_| AgentError::InvalidInput)?;
            }
        }
        let size = text.len();
        let content = TextResourceContents::new(text, uri).mime_type("text/plain");
        let block =
            ContentBlock::Resource(EmbeddedResource::new(EmbeddedResourceResource::TextResourceContents(content)));
        Ok((block, size))
    }
}

#[cfg(all(test, feature = "client", not(target_arch = "wasm32")))]
mod tests {
    use super::Attachment;
    use foxfire_core::composer::attachment::PromptAttachment;
    use foxfire_core::testing::TestWorkspace;

    #[test]
    fn uploads_use_only_the_validated_label_and_reject_audio_and_truncation() -> Result<(), String> {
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
        assert_eq!(
            Attachment::from_client_file(&audio).err().as_deref(),
            Some("Remote uploads must be images or UTF-8 text")
        );
        let large = file("large.txt", &vec![b'x'; 1024 * 1024 + 1]);
        assert_eq!(Attachment::from_client_file(&large).err().as_deref(), Some("Truncated large.txt to 1048576 bytes"));
        Ok(())
    }
}
