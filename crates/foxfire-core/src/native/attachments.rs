use crate::composer::attachment::{
    AttachedFile, AttachmentKind, AttachmentOrigin, AttachmentOutcome, MAX_EMBED_TEXT_BYTES, MAX_MEDIA_BYTES,
    PromptAttachment, attachment_type, classify_attachment,
};
use crate::session_model::WorkspaceAccess;
use agent_client_protocol::v2::schema as acp;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use std::fmt::Write;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::str::from_utf8;
use thiserror::Error;
use url::Url;

/// Classifies dropped or picked paths using the local filesystem.
pub fn classify_paths(paths: impl IntoIterator<Item = PathBuf>, root: &Path) -> Vec<AttachedFile> {
    paths
        .into_iter()
        .map(|path| {
            let kind = if path.is_file() { classify_attachment(&path) } else { AttachmentKind::Unsupported };
            let attachment = PromptAttachment::new(path, root);
            match kind {
                AttachmentKind::Image | AttachmentKind::Audio => AttachedFile::Media(attachment),
                AttachmentKind::Text => AttachedFile::Mention(attachment),
                AttachmentKind::Unsupported => AttachedFile::Unsupported(attachment),
            }
        })
        .collect()
}

fn read_capped(reader: impl Read, limit: usize) -> Result<Vec<u8>, AttachmentError> {
    let mut bytes = Vec::new();
    reader.take((limit as u64).saturating_add(1)).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Errors validating attachment contents, independent of how the file was opened.
#[derive(Debug, Error)]
pub enum AttachmentError {
    #[error(transparent)]
    Read(#[from] io::Error),
    #[error("attachment exceeds the byte limit")]
    TooLarge,
    #[error("attachment is not valid UTF-8")]
    InvalidUtf8,
    #[error("attachment contains a NUL byte")]
    Nul,
}

/// Why a file could not be attached whole. Each names the file as the user sees it.
#[derive(Debug, Error)]
pub enum PrepareError {
    #[error("Cannot upload an agent workspace file")]
    AgentFile,
    #[error("Failed to read {name}: {source}")]
    Read { name: String, source: AttachmentError },
    #[error("Skipped {0}: file too large (max {MAX_MEDIA_BYTES})")]
    TooLarge(String),
    #[error("Skipped binary or non-UTF8 file: {0}")]
    Binary(String),
    #[error("Truncated {0} to {MAX_EMBED_TEXT_BYTES} bytes")]
    Truncated(String),
    #[error("Failed to build file URI for {0}")]
    Uri(String),
    #[error(transparent)]
    Invalid(#[from] AttachmentError),
}

/// Reads complete, NUL-free UTF-8 from an already authorized reader.
pub fn read_attachment_text(reader: impl Read, limit: usize) -> Result<String, AttachmentError> {
    let bytes = read_capped(reader, limit)?;
    let text = String::from_utf8(bytes).map_err(|_| AttachmentError::InvalidUtf8)?;
    validate_attachment_text(&text, limit)?;
    Ok(text)
}

/// Checks a complete text attachment without copying inline content.
pub fn validate_attachment_text(text: &str, limit: usize) -> Result<(), AttachmentError> {
    if text.len() > limit {
        return Err(AttachmentError::TooLarge);
    }
    if text.contains('\0') {
        return Err(AttachmentError::Nul);
    }
    Ok(())
}

fn file_uri(path: &Path, display_name: &str) -> Result<String, PrepareError> {
    let uri_path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    Url::from_file_path(uri_path).map(|url| url.to_string()).map_err(|()| PrepareError::Uri(display_name.to_owned()))
}

/// File contents without a filesystem path or transport-specific resource URI.
pub enum PreparedAttachment {
    /// UTF-8 text, including files with unrecognized extensions.
    Text { mime_type: String, text: String },
    /// An image encoded as standard padded base64.
    Image { mime_type: String, data: String },
    /// Audio encoded as standard padded base64.
    Audio { mime_type: String, data: String },
}

/// Prepares a client file for upload, rejecting agent paths and partial contents.
pub fn prepare_client_attachment(file: &PromptAttachment) -> Result<PreparedAttachment, PrepareError> {
    if file.origin != AttachmentOrigin::Client {
        return Err(PrepareError::AgentFile);
    }
    let (contents, warning) = prepare_file(file)?;
    if let Some(warning) = warning {
        return Err(warning);
    }
    if let PreparedAttachment::Text { text, .. } = &contents {
        validate_attachment_text(text, MAX_EMBED_TEXT_BYTES)?;
    }
    Ok(contents)
}

/// Encodes local or agent-owned attachments for the active workspace.
pub fn build_attachments(attachments: &[PromptAttachment], access: WorkspaceAccess) -> AttachmentOutcome {
    let mut outcome = AttachmentOutcome::default();
    for attachment in attachments {
        if let Some(link) = agent_file_link(attachment, access) {
            outcome.blocks.push(link);
            continue;
        }
        let encoded = prepare_file(attachment)
            .and_then(|(contents, warning)| contents.into_block(attachment, access).map(|block| (block, warning)));
        match encoded {
            Ok((block, warning)) => {
                outcome.blocks.push(block);
                outcome.warnings.extend(warning.map(|warning| warning.to_string()));
            }
            Err(error) => outcome.warnings.push(error.to_string()),
        }
    }
    outcome
}

fn prepare_file(file: &PromptAttachment) -> Result<(PreparedAttachment, Option<PrepareError>), PrepareError> {
    let PromptAttachment { path, display_name, .. } = file;
    let (kind, mime_type) = attachment_type(path);
    let limit = match kind {
        AttachmentKind::Image | AttachmentKind::Audio => MAX_MEDIA_BYTES,
        AttachmentKind::Text | AttachmentKind::Unsupported => MAX_EMBED_TEXT_BYTES,
    };
    let bytes = File::open(path)
        .map_err(AttachmentError::from)
        .and_then(|file| read_capped(file, limit))
        .map_err(|source| PrepareError::Read { name: display_name.clone(), source })?;
    if matches!(kind, AttachmentKind::Text | AttachmentKind::Unsupported) {
        let (text, warning) = prepare_text(bytes, display_name)?;
        return Ok((PreparedAttachment::Text { mime_type, text }, warning));
    }
    if bytes.len() > MAX_MEDIA_BYTES {
        return Err(PrepareError::TooLarge(display_name.clone()));
    }
    let data = BASE64.encode(bytes);
    let media = if kind == AttachmentKind::Image {
        PreparedAttachment::Image { mime_type, data }
    } else {
        PreparedAttachment::Audio { mime_type, data }
    };
    Ok((media, None))
}

impl PreparedAttachment {
    fn into_block(self, file: &PromptAttachment, access: WorkspaceAccess) -> Result<acp::ContentBlock, PrepareError> {
        Ok(match self {
            Self::Image { mime_type, data } => acp::ContentBlock::Image(acp::ImageContent::new(data, mime_type)),
            Self::Audio { mime_type, data } => acp::ContentBlock::Audio(acp::AudioContent::new(data, mime_type)),
            Self::Text { mime_type, text } => {
                let uri = match access {
                    WorkspaceAccess::Local => file_uri(&file.path, &file.display_name)?,
                    WorkspaceAccess::Remote => attached_uri(&file.display_name),
                };
                text_resource(text, uri, mime_type)
            }
        })
    }
}

fn prepare_text(mut bytes: Vec<u8>, display_name: &str) -> Result<(String, Option<PrepareError>), PrepareError> {
    let truncated = bytes.len() > MAX_EMBED_TEXT_BYTES;
    if truncated {
        bytes.truncate(MAX_EMBED_TEXT_BYTES);
    }

    let text = match from_utf8(&bytes) {
        Ok(text) => text.to_string(),
        // Truncation can only split the final multi-byte code point, so back up to the
        // last complete boundary. A definite invalid sequence (error_len) means the file
        // is genuinely non-UTF-8 and must be rejected rather than silently truncated.
        Err(error) if truncated && error.error_len().is_none() => {
            from_utf8(&bytes[..error.valid_up_to()]).expect("valid_up_to marks a UTF-8 boundary").to_string()
        }
        Err(_) => return Err(PrepareError::Binary(display_name.to_owned())),
    };

    let warning = truncated.then(|| PrepareError::Truncated(display_name.to_owned()));
    Ok((text, warning))
}

/// Encodes a literal label, preserving separators but never interpreting existing percent escapes.
pub fn attached_uri(display_name: &str) -> String {
    let mut uri = String::from("attachment:///");
    for byte in display_name.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            write!(uri, "%{byte:02X}").expect("writing to a string cannot fail");
        }
    }
    uri
}

/// Builds a text resource from validated contents and a caller-selected URI.
pub fn text_resource(text: String, uri: String, mime_type: impl Into<String>) -> acp::ContentBlock {
    let content = acp::TextResourceContents::new(text, uri).mime_type(mime_type.into());
    acp::ContentBlock::Resource(acp::EmbeddedResource::new(acp::EmbeddedResourceResource::TextResourceContents(
        content,
    )))
}

/// Names a file for an agent that shares this filesystem to open itself.
pub fn workspace_file_link(path: &Path, name: String) -> Result<acp::ContentBlock, PrepareError> {
    let uri = file_uri(path, &name)?;
    let link = acp::ResourceLink::new(name, uri)
        .mime_type(attachment_type(path).1)
        .size(fs::metadata(path).ok().map(|file| file.len()));
    Ok(acp::ContentBlock::ResourceLink(link))
}

/// Names a file that only the agent can read.
fn agent_file_link(file: &PromptAttachment, access: WorkspaceAccess) -> Option<acp::ContentBlock> {
    (access == WorkspaceAccess::Remote && file.origin == AttachmentOrigin::Agent).then(|| {
        let mut url = Url::parse("file:///").expect("a valid base URL");
        url.set_path(&file.path.to_string_lossy());
        acp::ContentBlock::ResourceLink(acp::ResourceLink::new(file.display_name.clone(), url.to_string()))
    })
}
