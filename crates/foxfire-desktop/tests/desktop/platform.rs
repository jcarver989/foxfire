use foxfire_desktop::platform::{in_app_bundle, login_shell_environment};
use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tempfile::TempDir;

#[test]
fn reads_exported_login_variables_without_capturing_startup_output() -> Result<(), Box<dyn Error>> {
    let dir = TempDir::new()?;
    let shell = fake_shell(
        dir.path(),
        "echo 'Welcome back'\nexport PATH=/opt/homebrew/bin:/usr/bin:/bin\nexport TEST_PROVIDER_KEY='dummy=key\nsecond line'\nTEST_UNEXPORTED=ignored\nfor command; do :; done\neval \"$command\"",
    )?;

    let environment = login_shell_environment(&shell, PATIENCE).ok_or(io::Error::other("missing environment"))?;

    assert_eq!(environment.get(OsStr::new("PATH")), Some(&OsString::from("/opt/homebrew/bin:/usr/bin:/bin")));
    assert_eq!(environment.get(OsStr::new("TEST_PROVIDER_KEY")), Some(&OsString::from("dummy=key\nsecond line")));
    assert!(!environment.contains_key(OsStr::new("TEST_UNEXPORTED")));
    assert!(!environment.contains_key(OsStr::new("FOXFIRE_LOGIN_ENV_FILE")));
    Ok(())
}

#[test]
fn falls_back_to_a_non_interactive_login_shell() -> Result<(), Box<dyn Error>> {
    let dir = TempDir::new()?;
    let shell = fake_shell(
        dir.path(),
        "[ \"$1\" = -i ] && exit 0\nPATH=/opt/homebrew/bin:/usr/bin:/bin\nexport PATH\nfor command; do :; done\neval \"$command\"",
    )?;

    let environment = login_shell_environment(&shell, PATIENCE).ok_or(io::Error::other("missing environment"))?;

    assert_eq!(environment.get(OsStr::new("PATH")), Some(&OsString::from("/opt/homebrew/bin:/usr/bin:/bin")));
    Ok(())
}

#[test]
fn gives_up_on_a_login_shell_that_fails() -> Result<(), Box<dyn Error>> {
    let dir = TempDir::new()?;
    let shell = fake_shell(dir.path(), "exit 1")?;

    assert_eq!(login_shell_environment(&shell, PATIENCE), None);
    assert_eq!(login_shell_environment(&dir.path().join("missing-shell"), PATIENCE), None);
    Ok(())
}

#[test]
fn gives_up_on_a_login_shell_that_never_finishes() -> Result<(), Box<dyn Error>> {
    let dir = TempDir::new()?;
    let shell = fake_shell(dir.path(), "exec sleep 1000")?;

    assert_eq!(login_shell_environment(&shell, Duration::from_millis(50)), None);
    Ok(())
}

#[test]
fn recognizes_the_executable_of_a_macos_app_bundle() {
    assert!(in_app_bundle(Path::new("/Applications/Foxfire.app/Contents/MacOS/foxfire-desktop")));
    assert!(!in_app_bundle(Path::new("/Users/me/.cargo/bin/foxfire-desktop")));
    assert!(!in_app_bundle(Path::new("/tmp/Foxfire/Contents/MacOS/foxfire-desktop")));
    assert!(!in_app_bundle(Path::new("/Applications/Foxfire.app/Contents/Resources/foxfire-desktop")));
}

const PATIENCE: Duration = Duration::from_mins(1);

fn fake_shell(dir: &Path, script: &str) -> Result<PathBuf, Box<dyn Error>> {
    let shell = dir.join("shell");
    fs::write(&shell, format!("#!/bin/sh\n{script}\n"))?;
    fs::set_permissions(&shell, fs::Permissions::from_mode(0o755))?;
    Ok(shell)
}
