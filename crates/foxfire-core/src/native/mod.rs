mod attachments;
pub mod fs;
mod git;
pub mod settings;

pub use attachments::{
    AttachmentError, PrepareError, PreparedAttachment, attached_uri, build_attachments, classify_paths,
    prepare_client_attachment, read_attachment_text, text_resource, validate_attachment_text, workspace_file_link,
};

use crate::path::home_relative_path;
use crate::session_model::WorkspaceStatus;
use std::path::Path;

/// What the client can tell about a working directory on this machine by itself.
pub fn local_status(cwd: &Path) -> WorkspaceStatus {
    WorkspaceStatus { display_dir: home_relative_path(cwd), git_ref: git::current_ref(cwd) }
}
