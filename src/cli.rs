//! The command line: arguments in, output and exit code out.

use std::fmt::Display;
use std::io::{self, IsTerminal, Write};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{CommandFactory, Parser};

use crate::destination::Place;
use crate::fit::{Request, STANDARD_INPUT, fit};
use crate::interrupt;
use crate::limit::Limit;
use crate::media::Target;
use crate::metadata::Metadata;
use crate::report;
use crate::status::Status;
use crate::text::escape;

const WRONG_USAGE: u8 = 2;
const MOST_THREADS: i64 = 256;

const HELP: &str = "\
10MB is ten million bytes and 10MiB a little more. When a file cannot get under
the limit there is no result, and a message says why.

Location, dates, device, author and descriptions are left out, and the output
names what was there and, as kept, what still tells something. Orientation and
colours stay right.

A video or sound that fits already is copied and not encoded again. PDFs keep
everything but the quality of their images, and signed or encrypted ones are not
changed.

With --json every line is one file:
  input          the file
  output         the result
  limit          the size in bytes that the result is under
  size           bytes of the result
  original_size  bytes of the file
  details        what became of each part: part, is and was. was is null when
                 nothing changed
  removed        the kinds of metadata that were left out
  left_out       parts of the file that the result does not have
  ssim           similarity with the original from 0 to 1, or null when no
                 pixel changed
or, when it failed:
  input          the file
  error          what went wrong
  impossible     whether the limit is too small, and nothing else is wrong

Exit codes:
  0    every file has a result under the limit
  1    a file could not be read or written, or cannot fit
  2    wrong usage
  130  stopped by Ctrl-C
  143  stopped by a termination signal

Examples:
  fitunder 10MB clip.mov
  fitunder 25MB --mail holiday.mov scan.pdf
  fitunder 500KB --output small.jpg photo.heic";

/// Makes a video, image, audio file or PDF fit under a size limit, with the best quality that fits
#[expect(
    clippy::struct_excessive_bools,
    reason = "each one is an option of its own"
)]
#[derive(Debug, Parser)]
#[command(name = "fitunder", version, after_help = HELP, max_term_width = 80)]
struct Cli {
    /// The size that every result stays under, such as 10MB, 500KB or 8MiB
    #[arg(required = true)]
    limit: Option<Limit>,
    /// The files, which are never changed. - reads standard input
    #[arg(value_name = "FILE", required = true)]
    files: Vec<PathBuf>,
    /// Write the result here. - writes to standard output [default: next to the
    /// original, as in clip-under-10MB.mp4]
    #[arg(long, short, value_name = "FILE")]
    output: Option<PathBuf>,
    /// Replace a file that has the name of the result
    #[arg(long)]
    overwrite: bool,
    /// Count the limit for the whole mail, in which an attachment takes 37
    /// percent more
    #[arg(long)]
    mail: bool,
    /// Where a video or audio file has to play
    #[arg(long = "for", value_name = "PLACE", value_enum, default_value_t = Target::Anywhere)]
    target: Target,
    /// Keep the location, dates, names and other metadata
    #[arg(long)]
    keep_metadata: bool,
    /// Processors to use, by default all
    #[arg(long, value_name = "NUMBER", value_parser = clap::value_parser!(u16).range(1..=MOST_THREADS))]
    threads: Option<u16>,
    /// Write one JSON object per file
    #[arg(long)]
    json: bool,
    /// Write only errors to stderr
    #[arg(long, short)]
    quiet: bool,
    /// Print the completion script for a shell
    #[arg(long, value_name = "SHELL", exclusive = true)]
    completions: Option<clap_complete::Shell>,
    /// Print the manual page
    #[arg(long, exclusive = true)]
    man: bool,
}

/// Runs the program with the arguments of the process.
pub fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => return explain(&error),
    };
    let result = if let Some(shell) = cli.completions {
        print(&completions(shell))
    } else if cli.man {
        manual().and_then(|page| print(&page))
    } else {
        return match request(&cli) {
            Ok(request) => run(&cli, &request),
            Err(error) => explain(&error),
        };
    };
    finish(result, ExitCode::SUCCESS)
}

