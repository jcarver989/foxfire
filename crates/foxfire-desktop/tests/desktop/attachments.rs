use crate::support::{TestError, texts};
use agent_client_protocol::v2::schema as acp;
use foxfire_acp::testing::{FakeAgent, FakeAgentRequests};
use foxfire_desktop::testing::{DesktopHarness, DesktopHarnessBuilder, static_remote};
use foxfire_desktop::threads::Thread;
use rouge::core::testing::TestError as UiError;
use std::fs;
use std::io;
use std::path::PathBuf;
use tempfile::TempDir;

#[test]
fn a_pasted_screenshot_is_attached_and_sent_with_the_prompt() -> Result<(), TestError> {
    let (mut harness, _, mut requests, _workspace) = seeing()?;

    harness.platform().copy_image(PNG);
    harness.press("secondary-v");
    assert!(harness.bounds("composer-attachment-0").is_some());
    assert!(harness.shows("composer-text", ""));
    harness.press("enter");

    let prompt = harness.next(requests.received::<acp::PromptRequest>()).prompt;
    assert!(prompt.iter().any(|block| matches!(block, acp::ContentBlock::Image(_))), "{prompt:?}");
    assert!(harness.bounds("composer-attachment-0").is_none(), "sending clears the attachments");
    Ok(())
}

#[test]
fn copied_files_attach_their_media_and_mention_the_rest() -> Result<(), TestError> {
    let (mut harness, _, _, workspace) = seeing()?;
    let photo = write(&workspace, "photo.png", PNG)?;
    let notes = write(&workspace, "notes.md", b"# notes")?;

    harness.platform().copy_files(vec![photo, notes]);
    harness.press("secondary-v");

    assert!(harness.shows("composer-text", "@notes.md "));
    assert!(harness.bounds("composer-attachment-0-thumbnail").is_some(), "the photo is attached");
    assert!(harness.bounds("composer-attachment-1").is_none(), "the notes are only mentioned");
    Ok(())
}

#[test]
fn copied_text_still_pastes_as_text() -> Result<(), TestError> {
    let (mut harness, _, _, _workspace) = seeing()?;

    harness.platform().copy_text("/tmp/report.pdf");
    harness.press("secondary-v");

    assert!(harness.shows("composer-text", "/tmp/report.pdf"));
    assert!(harness.bounds("composer-attachment-0").is_none());
    Ok(())
}

#[test]
fn files_dropped_on_the_thread_are_attached() -> Result<(), TestError> {
    let (mut harness, _, _, workspace) = seeing()?;
    let photo = write(&workspace, "photo.png", PNG)?;
    let clip = write(&workspace, "clip.wav", b"RIFF")?;

    harness.drop_files("transcript", vec![photo, clip])?;

    assert!(harness.bounds("composer-attachment-0").is_some());
    assert!(harness.bounds("composer-attachment-1").is_some());
    assert!(harness.bounds("composer-attachment-0-thumbnail").is_some(), "an image previews itself");
    assert!(harness.bounds("composer-attachment-1-thumbnail").is_none(), "a sound has no preview");
    Ok(())
}

#[test]
fn files_dropped_on_the_changes_are_not_attached() -> Result<(), TestError> {
    let (mut harness, _, _, workspace) = seeing()?;
    let photo = write(&workspace, "photo.png", PNG)?;
    harness.press("secondary-2");

    harness.drop_files("view-switch", vec![photo])?;
    harness.click("tab-chat")?;

    assert!(harness.bounds("composer-attachment-0").is_none());
    Ok(())
}

#[test]
fn a_dropped_folder_is_named_for_a_local_agent_to_open() -> Result<(), TestError> {
    let (mut harness, _, _, workspace) = seeing()?;
    let folder = workspace.path().join("assets");
    fs::create_dir_all(&folder)?;

    drop_files(&mut harness, vec![folder.clone()])?;

    assert!(harness.shows("composer-text", &format!("{} ", folder.display())));
    Ok(())
}

#[test]
fn the_paperclip_attaches_the_chosen_files() -> Result<(), TestError> {
    let (mut harness, _, _, workspace) = seeing()?;
    let photo = write(&workspace, "photo.png", PNG)?;

    harness.click("attach-files")?;
    let prompt = harness.platform().answer_path_prompt(Some(vec![photo])).expect("the paperclip asks for files");

    assert!(!prompt.directories && prompt.multiple, "{prompt:?}");
    harness.run_until_painted("composer-attachment-0");
    Ok(())
}

