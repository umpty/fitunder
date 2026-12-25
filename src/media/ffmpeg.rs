//! Runs ffmpeg and ffprobe, on nothing but the one file they are given.

use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::interrupt;
use crate::problem::{Problem, Result};

/// How to get ffmpeg on the systems that have a usual way.
const INSTALL: &str = if cfg!(target_os = "macos") {
    "Install it with: brew install ffmpeg"
} else if cfg!(windows) {
    "Install it with: winget install ffmpeg"
} else {
    "Install the package ffmpeg, for example with: sudo apt install ffmpeg"
};
/// What is remembered of the messages of a program.
const MOST_MESSAGES: usize = 1 << 16;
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
        let mut child = Command::new(program)
            .args(arguments)
            .current_dir(&self.directory)
            // This one makes ffmpeg write a report where it likes.
            .env_remove("FFREPORT")
            .env("AV_LOG_FORCE_NOCOLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| match error.kind() {
                io::ErrorKind::NotFound => Problem::Missing(format!(
                    "video and audio need {program}, which is not installed. {INSTALL}"
                )),
                _ => failed(error.to_string()),
            })?;
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        interrupt::kill_on_signal(child);

        let (output, messages, time) = std::thread::scope(|scope| {
            let messages = scope.spawn(|| stderr.map_or_else(String::new, last_messages));
            let (mut output, mut last) = (Vec::new(), Duration::ZERO);
            for line in stdout
                .into_iter()
                .flat_map(|out| BufReader::new(out).split(b'\n'))
            {
                let Ok(line) = line else { break };
                if let Some(time) = reached(&line) {
                    last = last.max(time);
                    progress(time);
                }
                output.extend(line);
                output.push(b'\n');
            }
            (output, messages.join().unwrap_or_default(), last)
        });
        let status = interrupt::finished()
            .ok_or_else(|| failed("it was stopped".to_owned()))?
            .wait()
            .map_err(|error| failed(error.to_string()))?;
        let is_starved = !status.success() && messages.contains(STARVED);
        if status.success() || is_starved {
            return Ok(Said {
                output,
                messages,
                time,
                is_starved,
            });
        }
        Err(failed(
            cause(&messages).unwrap_or_else(|| status.to_string()),
        ))
    }
}

/// The line that tells best what went wrong. What follows it is about the
/// consequences.
fn cause(messages: &str) -> Option<String> {
    const SIGNS: [&str; 5] = ["error", "invalid", "not supported", "no space", "denied"];
    let mut lines = messages.lines().filter(|line| !line.trim().is_empty());
    let telling = lines
        .clone()
        .find(|line| {
            let line = line.to_lowercase();
            SIGNS.iter().any(|sign| line.contains(sign))
        });
    telling.or_else(|| lines.next_back()).map(str::to_owned)
}

/// The end of everything that a program writes to stderr.
fn last_messages(mut from: impl Read) -> String {
    let mut messages = Vec::new();
    let mut buffer = [0; 4096];
    while let Ok(count @ 1..) = from.read(&mut buffer) {
        messages.extend(&buffer[..count]);
        if messages.len() > 2 * MOST_MESSAGES {
            messages.drain(..messages.len() - MOST_MESSAGES);
        }
    }
    String::from_utf8_lossy(&messages).into_owned()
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
    fn finds_the_cause_among_the_messages() {
        let messages =
            "Input #0\n[mov] moov atom not found\n[in] Error opening input\nConversion failed!\n";
        assert_eq!(cause(messages).unwrap(), "[in] Error opening input");
        assert_eq!(cause("one\ntwo\n\n").unwrap(), "two");
        assert_eq!(cause("\n"), None);
    }

    #[test]
    fn keeps_the_end_of_long_messages() {
        let text = "x".repeat(5 * MOST_MESSAGES) + "end";
        let kept = last_messages(text.as_bytes());
        assert!(kept.ends_with("end") && kept.len() <= 2 * MOST_MESSAGES + 4096);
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
