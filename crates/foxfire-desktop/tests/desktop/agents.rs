use crate::support::{TestError, replying, write_agents_file};
use foxfire_acp::websocket::Endpoint;
use foxfire_core::fs::JsonFileError;
use foxfire_core::settings::SettingsFile;
use foxfire_desktop::agents::{
    AgentCatalog, AgentProfile, AgentTransport, Agents, CommandLine, EndpointSource, KNOWN_AGENTS, KnownAgent,
    project_agents_file,
};
use foxfire_desktop::testing::{DesktopHarness, DesktopHarnessBuilder};
use foxfire_desktop::threads::Thread;
use serde_json::json;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

#[test]
fn a_project_offers_the_agents_its_file_defines_in_name_order() -> Result<(), TestError> {
    let project = tempfile::tempdir()?;
    write_agents_file(
        project.path(),
        &json!({ "agents": {
            "zed": { "type": "stdio", "command": "zed-agent" },
            "claude": { "type": "stdio", "command": "npx", "args": ["-y", "@zed-industries/claude-code-acp"] },
        }}),
    )?;

    let catalog = agents(None).catalog(project.path());

    assert_eq!(names(&catalog), ["claude", "zed"]);
    assert_eq!(catalog.default_agent(), catalog.get("claude"));
    assert_eq!(configured(&catalog, "claude")?.workspace, project.path());
    Ok(())
}

#[test]
fn a_project_without_agents_has_no_default() -> Result<(), TestError> {
    let project = tempfile::tempdir()?;

    let catalog = agents(None).catalog(project.path());

    assert_eq!(names(&catalog), Vec::<String>::new());
    assert_eq!(catalog.default_agent(), None);
    Ok(())
}

#[test]
fn the_agent_passed_on_the_command_line_comes_first_named_after_its_program() -> Result<(), TestError> {
    let project = tempfile::tempdir()?;
    write_agents_file(
        project.path(),
        &json!({ "agents": {
            "claude": { "type": "stdio", "command": "claude-code-acp" },
            "gemini": { "type": "stdio", "command": "gemini-from-file" },
        }}),
    )?;
    let line = CommandLine::new("/opt/bin/gemini").args(["--experimental-acp"]);

    let catalog = Agents::new(Some(line.clone()), None).catalog(project.path());

    assert_eq!(names(&catalog), ["gemini", "claude"]);
    assert_eq!(
        catalog.default_agent().ok_or(TestError::Missing("default agent"))?.config.transport,
        AgentTransport::Stdio(line)
    );
    Ok(())
}

#[test]
fn a_project_agent_replaces_the_users_of_the_same_name() -> Result<(), TestError> {
    let (home, project) = (tempfile::tempdir()?, tempfile::tempdir()?);
    let user_file = home.path().join("settings.json");
    fs::write(
        &user_file,
        json!({ "agents": {
            "aether": { "type": "stdio", "command": "aether-dev", "args": ["acp"] },
            "claude": { "type": "stdio", "command": "user-claude" },
        }})
        .to_string(),
    )?;
    write_agents_file(
        project.path(),
        &json!({ "agents": { "claude": { "type": "stdio", "command": "project-claude" } } }),
    )?;

    let catalog = agents(Some(user_file)).catalog(project.path());

    assert_eq!(names(&catalog), ["aether", "claude"]);
    assert_eq!(
        configured(&catalog, "aether")?.config.transport,
        AgentTransport::Stdio(CommandLine::new("aether-dev").args(["acp"]))
    );
    assert_eq!(
        configured(&catalog, "claude")?.config.transport,
        AgentTransport::Stdio(CommandLine::new("project-claude"))
    );
    Ok(())
}

#[test]
fn adding_an_agent_writes_it_to_the_users_file_beside_what_it_already_holds() -> Result<(), TestError> {
    let (home, project) = (tempfile::tempdir()?, tempfile::tempdir()?);
    let user_file = home.path().join("settings.json");
    fs::write(&user_file, json!({ "agents": { "zed": { "type": "stdio", "command": "zed" } }, "x": 1 }).to_string())?;
    let mut agents = agents(Some(user_file.clone()));
    let gemini = known("gemini")?;

    agents.add(gemini)?;

    assert_eq!(names(&agents.catalog(project.path())), ["gemini", "zed"]);
    assert_eq!(
        read_json(&user_file)?,
        json!({
            "agents": {
                "gemini": { "type": "stdio", "command": "gemini", "args": ["--experimental-acp"] },
                "zed": { "type": "stdio", "command": "zed" },
            },
            "x": 1,
        })
    );
    Ok(())
}

