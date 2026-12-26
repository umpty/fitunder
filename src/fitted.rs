//! What is asked for one file, and what comes out.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::destination::Destination;
use crate::limit::Limit;
use crate::metadata::{Metadata, Traces};
use crate::problem::Problem;
use crate::status::Status;
use crate::workspace::Workspace;

/// Everything that decides about the result for one file.
#[derive(Clone, Copy)]
pub(crate) struct Job<'a> {
    /// The file, as the user named it.
    pub(crate) path: &'a Path,
    pub(crate) limit: &'a Limit,
    pub(crate) metadata: Metadata,
    pub(crate) threads: usize,
    pub(crate) destination: &'a Destination,
    pub(crate) status: &'a Status,
    pub(crate) workspace: &'a Workspace,
}

impl Job<'_> {
    /// Makes a result that is no larger than an original of `size` bytes, when
    /// that is possible and the limit allows more.
    pub(crate) fn no_larger<T>(
        &self,
        size: u64,
        make: impl Fn(&Job) -> Result<T, Problem>,
    ) -> Result<T, Problem> {
        if self.limit.admits(size) {
            let limit = Limit::of(size + 1);
            let result = make(&Job {
                limit: &limit,
                ..*self
            });
            if !matches!(result, Err(Problem::Impossible { .. })) {
                return result;
            }
        }
        make(self)
    }
}

/// A result that is under the limit but not at its place yet.
#[derive(Debug)]
pub(crate) struct Fitted {
    pub(crate) content: Content,
    pub(crate) extension: &'static str,
    pub(crate) details: Vec<Detail>,
    pub(crate) removed: Traces,
    /// Parts of the original that the result does not have.
    pub(crate) left_out: Vec<String>,
    /// The structural similarity with the original, when pixels were changed.
    pub(crate) similarity: Option<f64>,
}

#[derive(Debug)]
pub(crate) enum Content {
    Bytes(Vec<u8>),
    /// A file in the workspace.
    File(PathBuf),
}

impl Content {
    pub(crate) fn size(&self) -> io::Result<u64> {
        Ok(match self {
            Self::Bytes(bytes) => bytes.len() as u64,
            Self::File(path) => fs::metadata(path)?.len(),
        })
    }
}

/// What became of one part of the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Detail {
    pub(crate) name: &'static str,
    pub(crate) is: String,
    /// What it was, when that is different.
    pub(crate) was: Option<String>,
}

impl Detail {
    pub(crate) fn new(name: &'static str, is: String, was: String) -> Self {
        Self {
            name,
            was: (is != was).then_some(was),
            is,
        }
    }
}
