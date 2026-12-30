use foxfire_blocks::agent::{Agent, AgentConfig};
use foxfire_blocks::artifact::Artifact;
use foxfire_blocks::diff::DiffTarget;
use foxfire_blocks::file_tree::{FileTree, file_tree_api};
use foxfire_blocks::files::{FileSelected, InvalidPath, RepoPath};
use foxfire_blocks::review::Review;
use foxfire_runtime::Block;
use serde_json::json;

#[test]
fn local_and_wire_paths_share_validation() -> Result<(), serde_json::Error> {
    for invalid in
        ["", ".", "..", "/etc", "src/", "a//b", "a/./b", "a/../b", "C:foo", "a/C:/b", "\\root", "a\\..\\b", "a\0b"]
    {
        assert_eq!(RepoPath::parse(invalid), Err(InvalidPath));
        assert!(serde_json::from_value::<file_tree_api::Select>(json!({"path": invalid})).is_err());
    }
    let event: FileSelected = serde_json::from_value(json!({"path":"src/é.rs", "line":1}))?;
    assert_eq!(event.path.as_str(), "src/é.rs");
    assert_eq!(serde_json::to_value(event)?, json!({"path":"src/é.rs", "line":1}));
    assert!(serde_json::from_value::<FileSelected>(json!({"path":"src/é.rs", "line":0})).is_err());
    assert!(serde_json::from_value::<DiffTarget>(json!({"path":"a", "side":"new", "line":0})).is_err());
    Ok(())
}

#[test]
fn catalog_is_portable() {
    assert_eq!(Artifact::descriptor().name, "foxfire.artifact");
    assert_eq!(Artifact::descriptor().version, 2);
    assert_eq!(Review::descriptor().events[0].name, "foxfire.review.review_submitted");
    let agent = Agent::descriptor();
    assert_eq!(agent.name, "foxfire.agent");
    assert_eq!(agent.version, 7);
    let events: Vec<_> = agent.events.iter().map(|event| event.name.as_str()).collect();
    assert_eq!(events, ["foxfire.agent.prompt_settled", "foxfire.agent.transcript_delta"]);
    assert!(serde_json::from_value::<AgentConfig>(json!({"command":["agent"]})).is_err());
    let descriptor = FileTree::descriptor();
    assert_eq!(descriptor.name, "foxfire.file_tree");
    assert_eq!(descriptor.version, 1);
    assert_eq!(descriptor.events[0].name, "foxfire.files.file_selected");
    for name in ["list", "select", "refresh", "read"] {
        assert!(descriptor.methods.iter().any(|method| method.name == name && !method.description.is_empty()));
    }
}

#[cfg(feature = "client")]
#[test]
fn portable_handles_implement_generated_client_traits() {
    use foxfire_blocks::diff::Diff;
    use foxfire_blocks::prelude::{AgentExt, DiffExt, FileTreeExt, WorkspaceExt};
    use foxfire_blocks::workspace::Workspace;
    use foxfire_runtime::BlockHandle;
    fn check<T: FileTreeExt, U: DiffExt, V: WorkspaceExt, W: AgentExt>() {}
    check::<BlockHandle<FileTree>, BlockHandle<Diff>, BlockHandle<Workspace>, BlockHandle<Agent>>();
}
