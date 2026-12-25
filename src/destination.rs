//! Where the result goes, and how it gets there without harming another file.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::fitted::Content;
use crate::limit::Limit;
use crate::problem::{Obstacle, Problem, Result};
use crate::workspace::Workspace;

/// Where the result goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Place {
    /// Next to the original, with the limit in its name.
    Beside,
    Named(PathBuf),
    StandardOutput,
}

/// The place for the result of one file.
#[derive(Debug, Clone)]
pub(crate) struct Destination {
    pub(crate) original: PathBuf,
    pub(crate) limit: Limit,
    pub(crate) place: Place,
    pub(crate) may_replace: bool,
}

impl Destination {
    /// The path of a result with this ending, or none for standard output.
    pub(crate) fn path(&self, extension: &str) -> Option<PathBuf> {
        match &self.place {
            Place::StandardOutput => None,
            Place::Named(path) => Some(path.clone()),
            Place::Beside => {
                let mut name = self.original.file_stem().unwrap_or_default().to_owned();
                name.push(format!("-under-{}.{extension}", self.limit));
                Some(self.original.with_file_name(name))
            }
        }
    }

    /// The ending that the user chose, in lower case.
    pub(crate) fn extension(&self) -> Option<String> {
        match &self.place {
            Place::Named(path) => Some(path.extension().map_or(String::new(), |extension| {
                extension.to_string_lossy().to_lowercase()
            })),
            Place::Beside | Place::StandardOutput => None,
        }
    }

    /// The directory for the result and everything on the way to it.
    pub(crate) fn directory(&self) -> PathBuf {
        let path = match &self.place {
            Place::StandardOutput => return std::env::temp_dir(),
            Place::Named(path) => path,
            Place::Beside => &self.original,
        };
        match path.parent() {
            Some(parent) if parent != Path::new("") => parent.to_owned(),
            _ => PathBuf::from("."),
        }
    }

    /// Fails when the result could not be put in its place, which is better
    /// known before the work than after it.
    pub(crate) fn check(&self, extension: &str) -> Result<()> {
        let Some(path) = self.path(extension) else {
            return Ok(());
        };
        let Ok(there) = fs::symlink_metadata(&path) else {
            return Ok(());
        };
        if is_same_file(&path, &self.original) {
            return Err(Problem::Original(path));
        }
        if there.is_dir() {
            return Err(Problem::Write {
                path,
                source: io::ErrorKind::IsADirectory.into(),
            });
        }
        if self.may_replace {
            Ok(())
        } else {
            Err(Problem::Exists(path))
        }
    }

    /// Puts the result in its place in one step and returns its path and size.
    pub(crate) fn publish(
        &self,
        content: &Content,
        extension: &str,
        workspace: &Workspace,
        limit: &Limit,
    ) -> Result<(Option<PathBuf>, u64)> {
        // Whatever went before, nothing over the limit ever leaves.
        let size = content.size().map_err(|source| Problem::Write {
            path: workspace.path("result"),
            source,
        })?;
        if !limit.admits(size) {
            return Err(Problem::Impossible {
                path: self.original.clone(),
                reason: Obstacle::Floor(size),
            });
        }
        let Some(path) = self.path(extension) else {
            return Ok((None, write_out(content).map_err(Problem::Output)?));
        };
        self.check(extension)?;
        let failed = |source| Problem::Write {
            path: path.clone(),
            source,
        };
        let ready = match content {
            Content::File(ready) => ready.clone(),
            Content::Bytes(bytes) => {
                let ready = workspace.path("result");
                fs::write(&ready, bytes).map_err(failed)?;
                ready
            }
        };
        if let Ok(original) = fs::metadata(&self.original) {
            share_access(&ready, &original).map_err(failed)?;
        }
        let file = OpenOptions::new()
            .write(true)
            .open(&ready)
            .map_err(failed)?;
        file.sync_all().map_err(failed)?;
        let size = file.metadata().map_err(failed)?.len();
        drop(file);
        if self.may_replace {
            fs::rename(&ready, &path).map_err(failed)?;
        } else {
            place_new(&ready, &path).map_err(|error| match error.kind() {
                io::ErrorKind::AlreadyExists => Problem::Exists(path.clone()),
                _ => failed(error),
            })?;
        }
        Ok((Some(path), size))
    }
}

