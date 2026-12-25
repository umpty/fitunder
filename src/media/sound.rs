//! Sound, beside a video or on its own.

use super::codec::Encoders;
use super::plan::{LEAST_SOUND, Sound, Target, overhead};
use super::probe::Audio;
use super::{Work, size_of};
use crate::fitted::{Content, Detail, Fitted};
use crate::metadata::Traces;
use crate::problem::{Obstacle, Problem, Result};

/// The part of the limit that a first try aims for.
const AIM: f64 = 0.985;
const MOST_TRIES: usize = 6;

/// Writes a file with nothing but the sound, and returns what became of it.
pub(super) fn encode(
    work: &Work,
    encoders: &Encoders,
    audio: &Audio,
    sound: Sound,
    (file, seconds): (&str, f64),
) -> Result<Detail> {
    let own = match work.target {
        Target::Anywhere => "AAC",
        Target::Web => "Opus",
    };
    // Coding the same thing twice only loses quality.
    let is_fine = audio.codec == own
        && audio.channels <= 2
        && audio.starts_at_once
        && audio.bit_rate.is_some_and(|bits| bits <= sound.bit_rate);
    let map = format!("0:{}", audio.index);
    let mut options = vec!["-map", &map];
    let (bits, channels, samples) = (
        sound.bit_rate.to_string(),
        sound.channels.to_string(),
        sound.sample_rate.to_string(),
    );
    if is_fine {
        options.extend(["-c:a", "copy"]);
    } else {
        options.extend([
            "-c:a",
            encoders.sound(sound.bit_rate),
            "-b:a",
            &bits,
            "-ac",
            &channels,
            "-ar",
            &samples,
            // Silence instead of a gap. The start of this file is taken for
            // that of the video later.
            "-af",
            "aresample=async=1:first_pts=0",
        ]);
    }
    options.extend(work.metadata_options());
    options.push(file);
    let progress = work.progress("encoding the sound", seconds);
    work.ffmpeg
        .encode(&[work.input.arguments()], &options, progress)?;

    let layout = |channels| match channels {
        1 => "mono".to_owned(),
        2 => "stereo".to_owned(),
        _ => format!("{channels} channels"),
    };
    let was = audio
        .bit_rate
        .map_or(String::new(), |bits| format!(" {} kbit/s", bits / 1000));
    let was = format!("{}{was}, {}", audio.codec, layout(audio.channels));
    Ok(if is_fine {
        Detail {
            name: "audio",
            is: format!("{was}, unchanged"),
            was: None,
        }
    } else {
        let is = format!(
            "{own} {} kbit/s, {}",
            sound.bit_rate / 1000,
            layout(sound.channels)
        );
        Detail::new("audio", is, was)
    })
}

/// Finds the best version of a file that has only sound.
pub(super) fn fit(work: &Work, encoders: &Encoders) -> Result<Fitted> {
    let audio = work
        .media
        .audio
        .as_ref()
        .ok_or_else(|| work.impossible(Obstacle::NoRoom))?;
    let seconds = work.seconds()?;
    let limit = work.job.limit.bytes() as f64;
    let extra = overhead(seconds, 0.0, true);
    let floor = extra + seconds * LEAST_SOUND as f64 / 8.0;
    let name = format!("sound.{}", work.ending());
    let mut bits = ((limit * AIM - extra) * 8.0 / seconds).max(0.0);
    let mut caution = 1.0;
    for _ in 0..MOST_TRIES {
        if bits < LEAST_SOUND as f64 {
            break;
        }
        let bit_rate = (bits as u64).min(Sound::best(audio, work.target));
        let sound = Sound::new(bit_rate, audio.channels, work.target);
        let detail = encode(work, encoders, audio, sound, (&name, seconds))?;
        let path = work.job.workspace.path(&name);
        let size = size_of(&path)?;
        if work.job.limit.admits(size) {
            return Ok(Fitted {
                content: Content::File(path),
                extension: work.ending(),
                details: vec![detail],
                removed: Traces::default(),
                left_out: Vec::new(),
                similarity: None,
            });
        }
        // Some encoders have steps, and only a larger change reaches the next.
        caution *= AIM;
        bits = bit_rate as f64 * (limit / size as f64) * caution;
    }
    Err(work.impossible(Obstacle::Floor(floor as u64)))
}

impl Work<'_> {
    pub(super) fn impossible(&self, reason: Obstacle) -> Problem {
        Problem::Impossible {
            path: self.job.path.to_owned(),
            reason,
        }
    }
}
