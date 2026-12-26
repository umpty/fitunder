//! The way of one file from the original to the result.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use crate::destination::{Destination, Place};
use crate::fitted::{Fitted, Job};
use crate::kind::{Kind, PictureKind};
use crate::limit::Limit;
use crate::media::{self, Target};
use crate::metadata::Metadata;
use crate::pdf;
use crate::picture;
use crate::problem::{Problem, Result};
use crate::report::Outcome;
use crate::source::Source;
use crate::status::Status;
use crate::workspace::Workspace;

/// What the user asked for.
#[derive(Debug, Clone)]
pub(crate) struct Request {
    pub(crate) limit: Limit,
    pub(crate) place: Place,
    pub(crate) may_replace: bool,
    pub(crate) metadata: Metadata,
    pub(crate) target: Target,
    pub(crate) threads: usize,
}

/// The name that stands for standard input.
pub(crate) const STANDARD_INPUT: &str = "-";

/// Makes one file fit and puts the result in its place.
pub(crate) fn fit(path: &Path, request: &Request, status: &Status) -> Result<Outcome> {
    let destination = Destination {
        original: path.to_owned(),
        limit: request.limit.clone(),
        place: request.place.clone(),
        may_replace: request.may_replace,
    };
    let is_piped = path == Path::new(STANDARD_INPUT);
    // Look before anything is made, so that a wrong name costs nothing.
    let mut source = if is_piped {
        None
    } else {
        Some(Source::open(path, path)?)
    };
    let workspace = Workspace::create(&destination.directory())?;
    if is_piped {
        status.show("reading");
        source = Some(Source::open(&spool(&workspace)?, path)?);
    }
    let source = source.ok_or_else(|| Problem::NotAFile(path.to_owned()))?;

    let job = Job {
        path,
        limit: &request.limit,
        metadata: request.metadata,
        threads: request.threads,
        destination: &destination,
        status,
        workspace: &workspace,
    };
    let fitted = match source.kind {
        Kind::Picture(kind) => {
            if let Some(extension) = kind.usual_result() {
                destination.check(extension)?;
            }
            let bytes = source.bytes()?;
            if kind == PictureKind::Gif && picture::is_animated(&bytes) {
                media::fit(&job, &source.path, source.size, "gif", request.target)?
            } else {
                let fit = |job: &Job| picture::fit(job, &bytes, kind);
                if picture::is_lossy(&bytes, kind) {
                    job.no_larger(source.size, fit)?
                } else {
                    fit(&job)?
                }
            }
        }
        Kind::Media(format) => media::fit(&job, &source.path, source.size, format, request.target)?,
        Kind::Pdf => pdf::fit(&job, &source.bytes()?)?,
    };
    source.check_unchanged()?;
    status.show("writing");
    publish(fitted, &job, &source)
}

fn publish(fitted: Fitted, job: &Job, source: &Source) -> Result<Outcome> {
    let (content, extension) = (&fitted.content, fitted.extension);
    let (output, size) = job
        .destination
        .publish(content, extension, job.workspace, job.limit)?;
    Ok(Outcome {
        input: job.path.to_owned(),
        output,
        limit: job.limit.bytes(),
        size,
        original_size: source.size,
        details: fitted.details,
        removed: fitted.removed.names(),
        left_out: fitted.left_out,
        similarity: fitted.similarity,
    })
}

/// Copies standard input into a file, because every kind is read more than once.
fn spool(workspace: &Workspace) -> Result<PathBuf> {
    let path = workspace.path("input");
    let mut file = File::create_new(&path).map_err(Problem::Input)?;
    let mut input = io::stdin().lock();
    let mut buffer = vec![0; 1 << 16];
    // On Linux io::copy locks the file while it waits for the pipe, and then a
    // signal could not remove it.
    loop {
        let count = match input.read(&mut buffer) {
            Ok(0) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result.map_err(Problem::Input)?,
        };
        file.write_all(&buffer[..count]).map_err(Problem::Input)?;
    }
}