/// Gives the result the permissions of the original, so that nobody can read
/// the one who could not read the other.
#[cfg(unix)]
fn share_access(path: &Path, original: &fs::Metadata) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let mode = original.permissions().mode() & 0o666 | 0o600;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
#[expect(clippy::unnecessary_wraps, reason = "the other systems can fail")]
fn share_access(_: &Path, _: &fs::Metadata) -> io::Result<()> {
    Ok(())
}

/// Gives a file its name only when nothing has that name.
fn place_new(ready: &Path, path: &Path) -> io::Result<()> {
    match fs::hard_link(ready, path) {
        Ok(()) => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Err(error),
        // Some file systems have no hard links. There an empty file takes the
        // name first, and is replaced.
        Err(_) => {}
    }
    File::create_new(path)?;
    fs::rename(ready, path).inspect_err(|_| {
        let _ = fs::remove_file(path);
    })
}

fn write_out(content: &Content) -> io::Result<u64> {
    let mut out = io::stdout().lock();
    let size = match content {
        Content::Bytes(bytes) => {
            out.write_all(bytes)?;
            bytes.len() as u64
        }
        Content::File(path) => io::copy(&mut File::open(path)?, &mut out)?,
    };
    out.flush()?;
    Ok(size)
}

fn is_same_file(left: &Path, right: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        if let (Ok(left), Ok(right)) = (fs::metadata(left), fs::metadata(right)) {
            return (left.dev(), left.ino()) == (right.dev(), right.ino());
        }
    }
    matches!((fs::canonicalize(left), fs::canonicalize(right)), (Ok(left), Ok(right)) if left == right)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn destination(original: &str, place: Place) -> Destination {
        Destination {
            original: original.into(),
            limit: "10MB".parse().unwrap(),
            place,
            may_replace: false,
        }
    }

    #[test]
    fn names_the_result_after_the_limit() {
        let beside = destination("films/my.clip.MOV", Place::Beside);
        let path = beside.path("mp4").unwrap();
        assert_eq!(path, Path::new("films").join("my.clip-under-10MB.mp4"));
        assert_eq!(beside.directory(), Path::new("films"));
        assert_eq!(beside.extension(), None);
        assert_eq!(
            destination("clip", Place::Beside).directory(),
            Path::new(".")
        );
    }

    #[test]
    fn a_named_result_keeps_its_name() {
        let named = destination("a.mov", Place::Named("out/B.MP4".into()));
        assert_eq!(named.path("mp4"), Some("out/B.MP4".into()));
        assert_eq!(named.extension().as_deref(), Some("mp4"));
        let plain = destination("a.mov", Place::Named("noending".into()));
        assert_eq!(plain.extension().as_deref(), Some(""));
        assert_eq!(
            destination("a.mov", Place::StandardOutput).path("mp4"),
            None
        );
    }

    /// A directory of its own with a result that is ready, and where it goes.
    fn ready(name: &str) -> (PathBuf, Workspace, Destination) {
        let directory =
            std::env::temp_dir().join(format!("fitunder-{name}-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let workspace = Workspace::create(&directory).unwrap();
        let place = Place::Named(directory.join("b.jpg"));
        (directory, workspace, destination("a.jpg", place))
    }

    #[test]
    fn nothing_over_the_limit_ever_leaves() {
        let (directory, workspace, destination) = ready("over");
        let publish = |size: u64| {
            let content = Content::Bytes(vec![0; 100]);
            destination.publish(&content, "jpg", &workspace, &Limit::of(size))
        };
        assert!(matches!(publish(100), Err(Problem::Impossible { .. })));
        assert!(!directory.join("b.jpg").exists());
        assert_eq!(publish(101).unwrap().1, 100);
        drop(workspace);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_file_that_appears_during_the_work_stays() {
        let (directory, workspace, destination) = ready("appears");
        assert!(destination.check("jpg").is_ok());
        fs::write(directory.join("b.jpg"), "mine").unwrap();
        assert!(matches!(destination.check("jpg"), Err(Problem::Exists(_))));
        let new = workspace.path("result");
        fs::write(&new, "new").unwrap();
        let problem = place_new(&new, &directory.join("b.jpg")).unwrap_err();
        assert_eq!(problem.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(directory.join("b.jpg")).unwrap(), b"mine");
        drop(workspace);
        fs::remove_dir_all(directory).unwrap();
    }
}
