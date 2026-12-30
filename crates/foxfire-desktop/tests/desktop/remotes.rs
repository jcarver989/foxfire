use crate::support::{Edges, TestError, choose, replying};
use clankerdiff_client::ConnectionState;
use foxfire_core::testing::TestWorkspace;
use foxfire_desktop::remotes::{InstanceState, RemoteSpec};
use foxfire_desktop::target::SessionTarget;
use foxfire_desktop::testing::{DesktopHarnessBuilder, launching_remote, static_remote};
use foxfire_desktop::threads::{Thread, ThreadStatus};
use foxfire_ui::backend::ConnectFailure;
use std::fs;
use std::path::{Path, PathBuf};

#[test]
fn the_cloud_section_lists_each_remote_below_the_local_projects_with_its_instances() {
    let mut harness = patchwave(0)
        .project("/alpha")
        .instance("patchwave", "microvm-a3f9", InstanceState::Running, Some("2026-01-07T13:00:00Z"))
        .instance("patchwave", "microvm-b71c", InstanceState::Suspended, None)
        .build();

    let mut top = |selector| harness.bounds(selector).unwrap_or_else(|| panic!("`{selector}` is painted")).top();
    assert!(top("section-local") < top("project-alpha"));
    assert!(top("project-alpha") < top("section-cloud"), "cloud is below local");
    assert!(top("section-cloud") < top("remote-patchwave"));
    assert!(top("remote-patchwave") < top("instance-row-microvm-a3f9"));
    assert!(top("instance-row-microvm-a3f9") < top("instance-row-microvm-b71c"));
    assert!(harness.shows("instance-row-microvm-a3f9-title", "a3f9"));
    assert!(harness.shows("instance-row-microvm-a3f9-subtitle", "1h 00m left"));
    assert!(harness.shows("instance-row-microvm-b71c-subtitle", "Suspended"));
    assert!(harness.bounds("instance-row-microvm-b71c-instance-suspended").is_some());
}

#[test]
fn the_cloud_section_is_hidden_without_remotes() {
    let mut harness = DesktopHarnessBuilder::default().project("/alpha").build();

    assert!(harness.bounds("section-local").is_some());
    assert!(harness.bounds("section-cloud").is_none());
}

#[test]
fn runtime_and_external_agent_remotes_are_listed() {
    let terminal_only =
        RemoteSpec { shell: Some(vec!["ssh".to_owned(), "box".to_owned()]), ..RemoteSpec::named("box") };
    let runtime = RemoteSpec { runtime: Some(vec!["endpoint".to_owned()]), ..RemoteSpec::named("runtime") };
    let mut harness = patchwave(0).remote(terminal_only).remote(runtime).build();

    assert!(harness.bounds("remote-runtime").is_some());

    assert!(harness.bounds("remote-patchwave").is_some());
    assert!(harness.bounds("remote-box").is_none(), "a remote with no agent has nothing to start a thread on");
}

#[test]
fn a_failed_runtime_command_never_falls_back_to_acp() {
    let remote = RemoteSpec { runtime: Some(Vec::new()), ..static_remote("devbox", "/devbox") };
    let mut harness = DesktopHarnessBuilder::default().remote(remote).build();
    harness.hover_and_click("remote-devbox-new-thread").expect("start a runtime thread");
    let thread = harness.selected_thread().expect("the new thread");
    harness.run_until(|_| thread.status() != ThreadStatus::Connecting);

    assert!(matches!(thread.error(), Some(ConnectFailure::Other(message)) if message.contains("`runtime` command")));
}

#[test]
fn an_instance_close_to_the_end_of_its_time_warns_how_little_it_has_left() {
    let mut harness = patchwave(0)
        .instance("patchwave", "microvm-a3f9", InstanceState::Running, Some("2026-01-07T12:05:00Z"))
        .build();

    assert!(harness.shows("instance-row-microvm-a3f9-subtitle", "5m left"));
}

