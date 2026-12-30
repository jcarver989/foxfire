use crate::artifact::comment::comment_number;
use agent_client_protocol::v2::schema as acp;
use std::borrow::Cow;

pub fn display_content_blocks(blocks: &[acp::ContentBlock]) -> Vec<acp::ContentBlock> {
    blocks.iter().map(display_block).collect()
}

pub(crate) fn display_block(block: &acp::ContentBlock) -> acp::ContentBlock {
    let acp::ContentBlock::Resource(resource) = block else { return block.clone() };
    let uri = match &resource.resource {
        acp::EmbeddedResourceResource::TextResourceContents(text) if comment_number(block).is_some() => {
            return acp::ContentBlock::from(text.text.clone());
        }
        acp::EmbeddedResourceResource::TextResourceContents(text) => &text.uri,
        acp::EmbeddedResourceResource::BlobResourceContents(blob) => &blob.uri,
        _ => return acp::ContentBlock::from("[Unknown resource type]"),
    };
    acp::ContentBlock::from(format!("[Resource: {uri}]"))
}

/// Converts ACP `ContentBlock` to plain text.
///
/// Embedded resources (e.g., file attachments) are formatted with their URI
/// and content for inclusion in the agent's context.
pub fn map_content_blocks_to_text(blocks: &[acp::ContentBlock]) -> String {
    blocks.iter().map(block_text).collect::<Vec<_>>().join("\n")
}

pub fn first_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|line| !line.is_empty())
}

pub fn prompt_title(text: Option<&str>) -> String {
    truncate_title(text.and_then(first_line).unwrap_or("Media prompt"))
}

pub fn truncate_title(text: &str) -> String {
    if text.len() <= MAX_TITLE_LEN {
        text.to_owned()
    } else {
        format!("{}…", &text[..text.floor_char_boundary(MAX_TITLE_LEN)])
    }
}

const MAX_TITLE_LEN: usize = 80;

pub fn first_text(blocks: &[acp::ContentBlock]) -> Option<&str> {
    blocks.iter().find_map(|block| match block {
        acp::ContentBlock::Text(text) => Some(text.text.trim()).filter(|text| !text.is_empty()),
        _ => None,
    })
}

/// Formats an embedded resource as text for inclusion in agent context.
pub fn format_embedded_resource(resource: &acp::EmbeddedResource) -> String {
    match &resource.resource {
        acp::EmbeddedResourceResource::TextResourceContents(text) => {
            format!("<file uri=\"{}\">\n{}\n</file>", text.uri, text.text)
        }
        acp::EmbeddedResourceResource::BlobResourceContents(blob) => {
            format!("[Binary resource: {}]", blob.uri)
        }
        _ => "[Unknown resource type]".to_string(),
    }
}

pub(crate) fn block_text(block: &acp::ContentBlock) -> Cow<'_, str> {
    match block {
        acp::ContentBlock::Text(text) => Cow::Borrowed(&text.text),
        acp::ContentBlock::Image(_) => Cow::Borrowed("[Image content]"),
        acp::ContentBlock::Audio(_) => Cow::Borrowed("[Audio content]"),
        acp::ContentBlock::ResourceLink(link) => Cow::Owned(format!("[Resource: {}]", link.uri)),
        acp::ContentBlock::Resource(resource) => Cow::Owned(format_embedded_resource(resource)),
        _ => Cow::Borrowed("[Unknown content]"),
    }
}
