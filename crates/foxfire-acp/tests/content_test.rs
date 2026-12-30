use agent_client_protocol::v2::schema::{
    BlobResourceContents, ContentBlock, EmbeddedResource, EmbeddedResourceResource, ResourceLink, TextResourceContents,
};
use foxfire_acp::content::map_content_blocks_to_text;

#[test]
fn blocks_become_lines_that_name_and_quote_their_resources() {
    let file = EmbeddedResourceResource::TextResourceContents(
        TextResourceContents::new("pub fn hello() {}", "file://src/lib.rs").mime_type("text/x-rust"),
    );
    let image =
        EmbeddedResourceResource::BlobResourceContents(BlobResourceContents::new("base64data", "file://image.png"));
    let cases = [
        (vec![], ""),
        (vec![ContentBlock::from("Hello"), ContentBlock::from("World")], "Hello\nWorld"),
        (
            vec![ContentBlock::from("Check this file:"), ContentBlock::Resource(EmbeddedResource::new(file))],
            "Check this file:\n<file uri=\"file://src/lib.rs\">\npub fn hello() {}\n</file>",
        ),
        (vec![ContentBlock::Resource(EmbeddedResource::new(image))], "[Binary resource: file://image.png]"),
        (
            vec![ContentBlock::ResourceLink(ResourceLink::new("readme.md", "file://readme.md"))],
            "[Resource: file://readme.md]",
        ),
    ];
    for (blocks, expected) in cases {
        assert_eq!(map_content_blocks_to_text(&blocks), expected);
    }
}
