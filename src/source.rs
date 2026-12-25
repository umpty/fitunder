//! The original, which is only ever read.

use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::kind::{HEAD, Kind};
use crate::problem::{Problem, Result};

/// Images and documents are read into memory as a whole up to this size.
const MOST_IN_MEMORY: u64 = 2 << 30;

/// A file that was looked at once and must not change until the end.
#[derive(Debug)]
pub(crate) struct Source {
    pub(crate) path: PathBuf,
    pub(crate) size: u64,
    pub(crate) kind: Kind,
    changed: Option<SystemTime>,
}

impl Source {
    /// Looks at the file at `path`, which messages call `name`.
    pub(crate) fn open(path: &Path, name: &Path) -> Result<Self> {
        let failed = |source| Problem::Read {
            path: name.to_owned(),
            source,
        };
        let metadata = fs::metadata(path).map_err(failed)?;
        if !metadata.is_file() {
            return Err(Problem::NotAFile(name.to_owned()));
        }
        if metadata.len() == 0 {
            return Err(Problem::Empty(name.to_owned()));
        }
        let mut head = Vec::new();
        let file = File::open(path).map_err(failed)?;
        file.take(HEAD as u64)
            .read_to_end(&mut head)
            .map_err(failed)?;
        let kind = Kind::of(&head).ok_or_else(|| Problem::Unknown(name.to_owned()))?;
        Ok(Self {
            path: path.to_owned(),
            size: metadata.len(),
            kind,
            changed: time(&metadata),
        })
    }

    /// The whole content.
    pub(crate) fn bytes(&self) -> Result<Vec<u8>> {
        let failed = |source| Problem::Read {
            path: self.path.clone(),
            source,
        };
        if self.size > MOST_IN_MEMORY {
            return Err(failed(io::ErrorKind::FileTooLarge.into()));
        }
        let mut bytes = Vec::new();
        File::open(&self.path)
            .and_then(|file| file.take(MOST_IN_MEMORY).read_to_end(&mut bytes))
            .map_err(failed)?;
        Ok(bytes)
    }

    /// Fails when somebody wrote to the file since it was opened.
    pub(crate) fn check_unchanged(&self) -> Result<()> {
        let is_same = fs::metadata(&self.path)
            .is_ok_and(|metadata| metadata.len() == self.size && time(&metadata) == self.changed);
        if is_same {
            Ok(())
        } else {
            Err(Problem::Changed(self.path.clone()))
        }
    }
}

fn time(metadata: &Metadata) -> Option<SystemTime> {
    metadata.modified().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_to_the_original_is_noticed() {
        let name = format!("fitunder-test-source-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        fs::write(&path, b"%PDF-1.7").unwrap();
        let source = Source::open(&path, &path).unwrap();
        assert!(source.check_unchanged().is_ok());
        fs::write(&path, b"%PDF-1.7 and more").unwrap();
        assert!(matches!(source.check_unchanged(), Err(Problem::Changed(_))));
        fs::remove_file(&path).unwrap();
        assert!(matches!(source.check_unchanged(), Err(Problem::Changed(_))));
    }
}
