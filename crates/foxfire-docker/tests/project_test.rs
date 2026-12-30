use clankerdiff_git::testing::{RepoFixture, RepoFixtureBuilder};
use foxfire_docker::error::Error;
use foxfire_docker::project::{Instance, InstanceState, Project, TASK_BRANCH};
use std::env;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use uuid::Uuid;

#[test]
fn example_settings_include_docker_desktop_and_the_runtime_helper() -> Result<(), TestError> {
    let settings: serde_json::Value = serde_json::from_str(include_str!("../config/remotes.example.json"))?;
    let remotes = settings["remotes"].as_array().ok_or_else(|| io::Error::other("missing remotes"))?;
    assert_ne!(remotes.len(), 0);
    for remote in remotes {
        let path = remote["env"]["PATH"].as_str().ok_or_else(|| io::Error::other("missing PATH"))?;
        assert!(path.split(':').any(|dir| dir == "$HOME/.docker/bin"));
        assert!(path.split(':').any(|dir| dir == "$HOME/.cargo/bin"));
        assert_eq!(remote["runtime"], serde_json::json!(["~/.cargo/bin/foxfire-docker", "endpoint", "$NAME", "$ID"]));
        assert!(remote.get("acp").is_none());
    }
    Ok(())
}

#[test]
fn launch_starts_at_upstream_head_even_when_the_image_is_stale() -> Result<(), TestError> {
    let test = TestProjectBuilder::new().build()?;
    let fresh = test.advance("src/lib.rs", "pub fn answer() -> u32 {\n    43\n}\n");

    let id = test.project.launch(None)?;

    assert_eq!(exec(&id, &["git", "rev-parse", "HEAD"])?, fresh);
    assert_eq!(exec(&id, &["git", "symbolic-ref", "--short", "HEAD"])?, TASK_BRANCH);
    assert_eq!(exec(&id, &["git", "status", "--porcelain"])?, "");
    Ok(())
}

#[test]
fn launch_adds_only_the_work_ref_to_the_checkout() -> Result<(), TestError> {
    let test = TestProjectBuilder::new().build()?;
    let fresh = test.advance("README.md", "changed upstream\n");
    test.checkout.write("scratch.txt", "the developer's own uncommitted file\n");
    let refs_before =
        test.checkout(&["for-each-ref", "--exclude=refs/foxfire", "--format=%(refname) %(objectname)"])?;
    let status_before = test.checkout(&["status", "--porcelain"])?;

    let id = test.project.launch(None)?;

    assert_eq!(test.checkout(&["rev-parse", &test.project.work_ref(&id)])?, fresh);
    assert_eq!(
        test.checkout(&["for-each-ref", "--exclude=refs/foxfire", "--format=%(refname) %(objectname)"])?,
        refs_before
    );
    assert_eq!(test.checkout(&["status", "--porcelain"])?, status_before);
    Ok(())
}

#[test]
fn launch_without_an_image_fails_and_leaves_no_instance() -> Result<(), TestError> {
    let test = TestProjectBuilder::new().unwarmed().build()?;

    let launched = test.project.launch(None);

    assert!(matches!(launched, Err(Error::NoImage { .. })), "{launched:?}");
    assert_eq!(test.project.list()?, []);
    Ok(())
}

#[test]
fn instances_share_an_image_but_not_their_writes() -> Result<(), TestError> {
    let test = TestProjectBuilder::new().build()?;
    let first = test.project.launch(None)?;
    let second = test.project.launch(None)?;

    exec(&first, &["sh", "-c", "echo first > README.md"])?;

    assert_eq!(exec(&second, &["git", "status", "--porcelain"])?, "");
    Ok(())
}

#[test]
fn list_and_endpoint_follow_suspend_and_resume() -> Result<(), TestError> {
    let test = TestProjectBuilder::new().build()?;
    let id = test.project.launch(None)?;
    assert_eq!(test.project.list()?, [Instance { id: id.clone(), state: InstanceState::Running }]);
    assert_runtime_endpoint(&test, &id)?;

    docker(&["container", "stop", &id])?;
    assert_eq!(test.project.list()?, [Instance { id: id.clone(), state: InstanceState::Suspended }]);
    let endpoint = test.project.endpoint(&id);
    assert!(matches!(endpoint, Err(Error::NotRunning(_))), "{endpoint:?}");

    docker(&["container", "start", &id])?;
    assert_eq!(test.project.list()?, [Instance { id: id.clone(), state: InstanceState::Running }]);
    assert_runtime_endpoint(&test, &id)?;
    Ok(())
}

