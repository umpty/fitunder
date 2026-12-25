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

/// The block that tells about the photo, found by how it starts.
pub(super) fn exif(file: &[u8]) -> Option<&[u8]> {
    const START: &[u8] = b"Exif\0\0";
    /// What cameras write is much smaller.
    const LONGEST: usize = 1 << 17;
    let is_start = |part: &[u8]| {
        part.starts_with(START) && (part.ends_with(b"II*\0") || part.ends_with(b"MM\0*"))
    };
    let start = file.windows(START.len() + 4).position(is_start)? + START.len();
    Some(&file[start..file.len().min(start + LONGEST)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_block_in_a_photo() {
        assert_eq!(exif(b"....Exif\0\0MM\0*rest"), Some(&b"MM\0*rest"[..]));
        assert_eq!(exif(b"Exif\0\0but nothing"), None);
        assert_eq!(exif(b""), None);
    }
}