#[test]
fn adding_an_agent_the_user_already_defines_keeps_their_definition() -> Result<(), TestError> {
    let (home, project) = (tempfile::tempdir()?, tempfile::tempdir()?);
    let user_file = home.path().join("settings.json");
    fs::write(&user_file, json!({ "agents": { "gemini": { "type": "stdio", "command": "my-gemini" } } }).to_string())?;
    let mut agents = agents(Some(user_file));

    agents.add(known("gemini")?)?;

    assert_eq!(
        configured(&agents.catalog(project.path()), "gemini")?.config.transport,
        AgentTransport::Stdio(CommandLine::new("my-gemini"))
    );
    Ok(())
}

#[test]
fn an_agent_is_not_written_over_a_users_file_that_cannot_be_read() -> Result<(), TestError> {
    let home = tempfile::tempdir()?;
    let user_file = home.path().join("settings.json");
    fs::write(&user_file, "{ not json")?;

    assert!(agents(Some(user_file.clone())).add(known("gemini")?).is_err());
    assert_eq!(fs::read_to_string(&user_file)?, "{ not json");
    Ok(())
}

#[test]
fn an_agent_of_either_type_may_say_where_its_working_tree_is_diffed() -> Result<(), TestError> {
    let project = tempfile::tempdir()?;
    write_agents_file(
        project.path(),
        &json!({ "agents": {
            "claude": { "type": "stdio", "command": "claude-code-acp" },
            "claude (ssh)": {
                "type": "stdio",
                "command": "ssh",
                "diff": { "url": "ws://localhost:7331/ws", "headers": { "Authorization": "Bearer ${TOKEN}" } },
            },
            "codex (VM)": {
                "type": "websocket",
                "url": "wss://vm:8765",
                "diff": { "endpoint": { "command": "./diff-endpoint.sh", "args": ["vm"] } },
            },
        }}),
    )?;

    let catalog = agents(None).catalog(project.path());

    assert!(catalog.problems().is_empty());
    assert_eq!(configured(&catalog, "claude")?.config.diff, None);
    assert_eq!(
        configured(&catalog, "claude (ssh)")?.config.diff,
        Some(EndpointSource::Fixed(Endpoint {
            headers: vec![("Authorization".to_owned(), "Bearer ${TOKEN}".to_owned())],
            ..Endpoint::new("ws://localhost:7331/ws")
        }))
    );
    assert_eq!(
        configured(&catalog, "codex (VM)")?.config.diff,
        Some(EndpointSource::Command(CommandLine::new("./diff-endpoint.sh").args(["vm"])))
    );
    Ok(())
}

#[test]
fn a_file_that_cannot_be_read_is_reported_and_its_agents_left_out() -> Result<(), TestError> {
    let project = tempfile::tempdir()?;
    let file = project_agents_file(project.path());
    write_agents_file(project.path(), &json!({}))?;
    fs::write(&file, "{ not json")?;

    let catalog = agents(None).catalog(project.path());

    assert_eq!(names(&catalog), Vec::<String>::new());
    assert_eq!(catalog.problems().iter().map(JsonFileError::path).collect::<Vec<_>>(), [file.as_path()]);
    Ok(())
}

#[test]
fn an_agent_whose_fields_do_not_go_together_is_reported() -> Result<(), TestError> {
    let command = json!({ "command": "true" });
    let invalid = [
        json!({ "type": "websocket" }),
        json!({ "type": "websocket", "url": "ws://host", "endpoint": command }),
        json!({ "type": "websocket", "endpoint": command, "headers": { "Authorization": "token" } }),
        json!({ "type": "websocket", "url": "ws://host", "terminate": command }),
        json!({ "type": "websocket", "endpoint": command, "launch": command }),
        json!({ "type": "stdio", "commnd": "aether" }),
        json!({ "type": "carrier-pigeon", "command": "aether" }),
        json!({ "type": "stdio", "command": "claude", "diff": {} }),
        json!({ "type": "stdio", "command": "claude", "diff": { "url": "ws://host", "endpoint": command } }),
        json!({ "type": "stdio", "command": "claude", "diff": { "endpoint": command, "headers": { "Authorization": "token" } } }),
        json!({ "type": "stdio", "command": "claude", "diff": { "uri": "ws://host" } }),
    ];

    for config in invalid {
        let project = tempfile::tempdir()?;
        write_agents_file(project.path(), &json!({ "agents": { "broken": config } }))?;

        let catalog = agents(None).catalog(project.path());

        assert!(catalog.get("broken").is_none(), "{config} is left out");
        assert_eq!(catalog.problems().len(), 1, "{config} is reported");
    }
    Ok(())
}

