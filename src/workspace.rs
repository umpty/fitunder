//! A directory for everything unfinished, which no run leaves behind.

use std::collections::hash_map::RandomState;
use std::fs::{self, DirBuilder, File};
use std::hash::BuildHasher;
use std::io;
use std::path::{Path, PathBuf};

use crate::interrupt;
use crate::problem::{Problem, Result};

const PREFIX: &str = ".fitunder-";
/// The file that a run locks for as long as it needs the directory.
const LOCK: &str = "lock";
const ATTEMPTS: usize = 16;

/// A directory that is removed at the end, also after a signal.
#[derive(Debug)]
pub(crate) struct Workspace {
    directory: PathBuf,
    lock: Option<File>,
}

impl Workspace {
    /// Makes a directory in `parent`, and removes those that killed runs left.
    pub(crate) fn create(parent: &Path) -> Result<Self> {
        clean(parent);
        let failed = |source| Problem::Write {
            path: parent.to_owned(),
            source,
        };
        for _ in 0..ATTEMPTS {
            let number = RandomState::new().hash_one(std::process::id());
            let directory = parent.join(format!("{PREFIX}{number:016x}"));
            match private_directory(&directory) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                result => result.map_err(failed)?,
            }
            interrupt::remove_on_signal(Some(directory.clone()));
            match locked(&directory).map_err(failed)? {
                Some(lock) => {
                    return Ok(Self {
                        directory,
                        lock: Some(lock),
                    });
                }
                // Another run took it for one that was left behind.
                None => interrupt::remove_on_signal(None),
            }
        }
        Err(failed(io::ErrorKind::ResourceBusy.into()))
    }

    pub(crate) fn path(&self, name: &str) -> PathBuf {
        self.directory.join(name)
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        drop(self.lock.take());
        // The next run tries again when this fails.
        let _ = fs::remove_dir_all(&self.directory);
        interrupt::remove_on_signal(None);
    }
}

fn private_directory(path: &Path) -> io::Result<()> {
    #[cfg_attr(not(unix), expect(unused_mut, reason = "only changed on Unix"))]
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

/// Locks a new directory, or returns none when another run was faster.
fn locked(directory: &Path) -> io::Result<Option<File>> {
    let path = directory.join(LOCK);
    let lock = match File::create_new(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    match lock.try_lock() {
        Err(fs::TryLockError::WouldBlock) => return Ok(None),
        // Where nothing can be locked, no other run removes anything either.
        Err(fs::TryLockError::Error(_)) | Ok(()) => {}
    }
    Ok(path.exists().then_some(lock))
}

/// Removes what runs that were killed have left in a directory.
fn clean(parent: &Path) {
    let entries = fs::read_dir(parent).into_iter().flatten().flatten();
    for entry in entries {
        let is_ours = entry.file_name().to_string_lossy().starts_with(PREFIX)
            && entry.file_type().is_ok_and(|kind| kind.is_dir());
        if !is_ours {
            continue;
        }
        let directory = entry.path();
        match File::open(directory.join(LOCK)) {
            Ok(lock) if lock.try_lock().is_ok() => {
                let _ = fs::remove_dir_all(&directory);
            }
            // Only an empty directory goes, so that nothing unknown is lost.
            Err(_) => {
                let _ = fs::remove_dir(&directory);
            }
            Ok(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("fitunder-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).unwrap();
        path
    }

    #[test]
    fn leaves_nothing_behind_and_cleans_up_after_others() {
        let parent = directory("clean");
        let killed = parent.join(".fitunder-0");
        fs::create_dir(&killed).unwrap();
        fs::write(killed.join(LOCK), "").unwrap();
        fs::write(killed.join("result"), "half").unwrap();
        fs::create_dir(parent.join(".fitunder-1")).unwrap();
        fs::create_dir(parent.join(".fitunder-unknown")).unwrap();
        fs::write(parent.join(".fitunder-unknown/thesis"), "all of it").unwrap();

        let first = Workspace::create(&parent).unwrap();
        fs::write(first.path("result"), "half").unwrap();
        let second = Workspace::create(&parent).unwrap();
        assert!(first.path("result").exists());
        assert!(!killed.exists());
        drop(first);
        drop(second);
        let left: Vec<_> = fs::read_dir(&parent).unwrap().flatten().collect();
        assert_eq!(left.len(), 1);
        assert!(parent.join(".fitunder-unknown/thesis").exists());
        fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn says_where_it_cannot_write() {
        let missing = std::env::temp_dir().join("fitunder-test-missing");
        let problem = Workspace::create(&missing).unwrap_err().to_string();
        assert!(problem.contains("fitunder-test-missing"), "{problem}");
    }
}
