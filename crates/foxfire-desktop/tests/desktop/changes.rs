use crate::support::{
    Edges, TestError, choose, define_agent, files_mode, replying, serve_diff, serve_websocket, texts, write_agents_file,
};
use clankerdiff_client::ConnectionState;
use clankerdiff_core::{DiffScope, FileStatus, FilesMode, StageState};
use foxfire_core::testing::FakeGit;
use foxfire_core::testing::TestWorkspace;
use foxfire_desktop::target::ProcessTransport;
use foxfire_desktop::testing::{DesktopHarness, DesktopHarnessBuilder};
use foxfire_desktop::threads::{Thread, ThreadStatus};
use serde_json::json;
use std::io;
use tokio::runtime::Runtime;

#[test]
fn a_local_review_reaches_the_embedded_agent_once_without_a_diff_endpoint() -> Result<(), TestError> {
    let repo = TestWorkspace::new().git_init().file("src/main.rs", "fn main() {}\n");
    let (mut harness, thread) =
        DesktopHarnessBuilder::default().agent(repo.root(), replying("local", "reply")).start(repo.root());
    wait_for_changes(&mut harness, thread, 1);
    harness.click("tab-files")?;
    comment(&mut harness, "rename this");
    harness.click("review-submit")?;
    assert_review_sent(&mut harness, thread, "rename this");
    assert_eq!(texts(thread).iter().filter(|text| text.contains("rename this")).count(), 1);
    Ok(())
}

#[test]
fn a_websocket_agent_reviews_the_local_repository() -> Result<(), io::Error> {
    let repo = TestWorkspace::new().git_init().file("changed.rs", "fn changed() {}\n");
    let runtime = Runtime::new()?;
    let server = runtime.block_on(serve_websocket(replying("local", "reply")))?;
    let agent = define_agent(repo.root(), "agent", &json!({ "type": "websocket", "url": server.url }))?;
    let mut harness = DesktopHarnessBuilder::default().transport(ProcessTransport).build();
    let thread = harness.threads().new_thread(agent);

    harness.wait_for(|_| {
        if matches!(thread.status(), ThreadStatus::Errored | ThreadStatus::Disconnected) {
            return Some(Err(io::Error::other("WebSocket agent disconnected before review")));
        }
        let review = thread.review()?;
        if let ConnectionState::Failed(error) = &review.connection {
            return Some(Err(io::Error::other(error.to_string())));
        }
        review.snapshot.as_ref().map(|_| Ok(()))
    })
}

#[test]
fn the_files_tab_counts_the_files_the_agent_reports_as_they_change() -> Result<(), TestError> {
    let (mut harness, thread, git) = with_changes(&["src/main.rs", "README.md"]);
    assert!(harness.shows("tab-files-detail", "2"));
    harness.click("tab-files")?;

    git.add_file("src/lib.rs", "pub fn lib() {}\n");

    wait_for_changes(&mut harness, thread, 3);
    assert!(harness.shows("tab-files-detail", "3"), "no refresh is needed");
    Ok(())
}

#[test]
fn the_view_switch_in_the_header_swaps_the_chat_for_the_diff_without_moving() -> Result<(), TestError> {
    let (mut harness, _, _) = with_changes(&["src/main.rs"]);
    assert!(harness.bounds("tab-chat-icon").is_some());
    assert!(harness.bounds("tab-files-icon").is_some());
    let switch = harness.bounds("view-switch").expect("a switch while there are changes to see");
    let header = harness.bounds("thread-header").expect("a header");
    assert!(switch.top() >= header.top() && switch.bottom() <= header.bottom(), "the switch sits in the header");

    harness.click("tab-files")?;
    assert!(harness.bounds("changes-viewer").is_some(), "the diff is painted");
    assert_eq!(harness.bounds("view-switch"), Some(switch), "the switch has not moved");
    for chat in ["transcript", "composer", "session-options", "status"] {
        assert!(harness.bounds(chat).is_none(), "`{chat}` belongs to the chat");
    }

    harness.click("tab-chat")?;
    assert!(harness.bounds("transcript").is_some(), "the chat is back");
    assert!(harness.bounds("changes-viewer").is_none(), "the diff is hidden");
    Ok(())
}

#[test]
fn shortcuts_switch_between_chat_and_files_and_escape_returns_to_the_chat() {
    let (mut harness, _, _) = with_changes(&["src/main.rs"]);

    harness.press("secondary-2");
    assert!(harness.bounds("changes-viewer").is_some());
    harness.press("secondary-1");
    assert!(harness.bounds("transcript").is_some());

    harness.press("secondary-2 escape");
    assert!(harness.bounds("transcript").is_some());
}

