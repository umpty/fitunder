//! Runs another program to its end, or to that of this one.

use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};

use crate::interrupt;

/// What is remembered of the messages of a program.
const MOST_MESSAGES: usize = 1 << 16;

/// What a program left when it ended.
pub(crate) struct Ended {
    pub(crate) status: ExitStatus,
    pub(crate) output: Vec<u8>,
    pub(crate) messages: String,
}

impl Ended {
    /// The line that tells best what went wrong. What follows it is about the
    /// consequences.
    pub(crate) fn cause(&self) -> String {
        cause(&self.messages).unwrap_or_else(|| self.status.to_string())
    }
}

/// Runs a program in a directory, without input. `line` sees every line that it
/// writes to its output.
pub(crate) fn run(
    program: &str,
    arguments: &[OsString],
    directory: &Path,
    mut line: impl FnMut(&[u8]),
) -> io::Result<Ended> {
    let mut command = Command::new(program);
    command
        .args(arguments)
        .current_dir(directory)
        // This one makes ffmpeg write a report where it likes.
        .env_remove("FFREPORT")
        .env("AV_LOG_FORCE_NOCOLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let (stdout, stderr) = interrupt::start(&mut command)?;
    let (output, messages) = std::thread::scope(|scope| {
        let messages = scope.spawn(|| stderr.map_or_else(String::new, last_messages));
        let mut output = Vec::new();
        let lines = stdout
            .into_iter()
            .flat_map(|out| BufReader::new(out).split(b'\n'));
        for text in lines {
            let Ok(text) = text else { break };
            line(&text);
            output.extend(text);
            output.push(b'\n');
        }
        (output, messages.join().unwrap_or_default())
    });
    Ok(Ended {
        status: interrupt::wait()?,
        output,
        messages,
    })
}

fn cause(messages: &str) -> Option<String> {
    const SIGNS: [&str; 5] = ["error", "invalid", "not supported", "no space", "denied"];
    let mut lines = messages.lines().filter(|line| !line.trim().is_empty());
    let telling = lines.clone().find(|line| {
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