#[test]
fn an_attachment_comes_off_with_its_remove_button_or_backspace() -> Result<(), TestError> {
    let (mut harness, _, _, workspace) = seeing()?;
    let paths = vec![write(&workspace, "one.png", PNG)?, write(&workspace, "two.png", PNG)?];
    drop_files(&mut harness, paths)?;

    harness.click("composer-attachment-0-remove")?;
    assert!(harness.bounds("composer-attachment-1").is_none());
    harness.press("backspace");

    assert!(harness.bounds("composer-attachment-0").is_none());
    Ok(())
}

#[test]
fn a_sent_prompt_shows_its_attachments_and_its_image_opens_full_size() -> Result<(), TestError> {
    let workspace = TempDir::new()?;
    let agent = image_capable().prompt_reply("Nice.");
    let (mut harness, thread) = DesktopHarnessBuilder::default().agent(workspace.path(), agent).start(workspace.path());
    let photo = write(&workspace, "photo.png", PNG)?;
    let notes = write(&workspace, "notes.md", b"# notes")?;

    drop_files(&mut harness, vec![photo, notes])?;
    harness.type_text("compare");
    harness.press("enter");
    harness.run_until(|_| texts(thread).iter().any(|text| text == "Nice."));

    assert!(harness.bounds("message-attachment-0-1").is_some(), "the mentioned file is shown with the prompt");
    assert!(harness.bounds("message-attachment-0-2").is_some(), "so is the image");
    harness.click("message-attachment-0-2")?;
    assert!(harness.bounds("image-preview").is_some(), "clicking the image opens it full size");
    harness.click("image-preview")?;
    assert!(harness.bounds("image-preview").is_none(), "clicking again closes it");
    Ok(())
}

#[test]
fn an_image_the_agent_cannot_take_comes_back_to_the_composer() -> Result<(), TestError> {
    let workspace = TempDir::new()?;
    let agent = FakeAgent::new("alpha-session");
    let (mut harness, thread) = DesktopHarnessBuilder::default().agent(workspace.path(), agent).start(workspace.path());
    drop_files(&mut harness, vec![write(&workspace, "photo.png", PNG)?])?;

    harness.type_text("what is this?");
    harness.press("enter");
    harness.run_until(|_| texts(thread).iter().any(|text| text.ends_with("does not support image input.")));

    assert!(harness.shows("composer-text", "what is this?"));
    assert!(harness.bounds("composer-attachment-0").is_some());
    Ok(())
}

#[test]
fn a_dropped_folder_is_refused_for_a_remote_agent() -> Result<(), TestError> {
    let workspace = TempDir::new()?;
    let mut harness = DesktopHarnessBuilder::default()
        .script("/devbox", FakeAgent::new("vm-session"))
        .remote(static_remote("devbox", "/devbox"))
        .build();
    harness.hover_and_click("remote-devbox-new-thread")?;
    let thread = harness.connected_thread();
    let folder = workspace.path().join("assets");
    fs::create_dir_all(&folder)?;

    drop_files(&mut harness, vec![folder])?;

    assert!(harness.shows("composer-text", ""));
    assert!(noticed(thread, "Can't attach folders or binary files to a remote agent: assets"));
    Ok(())
}

const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

fn seeing() -> io::Result<(DesktopHarness, Thread, FakeAgentRequests, TempDir)> {
    let workspace = TempDir::new()?;
    let (agent, requests) = image_capable().capture();
    let (harness, thread) = DesktopHarnessBuilder::default().agent(workspace.path(), agent).start(workspace.path());
    Ok((harness, thread, requests, workspace))
}

fn image_capable() -> FakeAgent {
    let images = acp::PromptCapabilities::new().image(acp::PromptImageCapabilities::new());
    FakeAgent::new("alpha-session")
        .capabilities(acp::AgentCapabilities::new().session(acp::SessionCapabilities::new().prompt(images)))
}

fn write(workspace: &TempDir, name: &str, contents: &[u8]) -> io::Result<PathBuf> {
    let path = workspace.path().join(name);
    fs::write(&path, contents)?;
    Ok(path)
}

fn drop_files(harness: &mut DesktopHarness, paths: Vec<PathBuf>) -> Result<(), UiError> {
    harness.drop_files("composer", paths)
}

fn noticed(thread: Thread, notice: &str) -> bool {
    texts(thread).iter().any(|text| text.ends_with(notice))
}