#[test]
fn edits_to_an_agents_file_show_once_the_agents_are_reloaded() -> Result<(), TestError> {
    let project = tempfile::tempdir()?;
    let mut agents = agents(None);
    let before = names(&agents.catalog(project.path()));
    write_agents_file(project.path(), &json!({ "agents": { "claude": { "type": "stdio", "command": "claude" } } }))?;
    let unreloaded = names(&agents.catalog(project.path()));

    agents.reload();

    assert_eq!(before, Vec::<String>::new());
    assert_eq!(unreloaded, Vec::<String>::new(), "a catalog is read once");
    assert_eq!(names(&agents.catalog(project.path())), ["claude"]);
    Ok(())
}

#[test]
fn a_project_with_a_single_agent_starts_a_thread_with_it_at_once() -> Result<(), TestError> {
    let project = Project::new(&json!({ "claude": { "type": "stdio", "command": "claude-code-acp" } }))?;
    let mut harness = project.harness(&["s1"]);

    harness.hover_and_click("project-alpha-new-thread")?;

    assert_eq!(agent_of(harness.connected_thread()), "claude");
    Ok(())
}

#[test]
fn a_project_with_several_agents_starts_a_thread_with_the_one_chosen_from_its_menu() -> Result<(), TestError> {
    let project = Project::new(&json!({
        "claude": { "type": "stdio", "command": "claude-code-acp" },
        "zed": { "type": "stdio", "command": "zed-agent" },
    }))?;
    let mut harness = project.harness(&["s1"]);

    harness.hover_and_click("project-alpha-new-thread")?;
    harness.click("new-thread-agent-claude")?;

    let thread = harness.connected_thread();
    assert_eq!(agent_of(thread), "claude");
    Ok(())
}

#[test]
fn the_new_thread_shortcut_starts_the_agent_last_chosen_in_the_project() -> Result<(), TestError> {
    let project = Project::new(&json!({
        "claude": { "type": "stdio", "command": "claude-code-acp" },
        "zed": { "type": "stdio", "command": "zed-agent" },
    }))?;
    let mut harness = project.harness(&["s1", "s2"]);
    harness.hover_and_click("project-alpha-new-thread")?;
    harness.click("new-thread-agent-zed")?;
    let first = harness.connected_thread();

    harness.press("secondary-n");

    let second = harness.connected_thread();
    assert_ne!(first, second);
    assert_eq!(agent_of(second), "zed");
    Ok(())
}

#[test]
fn an_agents_file_that_cannot_be_read_is_offered_for_fixing_in_the_new_thread_menu() -> Result<(), TestError> {
    let project = Project::new(&json!({}))?;
    fs::write(project_agents_file(&project.root), "{ not json")?;
    let mut harness = project.harness(&[]);

    harness.hover_and_click("project-alpha-new-thread")?;

    assert!(harness.bounds("new-thread-problem-0").is_some());
    Ok(())
}

#[test]
fn the_new_thread_menu_labels_its_agents_apart_from_its_problems() -> Result<(), TestError> {
    let project = Project::new(&json!({ "claude": { "type": "stdio", "command": "claude-code-acp" } }))?;
    let user_file = project.user_file();
    fs::create_dir_all(user_file.parent().expect("the user's file is in a home"))?;
    fs::write(user_file, "{ not json")?;
    let mut harness = project.harness(&[]);

    harness.hover_and_click("project-alpha-new-thread")?;

    let start = harness.ui().text_bounds("Start with").expect("the agents are labelled");
    let agent = harness.bounds("new-thread-agent-claude").expect("the agent");
    let problems = harness.ui().text_bounds("Problems").expect("the problems are labelled");
    let problem = harness.bounds("new-thread-problem-0").expect("the problem");
    assert!(
        start.origin.y < agent.origin.y && agent.origin.y < problems.origin.y && problems.origin.y < problem.origin.y
    );
    Ok(())
}

#[test]
fn aether_found_on_path_is_added_to_the_users_agents_and_becomes_the_default() -> Result<(), TestError> {
    let project = Project::new(&json!({}))?;
    let user_file = project.user_file();

    let mut harness = project.builder(&["s1"]).on_path("aether").build();
    harness.hover_and_click("project-alpha-new-thread")?;

    assert_eq!(agent_of(harness.connected_thread()), "aether");
    assert_eq!(
        read_json(&user_file)?["agents"]["aether"],
        json!({ "type": "stdio", "command": "aether", "args": ["acp"] })
    );
    Ok(())
}

