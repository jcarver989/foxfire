use foxfire_core::fs::{JsonFileError, read_json, write_atomic, write_json_atomic};
use std::fs;
use std::io;
#[cfg(unix)]
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use tempfile::TempDir;
use thiserror::Error;

#[test]
fn json_round_trips_and_missing_files_read_as_none() -> Result<(), TestError> {
    let dir = TempDir::new()?;
    let path = dir.path().join("nested/data.json");

    assert_eq!(read_json::<Vec<u32>>(&path)?, None);
    write_json_atomic(&path, &[1, 2])?;

    assert_eq!(read_json::<Vec<u32>>(&path)?, Some(vec![1, 2]));
    assert!(fs::read_to_string(&path)?.ends_with("]\n"));
    Ok(())
}

#[test]
fn read_json_reports_malformed_files_with_their_path() -> Result<(), TestError> {
    let dir = TempDir::new()?;
    let path = dir.path().join("data.json");
    fs::write(&path, "{")?;

    let error = read_json::<Vec<u32>>(&path).err().ok_or("a parse failure")?;

    assert!(matches!(error, JsonFileError::Json { path: ref failed, .. } if failed == &path));
    Ok(())
}

#[test]
fn writes_create_parents_and_replace_contents() -> Result<(), TestError> {
    let dir = TempDir::new()?;
    let path = dir.path().join("nested/file.json");

    write_json_atomic(&path, "first")?;
    write_json_atomic(&path, "second")?;

    assert_eq!(fs::read_to_string(&path)?, "\"second\"\n");
    let entries: Vec<_> = fs::read_dir(dir.path().join("nested"))?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<Result<_, _>>()?;
    assert_eq!(entries, ["file.json"], "temp files should not be left behind");
    Ok(())
}

#[cfg(unix)]
#[test]
fn writes_create_private_files_and_keep_existing_permissions() -> Result<(), TestError> {
    let dir = TempDir::new()?;
    let path = dir.path().join("file");
    let mode = |path: &Path| fs::metadata(path).map(|file| file.permissions().mode() & 0o777);

    write_json_atomic(&path, "first")?;
    assert_eq!(mode(&path)?, 0o600);

    fs::set_permissions(&path, fs::Permissions::from_mode(0o640))?;
    write_json_atomic(&path, "second")?;
    assert_eq!(mode(&path)?, 0o640);
    Ok(())
}

#[cfg(unix)]
#[test]
fn writes_through_a_symlink_replace_the_file_it_names() -> Result<(), TestError> {
    let dir = TempDir::new()?;
    let (target, link) = (dir.path().join("dotfiles/file.json"), dir.path().join("file.json"));
    write_atomic(&target, b"first")?;
    symlink(&target, &link)?;

    write_atomic(&link, b"second")?;

    assert!(fs::symlink_metadata(&link)?.file_type().is_symlink(), "the link stays a link");
    assert_eq!(fs::read_to_string(&target)?, "second");
    Ok(())
}

#[test]
fn failed_writes_leave_no_temp_file() -> Result<(), TestError> {
    let dir = TempDir::new()?;
    let path = dir.path().join("target");
    fs::create_dir_all(path.join("occupied"))?;

    assert!(write_json_atomic(&path, "data").is_err());

    let entries: Vec<_> =
        fs::read_dir(dir.path())?.map(|entry| entry.map(|entry| entry.file_name())).collect::<Result<_, _>>()?;
    assert_eq!(entries, ["target"], "the temp file should be removed after a failed rename");
    Ok(())
}

#[derive(Debug, Error)]
enum TestError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    File(#[from] JsonFileError),
    #[error("missing: {0}")]
    Missing(&'static str),
}

impl From<&'static str> for TestError {
    fn from(expected: &'static str) -> Self {
        Self::Missing(expected)
    }
}