#[test]
fn stop_lands_commits_and_the_working_tree_in_the_checkout() -> Result<(), TestError> {
    let test = TestProjectBuilder::new().build()?;
    let id = test.project.launch(None)?;
    exec(&id, &["sh", "-c", "echo 'pub fn answer() -> u32 { 7 }' > src/lib.rs"])?;
    exec(
        &id,
        &[
            "git",
            "-c",
            "user.name=Agent",
            "-c",
            "user.email=agent@example.com",
            "commit",
            "--quiet",
            "--all",
            "-m",
            "agent commit",
        ],
    )?;
    let agent_commit = exec(&id, &["git", "rev-parse", "HEAD"])?;
    exec(&id, &["sh", "-c", "rm README.md && printf '\\001\\000\\377\\000' > assets/logo.bin"])?;
    exec(&id, &["sh", "-c", "mkdir notes && echo 'a new file' > notes/new.txt && echo ignored > debug.log"])?;
    let logo = exec(&id, &["git", "hash-object", "assets/logo.bin"])?;

    test.project.stop(&id)?;

    let work = test.project.work_ref(&id);
    assert_eq!(test.checkout(&["rev-parse", &format!("{work}^")])?, agent_commit);
    assert_eq!(test.checkout(&["show", &format!("{work}:src/lib.rs")])?, "pub fn answer() -> u32 { 7 }");
    assert_eq!(test.checkout(&["show", &format!("{work}:notes/new.txt")])?, "a new file");
    assert_eq!(test.checkout(&["rev-parse", &format!("{work}:assets/logo.bin")])?, logo);
    let files = test.checkout(&["ls-tree", "-r", "--name-only", &work])?;
    assert_eq!(files.lines().collect::<Vec<_>>(), [".gitignore", "assets/logo.bin", "notes/new.txt", "src/lib.rs"]);
    assert_eq!(test.project.list()?, []);
    Ok(())
}

#[test]
fn stop_without_changes_exports_the_launch_commit() -> Result<(), TestError> {
    let test = TestProjectBuilder::new().build()?;
    let id = test.project.launch(None)?;

    test.project.stop(&id)?;

    assert_eq!(test.checkout(&["rev-parse", &test.project.work_ref(&id)])?, test.upstream.head().to_string());
    Ok(())
}

#[test]
fn stop_exports_a_suspended_instance() -> Result<(), TestError> {
    let test = TestProjectBuilder::new().build()?;
    let id = test.project.launch(None)?;
    exec(&id, &["sh", "-c", "echo 'written before Suspend' > README.md"])?;
    docker(&["container", "stop", &id])?;

    test.project.stop(&id)?;

    let readme = test.checkout(&["show", &format!("{}:README.md", test.project.work_ref(&id))])?;
    assert_eq!(readme, "written before Suspend");
    assert_eq!(test.project.list()?, []);
    Ok(())
}

#[test]
fn failed_fetch_preserves_the_index_and_retries_the_same_snapshot() -> Result<(), TestError> {
    let test = TestProjectBuilder::new().build()?;
    let id = test.project.launch(None)?;
    exec(&id, &["sh", "-ec", "echo staged > README.md; git add README.md; echo newer > README.md"])?;
    let work = test.project.work_ref(&id);
    let lock = test.checkout.root().join(format!(".git/{work}.lock"));
    fs::write(&lock, "")?;
    assert!(test.project.stop(&id).is_err());
    assert_eq!(test.project.list()?, [Instance { id: id.clone(), state: InstanceState::Suspended }]);
    docker(&["container", "start", &id])?;
    exec(&id, &["test", "!", "-e", "/run/foxfire-exporting"])?;
    assert_eq!(test.checkout(&["rev-parse", &work])?, test.upstream.head().to_string());
    assert_eq!(exec(&id, &["git", "show", ":README.md"])?, "staged");
    let snapshot = exec(&id, &["git", "rev-parse", "refs/foxfire/export"])?;
    fs::remove_file(lock)?;
    test.project.stop(&id)?;
    assert_eq!(test.checkout(&["rev-parse", &work])?, snapshot);
    assert_eq!(test.checkout(&["show", &format!("{work}:README.md")])?, "newer");
    assert_eq!(test.project.list()?, []);
    Ok(())
}