#[test]
fn changes_not_yet_seen_are_marked_until_the_files_tab_opens() -> Result<(), TestError> {
    let (mut harness, _, _) = with_changes(&["src/main.rs"]);
    assert!(harness.bounds("changes-unseen").is_some(), "new changes are marked");

    harness.click("tab-files")?;
    harness.click("tab-chat")?;

    assert!(harness.bounds("changes-unseen").is_none(), "seen changes are no longer marked");
    Ok(())
}

#[test]
fn a_clean_working_tree_is_browsed_and_its_diff_shows_no_changes_in_whichever_scope() -> Result<(), TestError> {
    let (mut harness, thread, _) = with_changes(&[]);
    assert!(harness.bounds("view-switch").is_some(), "the switch keeps its place");
    assert!(harness.bounds("changes-unseen").is_none(), "there is nothing new to see");

    harness.press("secondary-2");
    assert!(!harness.shows("tab-files-detail", "0"), "a clean working tree counts nothing");
    assert_eq!(files_mode(&harness, thread), Some(FilesMode::Browse), "with nothing to review, the files are browsed");
    harness.click("files-mode-diff")?;
    assert!(viewer_says(&mut harness, "No changes"));

    harness.click("scope-Staged")?;
    harness.run_until(|_| scope(thread) == Some(DiffScope::Staged));
    Ok(())
}

#[test]
fn the_review_pill_floats_over_the_diff_counting_its_comments_and_submits_them() -> Result<(), TestError> {
    let (mut harness, thread, _) = with_changes(&["src/main.rs"]);
    harness.click("tab-files")?;
    assert!(harness.bounds("review-submit").is_none(), "there is nothing to submit yet");

    comment(&mut harness, "rename this");
    assert!(harness.shows("review-comments", "1 comment"));
    let pill = harness.bounds("review-pill").expect("a pill once there is a comment");
    let viewer = harness.bounds("changes-viewer").expect("the diff");
    assert!(pill.top() >= viewer.top() && pill.bottom() <= viewer.bottom(), "the pill floats over the diff");
    assert!(harness.bounds("submit-review").is_none(), "the diff has no review bar of its own");
    assert!(harness.bounds("cancel-review").is_none());
    harness.click("review-submit")?;

    assert_review_sent(&mut harness, thread, "rename this");
    Ok(())
}

#[test]
fn submitting_a_review_sends_its_comments_as_a_prompt_and_returns_to_the_chat() -> Result<(), TestError> {
    let (mut harness, thread, _) = with_changes(&["src/main.rs"]);
    harness.click("tab-files")?;

    comment(&mut harness, "rename this");
    harness.press("s");

    assert_review_sent(&mut harness, thread, "rename this");
    Ok(())
}

#[test]
fn copying_the_review_puts_it_on_the_clipboard_and_confirms_it_with_a_toast() -> Result<(), TestError> {
    let (mut harness, _, _) = with_changes(&["src/main.rs"]);
    harness.click("tab-files")?;

    comment(&mut harness, "rename this");
    harness.press("y");
    assert!(harness.platform().copied_text().is_some_and(|text| text.contains("rename this")));
    assert!(harness.bounds("toast-0").is_some());

    harness.platform().copy_text("something else");
    harness.click("review-copy")?;
    assert!(harness.platform().copied_text().is_some_and(|text| text.contains("rename this")));
    assert!(harness.bounds("toast-1").is_some(), "each copy is confirmed");
    Ok(())
}

#[test]
fn staging_everything_from_the_command_list_stages_the_repository() -> Result<(), TestError> {
    let (mut harness, _, git) = with_changes(&["src/main.rs", "README.md"]);
    harness.click("tab-files")?;

    harness.press("tab shift-/");
    harness.type_text("stage all");
    harness.press("enter");

    harness.run_until(|_| git.status("src/main.rs") == Some((FileStatus::Added, StageState::Staged)));
    assert_eq!(git.status("README.md"), Some((FileStatus::Added, StageState::Staged)));
    Ok(())
}

