//! Runs ffmpeg and ffprobe, on nothing but the one file they are given.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::problem::{Problem, Result};
use crate::program;

/// How to get ffmpeg on the systems that have a usual way.
const INSTALL: &str = if cfg!(target_os = "macos") {
    "Install it with: brew install ffmpeg"
} else if cfg!(windows) {
    "Install it with: winget install ffmpeg"
} else {
    "Install the package ffmpeg, for example with: sudo apt install ffmpeg"
};
/// Larger frames than any camera makes are refused by the decoders.
const MOST_PIXELS: &str = "150000000";

/// One file that ffmpeg reads, opened as the container that it was seen to be.
#[derive(Debug, Clone)]
pub(super) struct Input {
    path: PathBuf,
    format: &'static str,
}

impl Input {
    pub(super) fn new(path: &Path, format: &'static str) -> Result<Self> {
        // The programs run in the workspace, where a relative path is another.
        let path = std::path::absolute(path).map_err(|source| Problem::Read {
            path: path.to_owned(),
            source,
        })?;
        Ok(Self { path, format })
    }

    /// The options that open the file. The container is named, so that no list
    /// of other files is ever followed, and only files can be opened at all.
    pub(super) fn arguments(&self) -> Vec<OsString> {
        let mut url = OsString::from("file:");
        url.push(&self.path);
        let mut arguments: Vec<OsString> = ["-protocol_whitelist", "file", "-f", self.format]
            .map(OsString::from)
            .into();
        arguments.extend(["-i".into(), url]);
        arguments
    }
}

/// The programs, the directory they work in and the file that they work on.
#[derive(Clone)]
pub(super) struct Ffmpeg<'a> {
    pub(super) directory: PathBuf,
    /// The original, for messages.
    pub(super) path: &'a Path,
    pub(super) threads: usize,
}

/// What a program wrote.
pub(super) struct Said {
    pub(super) output: Vec<u8>,
    pub(super) messages: String,
    /// The time in the result that was reached.
    pub(super) time: Duration,
    /// Whether an encoder refused so few bits, and there is no result.
    pub(super) is_starved: bool,
}

/// What x264 says when the bits are not even enough for the worst quality.
const STARVED: &str = "requested bitrate is too low";

impl Ffmpeg<'_> {
    /// The names of the encoders that this ffmpeg has.
    pub(super) fn encoders(&self) -> Result<Vec<String>> {
        let said = self.run(
            "ffmpeg",
            &["-hide_banner".into(), "-encoders".into()],
            |_| {},
        )?;
        let list = String::from_utf8_lossy(&said.output).into_owned();
        let name = |line: &str| line.split_whitespace().nth(1).map(str::to_owned);
        Ok(list.lines().filter_map(name).collect())
    }

    /// Asks ffprobe for everything about the streams, as JSON.
    pub(super) fn probe(&self, input: &Input) -> Result<Vec<u8>> {
        let mut arguments: Vec<OsString> = [
            "-v",
            "error",
            "-show_streams",
            "-show_format",
            "-show_chapters",
            "-of",
            "json",
        ]
        .map(OsString::from)
        .into();
        arguments.extend(input.arguments());
        Ok(self.run("ffprobe", &arguments, |_| {})?.output)
    }

    /// Runs ffmpeg on inputs and options, and tells `progress` the time in the
    /// result that is reached.
    pub(super) fn encode(
        &self,
        inputs: &[Vec<OsString>],
        options: &[&str],
        progress: impl FnMut(Duration),
    ) -> Result<Said> {
        let mut arguments: Vec<OsString> = [
            "-hide_banner",
            "-nostdin",
            "-y",
            "-v",
            "info",
            "-nostats",
            "-progress",
            "pipe:1",
        ]
        .map(OsString::from)
        .into();
        let threads = self.threads.to_string();
        for input in inputs {
            arguments.extend(["-threads".into(), threads.clone().into()]);
            arguments.extend(["-max_pixels".into(), MOST_PIXELS.into()]);
            arguments.extend(input.iter().cloned());
        }
        arguments.extend(options.iter().map(OsString::from));
        self.run("ffmpeg", &arguments, progress)
    }

    fn run(
        &self,
        program: &'static str,
        arguments: &[OsString],
        mut progress: impl FnMut(Duration),
    ) -> Result<Said> {
        let failed = |reason: String| Problem::Program {
            path: self.path.to_owned(),
            program,
            reason,
        };
        let mut time = Duration::ZERO;
        let ended = program::run(program, arguments, &self.directory, |line| {
            if let Some(reached) = reached(line) {
                time = time.max(reached);
                progress(reached);
            }
        })
        .map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => Problem::Missing(format!(
                "video and audio need {program}, which is not installed. {INSTALL}"
            )),
            _ => failed(error.to_string()),
        })?;
        let is_starved = !ended.status.success() && ended.messages.contains(STARVED);
        if ended.status.success() || is_starved {
            return Ok(Said {
                output: ended.output,
                messages: ended.messages,
                time,
                is_starved,
            });
        }
        Err(failed(ended.cause()))
    }
}

/// Reads a line such as `out_time_us=1500000`.
fn reached(line: &[u8]) -> Option<Duration> {
    let number = line.strip_prefix(b"out_time_us=")?;
    let number = std::str::from_utf8(number).ok()?.trim().parse().ok()?;
    Some(Duration::from_micros(number))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_progress() {
        assert_eq!(
            reached(b"out_time_us=1500000\r"),
            Some(Duration::from_millis(1500))
        );
        for line in [&b"out_time_us=N/A"[..], b"out_time_us=-5", b"frame=3", b""] {
            assert_eq!(reached(line), None);
        }
    }

    #[test]
    fn a_file_is_opened_as_what_it_is() {
        let input = Input::new(Path::new("-i"), "mov").unwrap();
        let arguments = input.arguments();
        assert_eq!(arguments[3], "mov");
        assert!(arguments[5].to_string_lossy().starts_with("file:"));
        assert!(arguments[5].to_string_lossy().ends_with("-i"));
    }
}