/// Prints help and version to stdout, and wrong usage to stderr with the usage
/// line, which the parser leaves out for some errors.
fn explain(error: &clap::Error) -> ExitCode {
    let message = error.to_string();
    if !error.use_stderr() {
        return finish(print(message.as_bytes()), ExitCode::SUCCESS);
    }
    let mut stderr = io::stderr();
    let _ = stderr.write_all(message.as_bytes());
    if !message.contains("Usage: ") {
        let _ = writeln!(stderr, "\n{}", Cli::command().render_usage());
    }
    ExitCode::from(WRONG_USAGE)
}

/// Writes a message to stderr. There is nowhere to report a failure to do so.
fn complain(message: &impl Display) {
    let _ = writeln!(io::stderr(), "fitunder: {message}");
}

fn print(content: &[u8]) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(content)?;
    out.flush()
}

/// The exit code after writing. A closed pipe is the end of the output.
fn finish(result: io::Result<()>, code: ExitCode) -> ExitCode {
    match result {
        Err(error) if error.kind() != io::ErrorKind::BrokenPipe => {
            complain(&format!("cannot write the output: {error}"));
            ExitCode::FAILURE
        }
        _ => code,
    }
}

fn completions(shell: clap_complete::Shell) -> Vec<u8> {
    let mut script = Vec::new();
    clap_complete::generate(shell, &mut Cli::command(), "fitunder", &mut script);
    script
}

fn manual() -> io::Result<Vec<u8>> {
    let mut page = Vec::new();
    clap_mangen::Man::new(Cli::command()).render(&mut page)?;
    Ok(page)
}

/// Checks what the parser cannot, and turns the arguments into a request.
fn request(cli: &Cli) -> Result<Request, clap::Error> {
    let wrong =
        |message: &str| Cli::command().error(clap::error::ErrorKind::ArgumentConflict, message);
    let Some(limit) = &cli.limit else {
        return Err(wrong("a limit is missing"));
    };
    let reads_input = cli
        .files
        .iter()
        .any(|file| file == Path::new(STANDARD_INPUT));
    let place = match &cli.output {
        None if reads_input => {
            return Err(wrong("standard input needs --output for the result"));
        }
        None => Place::Beside,
        Some(_) if cli.files.len() > 1 => {
            return Err(wrong("--output takes the result of one file"));
        }
        Some(path) if path == Path::new(STANDARD_INPUT) => {
            if io::stdout().is_terminal() {
                return Err(wrong("the result is not written to a terminal"));
            }
            if cli.json {
                return Err(wrong(
                    "--json and the result cannot both go to standard output",
                ));
            }
            Place::StandardOutput
        }
        Some(path) => Place::Named(path.clone()),
    };
    let threads = cli.threads.map_or_else(
        || std::thread::available_parallelism().map_or(1, NonZeroUsize::get),
        usize::from,
    );
    Ok(Request {
        limit: if cli.mail {
            limit.within_mail()
        } else {
            limit.clone()
        },
        place,
        may_replace: cli.overwrite,
        metadata: if cli.keep_metadata {
            Metadata::Keep
        } else {
            Metadata::Remove
        },
        target: cli.target,
        threads,
    })
}

fn run(cli: &Cli, request: &Request) -> ExitCode {
    if let Err(error) = interrupt::watch() {
        complain(&format!("cannot watch for signals: {error}"));
        return ExitCode::FAILURE;
    }
    let mut code = ExitCode::SUCCESS;
    for file in &cli.files {
        let status = Status::start(&escape(file), !cli.quiet);
        let result = fit(file, request, &status);
        drop(status);
        let line = match &result {
            Ok(_) if request.place == Place::StandardOutput => continue,
            Ok(outcome) if cli.json => outcome.json(),
            Ok(outcome) => outcome.text(),
            Err(problem) => {
                complain(problem);
                code = ExitCode::FAILURE;
                if !cli.json {
                    continue;
                }
                report::failure(file, problem)
            }
        };
        match print(line.as_bytes()) {
            // Nobody reads the report, but the files are still wanted.
            Err(error) if error.kind() != io::ErrorKind::BrokenPipe => {
                return finish(Err(error), ExitCode::FAILURE);
            }
            _ => {}
        }
    }
    code
}