#[test]
fn aether_removed_after_it_was_added_on_its_own_is_not_added_again() -> Result<(), TestError> {
    let project = Project::new(&json!({}))?;
    let user_file = project.user_file();
    let state = tempfile::tempdir()?;
    project.builder(&[]).on_path("aether").state_dir(state.path()).build().quit();
    fs::write(&user_file, json!({ "agents": {} }).to_string())?;

    project.builder(&[]).on_path("aether").state_dir(state.path()).build().quit();

    assert_eq!(read_json(&user_file)?, json!({ "agents": {} }));
    Ok(())
}

#[test]
fn a_project_without_agents_offers_those_found_on_path_and_starts_a_thread_with_the_one_added() -> Result<(), TestError>
{
    for (agent, command, args) in [
        ("gemini", "gemini", &["--experimental-acp"][..]),
        ("antigravity", "agy", &["acp", "--process-per-session"][..]),
    ] {
        let project = Project::new(&json!({}))?;
        let user_file = project.user_file();
        let mut harness = project.builder(&["s1"]).on_path(command).build();
        harness.hover_and_click("project-alpha-new-thread")?;
        assert!(harness.bounds("new-thread-add-aether").is_none(), "only agents on PATH are offered");
        harness.click(&format!("new-thread-add-{agent}"))?;
        assert_eq!(agent_of(harness.connected_thread()), agent);
        assert_eq!(
            read_json(&user_file)?["agents"][agent],
            json!({ "type": "stdio", "command": command, "args": args })
        );
    }
    Ok(())
}

#[test]
fn a_project_without_agents_offers_the_settings_file_to_define_one_in() -> Result<(), TestError> {
    let project = Project::new(&json!({}))?;
    let user_file = project.user_file();
    let mut harness = project.builder(&[]).build();

    harness.hover_and_click("project-alpha-new-thread")?;
    harness.click("new-thread-define-agent")?;

    assert!(harness.bounds("settings-editor").is_some());
    assert_eq!(read_json(&user_file)?, json!({ "agents": {} }));
    Ok(())
}

#[test]
fn a_problem_with_the_users_agents_opens_the_settings_file_to_fix_it() -> Result<(), TestError> {
    let project = Project::new(&json!({}))?;
    let user_file = project.user_file();
    fs::create_dir_all(user_file.parent().expect("the user's file is in a home"))?;
    fs::write(&user_file, json!({ "agents": { "broken": { "type": "carrier-pigeon" } } }).to_string())?;
    let mut harness = project.harness(&[]);

    harness.hover_and_click("project-alpha-new-thread")?;
    harness.click("new-thread-problem-0")?;

    assert!(harness.bounds("settings-editor").is_some());
    assert_eq!(harness.platform().opened(), Vec::<String>::new());
    Ok(())
}

struct Project {
    dir: TempDir,
    root: PathBuf,
}

impl Project {
    fn new(agents: &serde_json::Value) -> io::Result<Self> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("alpha");
        fs::create_dir(&root)?;
        write_agents_file(&root, &json!({ "agents": agents }))?;
        Ok(Self { dir, root })
    }

    fn user_file(&self) -> PathBuf {
        self.dir.path().join("home").join("settings.json")
    }

    fn harness(&self, sessions: &[&str]) -> DesktopHarness {
        self.builder(sessions).build()
    }

    /// A harness with only the agents of the files, and the user's file in a home of its own.
    fn builder(&self, sessions: &[&str]) -> DesktopHarnessBuilder {
        let builder =
            DesktopHarnessBuilder::default().without_cli_agent().settings_file(self.user_file()).project(&self.root);
        sessions.iter().fold(builder, |builder, session| builder.script(&self.root, replying(session, "hi")))
    }
}

fn agents(user_file: Option<PathBuf>) -> Agents {
    Agents::new(None, user_file.map(SettingsFile::new))
}

fn known(name: &str) -> Result<KnownAgent, TestError> {
    KNOWN_AGENTS.iter().find(|agent| agent.name == name).copied().ok_or(TestError::Missing("such known agent"))
}

fn configured<'a>(catalog: &'a AgentCatalog, name: &str) -> Result<&'a AgentProfile, TestError> {
    catalog.get(name).ok_or(TestError::Missing("agent of that name"))
}

fn read_json(file: &Path) -> Result<serde_json::Value, TestError> {
    Ok(serde_json::from_str(&fs::read_to_string(file)?)?)
}

fn names(catalog: &AgentCatalog) -> Vec<String> {
    catalog.agents().iter().map(|agent| agent.name.clone()).collect()
}

fn agent_of(thread: Thread) -> String {
    thread.target().label().to_owned()
}