#[test]
fn a_remotes_plus_launches_an_instance_and_lists_its_thread_under_the_remote() -> Result<(), TestError> {
    let mut harness = patchwave(1).project("/alpha").build();

    harness.hover_and_click("remote-patchwave-new-thread")?;
    let thread = harness.connected_thread();

    let fleet = harness.fleet();
    harness.run_until(|_| !fleet.instances("patchwave").is_empty());

    assert_eq!(instance_of(thread).as_deref(), Some("instance-0"));
    assert_eq!(harness.remotes().state_of("patchwave", "instance-0"), Some(InstanceState::Running));
    let remote = harness.bounds("remote-patchwave").expect("the remote is painted");
    let row = harness.bounds("thread-row-0").expect("the thread's row is painted");
    assert!(remote.top() < row.top(), "the thread is listed under its remote");
    assert!(harness.bounds("instance-row-instance-0").is_none(), "the thread stands in for its instance");
    assert!(harness.shows("thread-row-0-subtitle", "ce-0 · Running"));
    assert_eq!(harness.projects(), [PathBuf::from("/alpha")], "the remote's checkout is not added as a project");
    Ok(())
}

#[test]
fn a_remote_agent_cannot_review_a_local_checkout_at_the_same_path() -> Result<(), rouge::core::testing::TestError> {
    let repo = TestWorkspace::new().git_init().file("local.rs", "fn local() {}\n");
    let mut harness = DesktopHarnessBuilder::default()
        .script(repo.root(), replying("cloud-session", "hi"))
        .remote(static_remote("devbox", repo.root()))
        .build();

    harness.hover_and_click("remote-devbox-new-thread")?;
    let thread = harness.connected_thread();
    harness
        .run_until(|_| thread.review().is_some_and(|review| !matches!(review.connection, ConnectionState::Connecting)));

    let status = thread.review().and_then(|review| review.status());
    assert!(status.is_some_and(|status| status.contains("no review endpoint configured for this remote workspace")));
    Ok(())
}

#[test]
fn a_static_remote_starts_threads_on_its_one_instance_without_launching() -> Result<(), TestError> {
    let mut harness = DesktopHarnessBuilder::default()
        .script("/devbox", replying("cloud-session-0", "hi"))
        .remote(static_remote("devbox", "/devbox"))
        .build();
    assert!(harness.bounds("remote-devbox-empty").is_some(), "its one instance is not listed on its own");

    harness.hover_and_click("remote-devbox-new-thread")?;
    let thread = harness.connected_thread();

    assert_eq!(instance_of(thread).as_deref(), Some("devbox"));
    assert_eq!(harness.remotes().launches(), 0);
    assert!(harness.shows("thread-row-0-subtitle", "devbox"));
    assert!(harness.bounds("thread-row-0-stop-instance").is_none(), "a static remote cannot be stopped");
    Ok(())
}

#[test]
fn the_new_thread_shortcut_starts_a_local_thread_even_while_a_cloud_thread_is_selected() -> Result<(), TestError> {
    let mut harness = patchwave(1).agent("/alpha", replying("local-session", "hi")).build();
    harness.hover_and_click("remote-patchwave-new-thread")?;
    harness.connected_thread();

    harness.press("secondary-n");

    let thread = harness.connected_thread();
    assert!(matches!(thread.target(), SessionTarget::Agent(_)));
    assert_eq!(thread.target().cwd().map(Path::to_path_buf), Some("/alpha".into()));
    assert_eq!(harness.remotes().launches(), 1);
    Ok(())
}

#[test]
fn the_new_cloud_thread_shortcut_starts_a_thread_on_the_first_remote() {
    let mut harness = patchwave(1).remote(launching_remote("aether", "/aether")).build();

    harness.press("secondary-alt-n");

    let thread = harness.connected_thread();
    assert_eq!(thread.target().remote_name().map(str::to_owned).as_deref(), Some("patchwave"));
}

#[test]
fn clicking_an_instance_no_thread_is_on_opens_a_thread_on_it() -> Result<(), TestError> {
    let mut harness = patchwave(1).instance("patchwave", "microvm-a3f9", InstanceState::Running, None).build();

    harness.click("instance-row-microvm-a3f9")?;

    let thread = harness.connected_thread();
    assert_eq!(instance_of(thread).as_deref(), Some("microvm-a3f9"));
    assert_eq!(harness.remotes().launches(), 0, "nothing new is launched");
    assert!(harness.bounds("instance-row-microvm-a3f9").is_none());
    assert!(harness.bounds("thread-row-0").is_some());
    Ok(())
}

