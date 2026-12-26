//! HEIC and AVIF photos, which need a decoder that this program does not have.

use std::ffi::OsString;
use std::fs;
use std::io;

use crate::fitted::Job;
use crate::problem::{Problem, Result};
use crate::program;

const INPUT: &str = "photo.heic";
const OUTPUT: &str = "photo.png";

/// The programs that can do it. The first one is a part of macOS, and the
/// others are the new and the old name of the one of libheif.
const PROGRAMS: &[(&str, &[&str])] = &[
    #[cfg(target_os = "macos")]
    ("sips", &["-s", "format", "png", INPUT, "--out", OUTPUT]),
    ("heif-dec", &[INPUT, OUTPUT]),
    ("heif-convert", &[INPUT, OUTPUT]),
];

/// Turns a photo into a PNG file with upright pixels.
pub(super) fn to_png(job: &Job, file: &[u8]) -> Result<Vec<u8>> {
    // A name of our own can be no option, and its ending tells the format.
    let input = job.workspace.path(INPUT);
    fs::write(&input, file).map_err(|source| Problem::Write {
        path: input,
        source,
    })?;
    let directory = job.workspace.path("");
    let output = job.workspace.path(OUTPUT);
    for &(program, arguments) in PROGRAMS {
        let arguments: Vec<OsString> = arguments.iter().map(OsString::from).collect();
        let failed = |reason| Problem::Program {
            path: job.path.to_owned(),
            program,
            reason,
        };
        let ended = match program::run(program, &arguments, &directory, |_| {}) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            result => result.map_err(|error| failed(error.to_string()))?,
        };
        if !ended.status.success() || !output.exists() {
            return Err(failed(ended.cause()));
        }
        return fs::read(&output).map_err(|error| failed(error.to_string()));
    }
    Err(Problem::Missing(
        "HEIC and AVIF images need heif-dec, which is not installed. It is in the package \
         libheif-examples, libheif-tools or libheif"
            .to_owned(),
    ))
}