#[test]
fn the_changes_at_an_agents_diff_endpoint_are_shown_in_place_of_those_it_serves() -> Result<(), TestError> {
    let served = TestWorkspace::new().git_init().file("a.rs", "fn a() {}\n").file("b.rs", "fn b() {}\n");
    let diff = serve_diff(served.root())?;
    let project = tempfile::tempdir()?;
    write_agents_file(
        project.path(),
        &json!({ "agents": { "aether": { "type": "stdio", "command": "aether", "diff": { "url": diff.url } } } }),
    )?;
    let (mut harness, thread) = DesktopHarnessBuilder::default()
        .without_cli_agent()
        .agent(project.path(), replying("aether-session", "reply"))
        .git(project.path(), repository(&["src/main.rs"]))
        .start(project.path());

    wait_for_changes(&mut harness, thread, 2);
    Ok(())
}

#[test]
fn a_diff_endpoint_that_cannot_be_resolved_shows_why_in_place_of_the_changes() -> Result<(), TestError> {
    let project = tempfile::tempdir()?;
    let diff = json!({ "url": "ws://${FOXFIRE_DESKTOP_TEST_UNSET_HOST}/ws" });
    write_agents_file(
        project.path(),
        &json!({ "agents": { "aether": { "type": "stdio", "command": "aether", "diff": diff } } }),
    )?;
    let (mut harness, thread) = DesktopHarnessBuilder::default()
        .without_cli_agent()
        .agent(project.path(), replying("aether-session", "reply"))
        .git(project.path(), FakeGit::new(project.path()))
        .start(project.path());
    harness.run_until(|_| thread.review().is_some());

    harness.press("secondary-2");

    let status = thread.review().and_then(|review| review.status());
    assert!(status.is_some_and(|status| status.contains("FOXFIRE_DESKTOP_TEST_UNSET_HOST")));
    assert!(viewer_says(&mut harness, "Could not load changes"));
    Ok(())
}

#[test]
fn a_diff_endpoint_still_resolving_holds_up_the_changes_but_not_the_chat() -> Result<(), TestError> {
    let project = tempfile::tempdir()?;
    let diff = json!({ "endpoint": { "command": "./diff-endpoint.sh" } });
    write_agents_file(
        project.path(),
        &json!({ "agents": { "aether": { "type": "stdio", "command": "aether", "diff": diff } } }),
    )?;
    let (mut harness, thread) = DesktopHarnessBuilder::default()
        .without_cli_agent()
        .agent(project.path(), replying("aether-session", "hello"))
        .git(project.path(), FakeGit::new(project.path()))
        .start(project.path());

    harness.send(thread, "hi");

    assert_eq!(texts(thread), ["hi", "hello"]);
    assert!(thread.review().is_none(), "the changes are still loading");
    Ok(())
}

#[test]
fn a_stopped_thread_has_no_changes_to_show() -> Result<(), TestError> {
    let (mut harness, thread, _) = with_changes(&["src/main.rs"]);

    choose(&mut harness, "thread-row-0", "menu-item-Stop thread")?;

    assert_eq!(thread.changed_files(), None);
    Ok(())
}

fn with_changes(paths: &[&str]) -> (DesktopHarness, Thread, FakeGit) {
    let git = repository(paths);
    let (mut harness, thread) = DesktopHarnessBuilder::default()
        .agent("/alpha", replying("alpha-session", "reply"))
        .git("/alpha", git.clone())
        .start("/alpha");
    wait_for_changes(&mut harness, thread, paths.len());
    (harness, thread, git)
}

fn repository(paths: &[&str]) -> FakeGit {
    paths.iter().fold(FakeGit::new("/alpha"), |git, path| git.with_untracked(*path, "fn main() {}\n"))
}

fn comment(harness: &mut DesktopHarness, text: &str) {
    harness.press("c");
    harness.type_text(text);
    harness.press("secondary-enter");
}

fn assert_review_sent(harness: &mut DesktopHarness, thread: Thread, comment: &str) {
    harness.run_until(|_| texts(thread).iter().any(|text| text == "reply"));
    let prompt = texts(thread).into_iter().find(|text| text.contains("src/main.rs"));
    assert!(prompt.is_some_and(|prompt| prompt.contains(comment)), "the review names the file and the comment");
    assert!(harness.bounds("transcript").is_some(), "the chat is back");
}

fn wait_for_changes(harness: &mut DesktopHarness, thread: Thread, files: usize) {
    harness.run_until(|_| thread.changed_files() == Some(files));
}

fn viewer_says(harness: &mut DesktopHarness, text: &str) -> bool {
    harness.text("changes-viewer").is_some_and(|shown| shown.contains(text))
}

fn scope(thread: Thread) -> Option<DiffScope> {
    thread.review()?.snapshot.as_ref().and_then(|snapshot| snapshot.target.scope())
}
