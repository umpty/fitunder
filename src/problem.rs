//! What can go wrong with one file.

use std::io;
use std::path::PathBuf;

use crate::text::{escape, escape_text, size};

/// Why one file has no result.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Problem {
    #[error("cannot read {}: {source}", escape(.path))]
    Read { path: PathBuf, source: io::Error },
    #[error("cannot read standard input: {0}")]
    Input(io::Error),
    #[error("cannot write to standard output: {0}")]
    Output(io::Error),
    #[error("cannot write {}: {source}", escape(.path))]
    Write { path: PathBuf, source: io::Error },
    #[error("{} is not a file", escape(.0))]
    NotAFile(PathBuf),
    #[error("{} is empty", escape(.0))]
    Empty(PathBuf),
    #[error("{} is not a video, image, audio file or PDF that fitunder knows", escape(.0))]
    Unknown(PathBuf),
    #[error("{} changed while it was being read", escape(.0))]
    Changed(PathBuf),
    #[error("{} exists already. --overwrite replaces it, --output names another file", escape(.0))]
    Exists(PathBuf),
    #[error("{} is the original, which is never replaced. --output has to name another file", escape(.0))]
    Original(PathBuf),
    #[error("{} is damaged or not supported: {}", escape(.path), escape_text(.reason))]
    Unreadable { path: PathBuf, reason: String },
    #[error("{} cannot fit: {reason}", escape(.path))]
    Impossible { path: PathBuf, reason: Obstacle },
    #[error("{} is {what}, which fitunder does not take", escape(.path))]
    Unsupported { path: PathBuf, what: String },
    #[error("the result for {} is a .{is} file, so --output needs a name with this ending", escape(.path))]
    Extension { path: PathBuf, is: &'static str },
    #[error("{0}")]
    Missing(String),
    #[error("{program} failed on {}: {}", escape(.path), escape_text(.reason))]
    Program {
        path: PathBuf,
        program: &'static str,
        reason: String,
    },
}

/// What stands between a file and its limit.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Obstacle {
    #[error("the smallest version that is still of use takes {}", size(*.0))]
    Floor(u64),
    #[error("the smallest version takes {}, because it has {images} in a format that fitunder cannot make smaller", size(*.smallest))]
    Stuck { smallest: u64, images: String },
    #[error("the limit leaves no room for a version that is still of use")]
    NoRoom,
}

/// The result of taking care of one file.
pub(crate) type Result<T> = std::result::Result<T, Problem>;