#[test]
fn failed_snapshot_keeps_work_and_retry_includes_repairs() -> Result<(), TestError> {
    let test = TestProjectBuilder::new().build()?;
    let id = test.project.launch(None)?;
    exec(&id, &["sh", "-ec", "echo saved > README.md; touch .git/refs/foxfire/export.lock"])?;
    assert!(test.project.stop(&id).is_err());
    assert_eq!(test.project.list()?, [Instance { id: id.clone(), state: InstanceState::Suspended }]);
    docker(&["container", "start", &id])?;
    exec(&id, &["test", "!", "-e", "/run/foxfire-exporting"])?;
    assert_eq!(exec(&id, &["cat", "README.md"])?, "saved");
    exec(&id, &["sh", "-ec", "rm .git/refs/foxfire/export.lock; echo repaired > repair.txt"])?;
    test.project.stop(&id)?;
    let work = test.project.work_ref(&id);
    assert_eq!(test.checkout(&["show", &format!("{work}:README.md")])?, "saved");
    assert_eq!(test.checkout(&["show", &format!("{work}:repair.txt")])?, "repaired");
    Ok(())
}

#[test]
fn stop_does_not_mistake_a_launch_ref_for_an_export() -> Result<(), TestError> {
    let test = TestProjectBuilder::new().build()?;
    let id = test.project.launch(None)?;
    docker(&["container", "rm", "--force", &id])?;
    assert!(matches!(test.project.stop(&id), Err(Error::UnknownInstance(_))));
    assert_eq!(test.checkout(&["rev-parse", &test.project.work_ref(&id)])?, test.upstream.head().to_string());
    Ok(())
}

#[test]
fn stop_is_safe_to_repeat_once_the_work_has_landed() -> Result<(), TestError> {
    let test = TestProjectBuilder::new().build()?;
    let id = test.project.launch(None)?;
    test.project.stop(&id)?;

    test.project.stop(&id)?;

    let never_launched = test.project.stop(&"0".repeat(64));
    assert!(matches!(never_launched, Err(Error::UnknownInstance(_))), "{never_launched:?}");
    Ok(())
}

#[test]
fn stop_refuses_another_projects_instance() -> Result<(), TestError> {
    let test = TestProjectBuilder::new().build()?;
    let id = test.project.launch(None)?;
    let other = Project::new("some-other-project", test.checkout.root())?;

    let stopped = other.stop(&id);

    assert!(matches!(stopped, Err(Error::NotOwned { .. })), "{stopped:?}");
    assert_eq!(test.project.list()?, [Instance { id, state: InstanceState::Running }]);
    Ok(())
}

#[derive(Debug, thiserror::Error)]
enum TestError {
    #[error(transparent)]
    Project(#[from] Error),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("`{0}` failed: {1}")]
    Failed(String, String),
}

/// Builds a [`TestProject`]: an upstream repository, a developer checkout of
/// it, and a project with its own name and image on the real Docker engine.
struct TestProjectBuilder {
    warmed: bool,
}

struct TestProject {
    project: Project,
    name: String,
    image: String,
    upstream: RepoFixture,
    checkout: RepoFixture,
}

impl TestProjectBuilder {
    fn new() -> Self {
        Self { warmed: true }
    }

    /// Skips building the project's image.
    fn unwarmed(mut self) -> Self {
        self.warmed = false;
        self
    }

