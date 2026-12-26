//! Video and sound, with ffmpeg as the encoder.

mod codec;
mod copy;
mod cover;
mod ffmpeg;
mod film;
mod hdr;
mod levels;
mod plan;
mod probe;
mod sound;

use std::path::Path;
use std::time::Duration;

use crate::fitted::{Fitted, Job};
use crate::metadata::{Metadata, Traces};
use crate::problem::{Problem, Result};
use codec::Encoders;
use ffmpeg::{Ffmpeg, Input};
pub(crate) use plan::Target;
use probe::Media;

/// Everything that the steps for one file share.
#[derive(Clone)]
struct Work<'a> {
    job: Job<'a>,
    ffmpeg: Ffmpeg<'a>,
    input: Input,
    media: Media,
    /// Bytes of the original.
    size: u64,
    target: Target,
}

/// Finds the version of a video or audio file that is closest to it and under
/// the limit. `format` is the container that the file at `path` was seen to be.
pub(crate) fn fit(
    job: &Job,
    path: &Path,
    size: u64,
    format: &'static str,
    target: Target,
) -> Result<Fitted> {
    let ffmpeg = Ffmpeg {
        directory: std::path::absolute(job.workspace.path("")).map_err(|source| {
            Problem::Write {
                path: job.workspace.path(""),
                source,
            }
        })?,
        path: job.path,
        threads: job.threads,
    };
    job.status.show("reading");
    let input = Input::new(path, format)?;
    let answer = ffmpeg.probe(&input)?;
    let media = Media::read(&answer).map_err(|reason| Problem::Unreadable {
        path: job.path.to_owned(),
        reason,
    })?;
    let work = Work {
        job: *job,
        ffmpeg,
        input,
        media,
        size,
        target,
    };
    if job.limit.admits(size)
        && let Some(fitted) = work.copied(format)?
    {
        return Ok(fitted);
    }
    work.check_ending(work.ending())?;
    let encoders = Encoders::choose(&work.ffmpeg, target, work.media.video.is_some())?;
    let mut fitted = job.no_larger(size, |job| {
        let work = Work {
            job: *job,
            ..work.clone()
        };
        if work.media.video.is_some() {
            film::fit(&work, &encoders)
        } else {
            sound::fit(&work, &encoders)
        }
    })?;
    fitted.removed = work.removed();
    fitted.left_out = work.media.left_out(&work.media.main_tracks(), false);
    Ok(fitted)
}

impl Work<'_> {
    /// The ending of a result that is encoded anew.
    fn ending(&self) -> &'static str {
        match (&self.media.video, self.target) {
            (Some(_), _) => "mp4",
            (None, Target::Anywhere) => "m4a",
            (None, Target::Web) => "ogg",
        }
    }

    /// Fails when the user gave another ending, or when the place is taken.
    fn check_ending(&self, ending: &'static str) -> Result<()> {
        let wanted = self.job.destination.extension();
        if wanted.is_some_and(|wanted| wanted != ending) {
            return Err(Problem::Extension {
                path: self.job.path.to_owned(),
                is: ending,
            });
        }
        self.job.destination.check(ending)
    }

    fn removed(&self) -> Traces {
        match self.job.metadata {
            Metadata::Keep => Traces::default(),
            Metadata::Remove => self.media.traces.clone(),
        }
    }

    /// The options that decide what a result tells about its origin.
    fn metadata_options(&self) -> &'static [&'static str] {
        match self.job.metadata {
            Metadata::Keep => &["-map_metadata", "0", "-map_chapters", "-1"],
            Metadata::Remove => &[
                "-map_metadata",
                "-1",
                "-map_chapters",
                "-1",
                "-fflags",
                "+bitexact",
            ],
        }
    }

    /// Shows how far a step is, given how long its result gets.
    fn progress(&self, work: &str, seconds: f64) -> impl FnMut(Duration) {
        let status = self.job.status;
        status.show(work);
        move |time| {
            let share = (time.as_secs_f64() / seconds.max(0.001)).min(1.0);
            status.show(&format!("{work}, {:.0}%", share * 100.0));
        }
    }

    /// How long the file plays, measured when it does not say so or when so few
    /// bytes cannot be true. Measuring reads the whole file.
    fn seconds(&self) -> Result<f64> {
        const FEWEST_BITS: f64 = 20_000.0;
        if let Some(seconds) = self.media.seconds
            && self.size as f64 * 8.0 / seconds > FEWEST_BITS
        {
            return Ok(seconds);
        }
        let options = [
            "-map", "0:v:0?", "-map", "0:a:0?", "-c", "copy", "-f", "null", "-",
        ];
        let said = self
            .ffmpeg
            .encode(&[self.input.arguments()], &options, |_| {})?;
        let seconds = said.time.as_secs_f64();
        if seconds > 0.0 {
            Ok(seconds)
        } else {
            Err(Problem::Unreadable {
                path: self.job.path.to_owned(),
                reason: "it has no duration".to_owned(),
            })
        }
    }

    fn movflags(&self) -> &'static str {
        match self.job.metadata {
            Metadata::Keep => "+faststart+use_metadata_tags",
            Metadata::Remove => "+faststart",
        }
    }
}

fn size_of(path: &Path) -> Result<u64> {
    let failed = |source| Problem::Read {
        path: path.to_owned(),
        source,
    };
    Ok(std::fs::metadata(path).map_err(failed)?.len())
}
