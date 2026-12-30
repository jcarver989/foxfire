use crate::platform::{PathPrompt, Platform};
use foxfire_core::composer::attachment::{AttachedFile, PromptAttachment};
use foxfire_core::native::classify_paths;
use foxfire_ui::platform::{ChatPlatform, PickFiles};
use rouge::core::ImageSource;
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use tempfile::TempDir;

#[derive(Default)]
struct PastedImages {
    dir: Option<TempDir>,
    saved: usize,
}

impl PastedImages {
    fn save(&mut self, png: &[u8]) -> Result<PromptAttachment, String> {
        let failed = |error| format!("Couldn't save the pasted image: {error}");
        let dir = match &self.dir {
            Some(dir) => dir,
            None => self.dir.insert(tempfile::Builder::new().prefix("foxfire-").tempdir().map_err(failed)?),
        };
        self.saved += 1;
        let path = dir.path().join(format!("pasted-image-{}.png", self.saved));
        fs::write(&path, png).map_err(failed)?;
        Ok(PromptAttachment::new(path, dir.path()))
    }
}

/// Adapts native dialogs and clipboard files to the shared conversation view.
pub(crate) struct NativeChatPlatform {
    platform: Rc<dyn Platform>,
    pasted: RefCell<PastedImages>,
}

impl NativeChatPlatform {
    pub(crate) fn new(platform: Rc<dyn Platform>) -> Self {
        Self { platform, pasted: RefCell::default() }
    }
}

impl ChatPlatform for NativeChatPlatform {
    fn open(&self, target: &str) {
        self.platform.open(target);
    }

    fn can_attach_local_files(&self) -> bool {
        true
    }

    fn classify_local_paths(&self, paths: &[PathBuf], root: &Path) -> Vec<AttachedFile> {
        classify_paths(paths.iter().cloned(), root)
    }

    fn pick_files(&self) -> PickFiles {
        self.platform.pick_paths(PathPrompt { title: "Attach".to_owned(), directories: false, multiple: true })
    }

    fn save_pasted_image(&self, png: &[u8]) -> Result<PromptAttachment, String> {
        self.pasted.borrow_mut().save(png)
    }

    fn attachment_image(&self, path: &Path) -> Option<ImageSource> {
        Some(ImageSource::File(path.to_path_buf()))
    }
}

#[cfg(test)]
mod tests {
    use super::PastedImages;

    #[test]
    fn pasted_images_share_a_directory_until_drop() -> Result<(), String> {
        let mut images = PastedImages::default();
        assert!(images.dir.is_none());
        let first = images.save(b"one")?;
        let second = images.save(b"two")?;
        assert_eq!(first.display_name, "pasted-image-1.png");
        assert_eq!(second.display_name, "pasted-image-2.png");
        assert_eq!(first.path.parent(), second.path.parent());
        assert!(first.path.is_file() && second.path.is_file());
        drop(images);
        assert!(!first.path.exists() && !second.path.exists());
        Ok(())
    }
}