    fn build(self) -> Result<TestProject, TestError> {
        let upstream = RepoFixtureBuilder::new()
            .file("README.md", "demo\n")
            .file("src/lib.rs", "pub fn answer() -> u32 {\n    42\n}\n")
            .file("assets/logo.bin", [0_u8, 159, 146, 150, 255])
            .gitignore(&["target/", "*.log"])
            .committed()
            .build();
        let checkout = RepoFixture::init();
        checkout.git(&["remote", "add", "origin", &upstream.root().to_string_lossy()]);
        checkout.git(&["fetch", "--quiet", "origin"]);
        checkout.git(&["checkout", "--quiet", "-B", "main", "origin/main"]);
        let name = format!("test-{}", &Uuid::new_v4().simple().to_string()[..12]);
        let image = format!("foxfire-{name}:warm");
        let project = Project::new(&name, checkout.root())?.image(&image);
        let test = TestProject { project, name, image, upstream, checkout };
        if self.warmed {
            let dockerfile = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/Dockerfile");
            test.project.warm(None, Some(&dockerfile))?;
        }
        Ok(test)
    }
}

impl TestProject {
    /// Commits a change upstream and returns the new commit.
    fn advance(&self, path: &str, contents: &str) -> String {
        self.upstream.write(path, contents);
        self.upstream.commit(&format!("change {path}")).to_string()
    }

    /// Runs Git in the developer's checkout.
    fn checkout(&self, args: &[&str]) -> Result<String, TestError> {
        let mut command = Command::new("git");
        command.arg("-C").arg(self.checkout.root()).args(args);
        run(command, &format!("git {}", args.join(" ")))
    }
}

impl Drop for TestProject {
    fn drop(&mut self) {
        let filter = format!("label=dev.foxfire.project={}", self.name);
        if let Ok(ids) = docker(&["container", "ls", "--all", "--quiet", "--filter", &filter]) {
            for id in ids.lines() {
                let _ = docker(&["container", "rm", "--force", id]);
            }
        }
        let _ = docker(&["image", "rm", &self.image]);
    }
}

fn assert_runtime_endpoint(test: &TestProject, id: &str) -> Result<(), TestError> {
    let address = docker(&["container", "port", id, "7777/tcp"])?;
    assert!(address.starts_with("127.0.0.1:"));
    let url = format!("ws://{address}/blocks/v1");
    let args = exec(
        id,
        &["sh", "-c", "while [ ! -f /tmp/relay-args ]; do :; done; cat /tmp/relay-args && rm /tmp/relay-args"],
    )?;
    assert_eq!(args, "serve --listen 0.0.0.0:7777 --cwd /workspace -- aether acp");

    let tools = tempfile::tempdir()?;
    let relay = tools.path().join("foxfire-relay");
    fs::write(
        &relay,
        r#"#!/bin/sh
set -eu
[ "$#" = 3 ] && [ "$1" = validate ] && [ "$2" = "$EXPECTED_URL" ] && [ "$3" = --require-agent ] || exit 2
echo validator-output
[ "$READY" = yes ] || { echo 'agent unavailable' >&2; exit 1; }
"#,
    )?;
    let mut permissions = fs::metadata(&relay)?.permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&relay, permissions)?;
    let mut paths = vec![tools.path().to_owned()];
    paths.extend(env::split_paths(&env::var_os("PATH").unwrap_or_default()));
    let path = env::join_paths(paths).map_err(io::Error::other)?;
    let endpoint = |ready: &str| {
        Command::new(env!("CARGO_BIN_EXE_foxfire-docker"))
            .args(["endpoint", &test.name, id, "--image", &test.image])
            .env("PATH", &path)
            .env("EXPECTED_URL", &url)
            .env("READY", ready)
            .output()
    };
    let failed = endpoint("no")?;
    assert!(!failed.status.success());
    assert_eq!(failed.stdout, [] as [u8; 0]);
    assert!(String::from_utf8_lossy(&failed.stderr).contains("agent unavailable"));
    let ready = endpoint("yes")?;
    assert!(ready.status.success(), "{}", String::from_utf8_lossy(&ready.stderr));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&ready.stdout)?,
        serde_json::json!({"url": url, "headers": {}})
    );
    Ok(())
}

/// Runs a command in an instance's workspace.
fn exec(id: &str, command: &[&str]) -> Result<String, TestError> {
    let mut args = vec!["container", "exec", "--workdir", "/workspace", id];
    args.extend_from_slice(command);
    docker(&args)
}

fn docker(args: &[&str]) -> Result<String, TestError> {
    let mut command = Command::new("docker");
    command.args(args);
    run(command, &format!("docker {}", args.join(" ")))
}

fn run(mut command: Command, description: &str) -> Result<String, TestError> {
    let output = command.output()?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).trim_end().to_owned());
    }
    Err(TestError::Failed(description.to_owned(), String::from_utf8_lossy(&output.stderr).trim().to_owned()))
}