#[test]
fn a_cloud_thread_reconnects_to_the_instance_it_launched() -> Result<(), TestError> {
    let mut harness = patchwave(2).build();
    harness.hover_and_click("remote-patchwave-new-thread")?;
    let thread = harness.connected_thread();

    harness.connector().kill_agents("/patchwave");
    harness.run_until(|_| thread.status().has_problem());
    harness.click("thread-row-0-reconnect")?;
    harness.run_until(|_| thread.status() == ThreadStatus::Idle);

    assert_eq!(instance_of(thread).as_deref(), Some("instance-0"));
    assert_eq!(harness.remotes().launches(), 1);
    Ok(())
}

#[test]
fn stopping_a_cloud_threads_instance_ends_the_thread_and_the_instance() -> Result<(), TestError> {
    let mut harness = patchwave(1).build();
    harness.hover_and_click("remote-patchwave-new-thread")?;
    harness.connected_thread();

    harness.hover_and_click("thread-row-0-stop-instance")?;
    harness.run_until(|harness| harness.remotes().state_of("patchwave", "instance-0") == Some(InstanceState::Ended));

    assert_eq!(harness.threads().threads(), Vec::<Thread>::new());
    assert!(harness.bounds("thread-row-0").is_none());
    assert!(harness.bounds("instance-row-instance-0").is_none(), "the stopped instance is not listed");
    assert!(harness.bounds("remote-patchwave-empty").is_some());
    Ok(())
}

#[test]
fn an_instance_is_suspended_and_resumed_from_its_rows_menu() -> Result<(), TestError> {
    let mut harness = patchwave(0).instance("patchwave", "microvm-a3f9", InstanceState::Running, None).build();

    choose(&mut harness, "instance-row-microvm-a3f9", "menu-item-Suspend")?;
    harness
        .run_until(|harness| harness.remotes().state_of("patchwave", "microvm-a3f9") == Some(InstanceState::Suspended));
    let fleet = harness.fleet();
    harness.run_until(|_| fleet.instances("patchwave")[0].state == InstanceState::Suspended);
    assert!(harness.shows("instance-row-microvm-a3f9-subtitle", "Suspended"));

    choose(&mut harness, "instance-row-microvm-a3f9", "menu-item-Resume")?;
    harness.run_until(|_| fleet.instances("patchwave")[0].state == InstanceState::Running);

    assert_eq!(harness.remotes().state_of("patchwave", "microvm-a3f9"), Some(InstanceState::Running));
    Ok(())
}

#[test]
fn a_remote_whose_instances_cannot_be_listed_says_why() {
    let mut harness = DesktopHarnessBuilder::default()
        .remote(launching_remote("broken", "/broken"))
        .failing("broken", "AWS credential setup failed")
        .build();

    assert!(harness.bounds("remote-broken-problem").is_some());
    let fleet = harness.fleet();
    assert_eq!(
        fleet.with_inventory(|inventory| inventory.problem("broken").map(str::to_owned)).as_deref(),
        Some("AWS credential setup failed")
    );
}

#[test]
fn a_remotes_file_that_cannot_be_read_says_why_and_keeps_the_remotes() -> Result<(), TestError> {
    let mut harness = patchwave(0).build();

    fs::write(harness.settings_file(), "{ not json")?;
    harness.deactivate();
    harness.activate();

    assert!(harness.bounds("cloud-problem").is_some());
    assert!(harness.bounds("remote-patchwave").is_some(), "the remotes stay as they were");
    Ok(())
}

fn patchwave(agents: usize) -> DesktopHarnessBuilder {
    let builder = DesktopHarnessBuilder::default().remote(launching_remote("patchwave", "/patchwave"));
    (0..agents)
        .fold(builder, |builder, index| builder.script("/patchwave", replying(&format!("cloud-session-{index}"), "hi")))
}

fn instance_of(thread: Thread) -> Option<String> {
    thread.target().instance().map(str::to_owned)
}
