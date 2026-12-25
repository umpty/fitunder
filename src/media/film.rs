//! Video: the size and pace that look best at the bits there are, by trying.

use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;

use super::codec::{Codec, Encoders, Rate};
use super::plan::{LEAST_SOUND, Shape, Sizes, Sound, overhead, slower};
use super::probe::{Light, Video};
use super::{Work, hdr, size_of, sound};
use crate::bracket::{Bracket, climb};
use crate::fitted::{Content, Detail, Fitted};
use crate::metadata::Traces;
use crate::problem::{Obstacle, Problem, Result};

/// The part of the limit that a try aims for, and the part that is enough.
const AIM: f64 = 0.985;
const ENOUGH: f64 = 0.97;
/// The part that is enough after some tries, because each one takes time.
const NEARLY_ENOUGH: f64 = 0.9;
const MOST_TRIES: usize = 8;
/// Fewer bits per second than this make no video.
const LEAST_VIDEO: f64 = 6_000.0;
/// More than this changes nothing, and the AV1 encoder of SVT refuses it.
const MOST_VIDEO: f64 = 1e8;
/// Pixels in the samples that versions are compared by, over all pictures.
const SAMPLE_PIXELS: f64 = 3e8;
const LONGEST_SAMPLE: f64 = 10.0;
/// From how many places of the video the samples are.
const PLACES: usize = 3;
/// The samples have at most this many rows, or twice those of the first guess.
/// Fewer pixels make longer samples, which tell more about the bits needed.
const SAMPLE_ROWS: u32 = 720;
/// What twice the bits are worth in decibels of similarity, to compare
/// versions that did not get exactly the same size.
const WORTH_OF_DOUBLE: f64 = 1.5;

/// What a step to a larger size is worth in decibels. Every piece of the samples
/// starts with a whole picture, which costs large sizes more than it does in the
/// whole video.
const WORTH_OF_SIZE: f64 = 0.1;
/// What motion is worth in decibels, because the similarity of single pictures
/// does not tell how they follow each other. Films have this many per second.
const SMOOTH: f64 = 23.0;
const WORTH_OF_PACE: f64 = 0.3;
const WORTH_OF_SMOOTH: f64 = 1.0;

const TABLE: &str = "colours.cube";
const SAMPLE: &str = "sample.nut";
const TRY: &str = "try.mp4";
const SOUND: &str = "sound.mp4";
const NEXT: &str = "next.mp4";
const BEST: &str = "best.mp4";

/// Finds the best version of a video.
pub(super) fn fit(work: &Work, encoders: &Encoders) -> Result<Fitted> {
    let video = work
        .media
        .video
        .as_ref()
        .ok_or_else(|| work.impossible(Obstacle::NoRoom))?;
    if video.needs_dolby {
        return Err(Problem::Unsupported {
            path: work.job.path.to_owned(),
            what: "a Dolby Vision video without ordinary colours".to_owned(),
        });
    }
    if video.light != Light::Standard {
        let table = work.job.workspace.path(TABLE);
        fs::write(&table, hdr::table(video.light)).map_err(|source| Problem::Write {
            path: table,
            source,
        })?;
    }
    let seconds = work.seconds()?;
    let mut film = Film {
        work,
        video,
        encoders,
        seconds,
        has_sound: false,
        rest: 0.0,
    };
    let audio = film.sound()?;
    let sizes = Sizes::new(video, encoders.video.least_side());
    let (shape, sample) = film.choose(&sizes)?;
    let shape = film.encode(shape, &sample)?;

    let similarity = film.similarity(&sample)?;
    let range = if video.light == Light::Standard {
        ""
    } else {
        " HDR"
    };
    let text = |codec: &str, (width, height): (u32, u32), rate: f64, range: &str| {
        let rate = (rate * 100.0).round() / 100.0;
        format!("{codec}{range} {width}x{height}, {rate} fps")
    };
    let detail = Detail::new(
        "video",
        text(
            encoders.video.name(),
            (shape.width, shape.height),
            shape.rate,
            "",
        ),
        text(&video.codec, video.size, video.rate, range),
    );
    Ok(Fitted {
        content: Content::File(work.job.workspace.path(BEST)),
        extension: work.ending(),
        details: std::iter::once(detail).chain(audio).collect(),
        removed: Traces::default(),
        left_out: Vec::new(),
        similarity: Some(similarity),
    })
}

/// The arguments that open one input.
type Input = Vec<OsString>;

struct Film<'a> {
    work: &'a Work<'a>,
    video: &'a Video,
    encoders: &'a Encoders,
    seconds: f64,
    has_sound: bool,
    /// Bytes of everything but the pictures.
    rest: f64,
}

/// Pieces of the video, as close to the original as an ordinary screen shows it.
struct Sample {
    shape: Shape,
    /// Where the pieces start and how long each is.
    starts: Vec<f64>,
    length: f64,
}

impl Sample {
    fn seconds(&self) -> f64 {
        self.starts.len() as f64 * self.length
    }
}

impl Film<'_> {
    fn limit(&self) -> f64 {
        self.work.job.limit.bytes() as f64
    }

    /// Bits per second for the pictures.
    fn bits(&self) -> f64 {
        (self.limit() * AIM - self.rest) * 8.0 / self.seconds
    }

    /// Encodes the sound first, so that the video gets exactly what is left.
    fn sound(&mut self) -> Result<Option<Detail>> {
        let rate = self.video.rate.min(60.0);
        let audio = self.work.media.audio.as_ref();
        self.rest = overhead(self.seconds, rate, audio.is_some());
        let least = if audio.is_some() {
            LEAST_SOUND as f64
        } else {
            0.0
        };
        if self.bits() < LEAST_VIDEO + least {
            // Fewer pictures need less space around them.
            self.rest = overhead(self.seconds, rate.min(5.0), audio.is_some());
        }
        if self.bits() < LEAST_VIDEO + least {
            let floor = self.rest + (LEAST_VIDEO + least) * self.seconds / 8.0;
            return Err(self.work.impossible(Obstacle::Floor((floor / AIM) as u64)));
        }
        let Some(audio) = audio else {
            return Ok(None);
        };
        let sound = Sound::beside_video(self.bits(), audio, self.work.target);
        let detail = sound::encode(
            self.work,
            self.encoders,
            audio,
            sound,
            (SOUND, self.seconds),
        )?;
        self.rest += size_of(&self.work.job.workspace.path(SOUND))? as f64;
        self.has_sound = true;
        Ok(Some(detail))
    }

    /// The filters from the original to a shape, for the input with a number.
    fn filters(&self, input: usize, shape: Shape) -> String {
        let video = self.video;
        let is_gif = video.codec == "GIF";
        let mut filters = Vec::new();
        if is_gif {
            // What is transparent has any colour, and white looks intended. The
            // filter drawbox would crash ffmpeg 5.1 here.
            filters.push(format!(
                "split[over{input}][under{input}];\
                 [under{input}]lutrgb=r=255:g=255:b=255:a=255[white{input}];\
                 [white{input}][over{input}]overlay=format=auto"
            ));
        }
        if video.is_interlaced {
            filters.push("bwdif=mode=send_frame:deint=interlaced".to_owned());
        }
        if shape.rate < video.rate * 0.99 {
            filters.push(format!("fps={}", shape.rate));
        }
        let size = format!("{}:{}", shape.width, shape.height);
        let scale = format!("scale={size}:flags=lanczos");
        let tags = |space: &str| {
            format!(
                "setparams=range=tv:color_primaries={space}:color_trc={space}:colorspace={space}"
            )
        };
        let is_large = video.size.0.min(video.size.1) >= 720;
        filters.extend(match video.light {
            Light::Standard if video.has_colour_space && !video.is_rgb => {
                vec![format!("{scale}:out_range=tv"), "format=yuv420p".to_owned()]
            }
            // A player guesses by the size of the result, and that may be another.
            Light::Standard if is_large || video.is_rgb => vec![
                // Naming the colours costs time, and only palettes need it.
                format!(
                    "{scale}:out_range=tv{}",
                    if video.is_rgb {
                        ":out_color_matrix=bt709"
                    } else {
                        ""
                    }
                ),
                "format=yuv420p".to_owned(),
                tags("bt709"),
            ],
            Light::Standard => vec![
                format!("{scale}:out_range=tv"),
                "format=yuv420p".to_owned(),
                tags("smpte170m"),
            ],
            Light::Pq | Light::Hlg => vec![
                format!("{scale}:in_color_matrix=bt2020:out_range=pc"),
                "format=gbrp16le".to_owned(),
                format!("lut3d=file={TABLE}:interp=tetrahedral"),
                "scale=out_color_matrix=bt709:out_range=tv".to_owned(),
                "format=yuv420p".to_owned(),
                tags("bt709"),
            ],
        });
        filters.push("setsar=1".to_owned());
        format!("[{input}:{}]{}", video.index, filters.join(","))
    }

    /// Half the pictures per second, as long as enough of them are left.
    fn slower(&self, shape: Shape) -> Option<Shape> {
        const FEWEST: f64 = 4.0;
        slower(shape).filter(|shape| shape.rate * self.seconds >= FEWEST)
    }

    /// Finds the best shape by encoding pieces of the video in several.
    fn choose(&self, sizes: &Sizes) -> Result<(Shape, Sample)> {
        let bits = self.bits().clamp(LEAST_VIDEO, MOST_VIDEO);
        let first = sizes.first_step(bits);
        let rows = |step: u32| {
            sizes
                .shape(step)
                .map_or(0, |shape| shape.width.min(shape.height))
        };
        let most_rows = SAMPLE_ROWS.max(2 * rows(first));
        let mut largest = 0;
        while largest + 1 < first && rows(largest) > most_rows {
            largest += 1;
        }
        let shape = sizes
            .shape(largest)
            .ok_or_else(|| self.work.impossible(Obstacle::NoRoom))?;
        let sample = self.sample(shape)?;

        let score = |shape: Shape| self.score(shape, &sample, bits);
        let mut best = (f64::NEG_INFINITY, shape);
        let mut best_worth = f64::NEG_INFINITY;
        climb(largest..=sizes.last_step(), first, |step| {
            let Some(shape) = sizes.shape(step) else {
                return Ok(None);
            };
            let score = score(shape)?;
            let worth = score - WORTH_OF_SIZE * f64::from(step);
            if worth > best_worth {
                best_worth = worth;
                best = (score, shape);
            }
            Ok(worth.is_finite().then_some(worth))
        })?;
        while let Some(shape) = self.slower(best.1) {
            let score = score(shape)?;
            let least_gain = if shape.rate < SMOOTH {
                WORTH_OF_SMOOTH
            } else {
                WORTH_OF_PACE
            };
            if score < best.0 + least_gain {
                break;
            }
            best = (score, shape);
        }
        Ok((best.1, sample))
    }

    /// Cuts pieces out of the video, spread over all of it.
    fn sample(&self, shape: Shape) -> Result<Sample> {
        let pixels = f64::from(shape.width) * f64::from(shape.height);
        let total = (SAMPLE_PIXELS / pixels / shape.rate).clamp(1.0, LONGEST_SAMPLE);
        let (starts, length) = if self.seconds <= total * 1.5 {
            (vec![0.0], self.seconds)
        } else {
            let length = total / PLACES as f64;
            let place = |index| (index as f64 + 0.5) / PLACES as f64 * self.seconds - length / 2.0;
            ((0..PLACES).map(place).collect(), length)
        };
        let sample = Sample {
            shape,
            starts,
            length,
        };
        let count = sample.starts.len();
        let mut filters: Vec<String> = (0..count)
            .map(|input| format!("{}[piece{input}]", self.filters(input, shape)))
            .collect();
        let pieces: Vec<String> = (0..count).map(|input| format!("[piece{input}]")).collect();
        filters.push(format!("{}concat=n={count}[v]", pieces.concat()));
        let filters = filters.join(";");
        let mut options = vec![
            "-filter_complex",
            &filters,
            "-map",
            "[v]",
            "-fps_mode",
            "vfr",
        ];
        options.extend(self.encoders.sample);
        options.push(SAMPLE);
        let inputs = pieces_of(&sample, &self.work.input.arguments());
        let progress = self.work.progress("taking samples", sample.seconds());
        self.work.ffmpeg.encode(&inputs, &options, progress)?;
        Ok(sample)
    }

    /// How a shape looks at this many bits per second, in decibels.
    fn score(&self, shape: Shape, sample: &Sample, bits: f64) -> Result<f64> {
        let Some(spent) = self.try_sample(shape, sample, Rate::Average(bits))? else {
            return Ok(f64::NEG_INFINITY);
        };
        let similarity = self.compare(
            &[SAMPLE, TRY].map(|name| vec!["-i".into(), name.into()]),
            &["[0:v]null".to_owned()],
            sample.shape,
        )?;
        let decibels = -10.0 * (1.0 - similarity).max(1e-6).log10();
        Ok(decibels - WORTH_OF_DOUBLE * (spent / bits).max(0.01).log2())
    }

    /// Encodes the samples in a shape and returns the bits per second.
    fn try_sample(&self, shape: Shape, sample: &Sample, rate: Rate) -> Result<Option<f64>> {
        let pace = if shape.rate < sample.shape.rate {
            format!("fps={},", shape.rate)
        } else {
            String::new()
        };
        let filters = format!("{pace}scale={}:{}:flags=lanczos", shape.width, shape.height);
        let pictures = sample.seconds() * shape.rate;
        let mut options: Vec<String> = ["-map", "0:v", "-vf", &filters].map(str::to_owned).into();
        options.extend(
            self.encoders
                .video
                .options(rate, shape, pictures, self.work.job.threads),
        );
        options.push(TRY.to_owned());
        let options: Vec<&str> = options.iter().map(String::as_str).collect();
        let work = format!(
            "trying {}x{} at {:.3} fps",
            shape.width, shape.height, shape.rate
        );
        let progress = self.work.progress(&work, sample.seconds());
        let input = vec!["-i".into(), SAMPLE.into()];
        let said = self.work.ffmpeg.encode(&[input], &options, progress)?;
        let seconds = said.time.as_secs_f64().max(0.04);
        let size = size_of(&self.work.job.workspace.path(TRY))? as f64;
        Ok((!said.is_starved).then_some(size * 8.0 / seconds))
    }

    /// The average similarity of versions with their originals. The inputs are
    /// all originals, which go through `filters`, and then all versions.
    fn compare(&self, inputs: &[Input], filters: &[String], shape: Shape) -> Result<f64> {
        let count = filters.len();
        // A version may start a moment late by rounding, and must not be
        // compared with the picture before.
        let early = 0.25 / shape.rate;
        let mut graph = Vec::new();
        let mut options = Vec::new();
        for (index, original) in filters.iter().enumerate() {
            graph.push(format!("{original}[original{index}]"));
            graph.push(format!(
                "[{}:v]setpts=PTS-{early:.6}/TB,scale={}:{}:flags=bicubic,format=yuv420p,setsar=1[seen{index}]",
                count + index,
                shape.width,
                shape.height
            ));
            graph.push(format!(
                "[original{index}][seen{index}]ssim[compared{index}]"
            ));
            options.extend(["-map".to_owned(), format!("[compared{index}]")]);
        }
        let graph = graph.join(";");
        let mut arguments = vec!["-filter_complex", &graph];
        arguments.extend(options.iter().map(String::as_str));
        arguments.extend(["-f", "null", "-"]);
        let said = self.work.ffmpeg.encode(inputs, &arguments, |_| {})?;
        similarity(&said.messages).ok_or_else(|| Problem::Program {
            path: self.work.job.path.to_owned(),
            program: "ffmpeg",
            reason: "it did not tell the similarity".to_owned(),
        })
    }

    /// The similarity of the whole result, in the shape of the samples.
    fn similarity(&self, sample: &Sample) -> Result<f64> {
        let sample = &Sample {
            shape: sample.shape,
            starts: vec![0.0],
            length: self.seconds,
        };
        self.work.job.status.show("measuring");
        let mut inputs = pieces_of(sample, &self.work.input.arguments());
        let filters: Vec<String> = (0..inputs.len())
            .map(|input| self.filters(input, sample.shape))
            .collect();
        inputs.extend(pieces_of(sample, &["-i".into(), BEST.into()]));
        self.compare(&inputs, &filters, sample.shape)
    }

    /// Encodes the whole video, smaller when the codec cannot get it under the
    /// limit in this shape.
    fn encode(&self, shape: Shape, sample: &Sample) -> Result<Shape> {
        let least = self.encoders.video.least_side().max(32);
        let mut shape = shape;
        loop {
            let smallest = match self.encoders.video {
                Codec::H264 => self.two_passes(shape, sample)?,
                Codec::Svt | Codec::Aom => self.steps(shape, sample)?,
            };
            let Some(smallest) = smallest else {
                return Ok(shape);
            };
            let even = |side: u32| (side / 3).max(1) * 2;
            let next = Shape {
                width: even(shape.width),
                height: even(shape.height),
                rate: shape.rate,
            };
            if next.width.min(next.height) < least {
                // The encoder may have refused every time, and then there is no size.
                let is_known = smallest < u64::MAX;
                return Err(self.work.impossible(if is_known {
                    Obstacle::Floor(smallest)
                } else {
                    Obstacle::NoRoom
                }));
            }
            shape = self.slower(next).unwrap_or(next);
        }
    }

    /// Two passes, repeated until the result is under the limit and close to it.
    /// Returns the smallest size when that never happened.
    fn two_passes(&self, shape: Shape, sample: &Sample) -> Result<Option<u64>> {
        if self.finest(shape, sample)? {
            return Ok(None);
        }
        let mut bits = self.bits().max(LEAST_VIDEO);
        if self.pass(shape, Rate::First(bits), "analysing")?.is_none() {
            return Ok(Some(u64::MAX));
        }
        let mut tries = Tries::default();
        let mut bracket = Bracket::default();
        for attempt in 0..MOST_TRIES {
            let Some(size) = self.pass(shape, Rate::Second(bits), "encoding")? else {
                break;
            };
            if self.is_settled(&mut tries, size, attempt)? {
                break;
            }
            let next = bracket.next(
                bits.ln(),
                self.excess(size),
                self.work.job.limit.admits(size),
                1.0,
            );
            bits = next.exp().clamp(bits / 8.0, bits * 8.0);
        }
        Ok(tries.failed())
    }

    /// The logarithm of the size of the pictures divided by the wanted one.
    fn excess(&self, size: u64) -> f64 {
        let pictures = (size as f64 - self.rest).max(1.0);
        (pictures / (self.limit() * AIM - self.rest).max(1.0)).ln()
    }

    /// Steps of constant quality, which this codec does better than two passes.
    fn steps(&self, shape: Shape, sample: &Sample) -> Result<Option<u64>> {
        /// How much a level changes the size, as an exponent.
        const PER_LEVEL: f64 = 0.055;
        const COARSEST: f64 = 63.0;
        const FINEST: f64 = 20.0;
        const MIDDLE: u32 = 40;
        // The samples tell about where to start, which saves whole passes.
        let spent = self.try_sample(shape, sample, Rate::Constant(MIDDLE))?;
        let excess = spent.map_or(0.0, |spent| (spent.max(1.0) / self.bits()).ln());
        let level = f64::from(MIDDLE) + excess / PER_LEVEL;
        let mut level = level.round().clamp(FINEST, COARSEST);
        let mut tries = Tries::default();
        let mut bracket = Bracket::default();
        for attempt in 0..MOST_TRIES {
            let Some(size) = self.pass(shape, Rate::Constant(level as u32), "encoding")? else {
                break;
            };
            let is_fitting = self.work.job.limit.admits(size);
            if self.is_settled(&mut tries, size, attempt)? {
                break;
            }
            let next = bracket.next(-level, self.excess(size), is_fitting, PER_LEVEL);
            let next = (-next).round().clamp(FINEST, COARSEST);
            if (next - level).abs() < 0.5 || bracket.width().is_some_and(|width| width < 1.5) {
                break;
            }
            level = next;
        }
        Ok(tries.failed())
    }

    /// Whether the finest quality that makes sense fits already.
    fn finest(&self, shape: Shape, sample: &Sample) -> Result<bool> {
        /// Below this many bits per pixel it never does.
        const GENEROUS: f64 = 0.12;
        /// The samples can be easier than the rest.
        const RESERVE: f64 = 1.3;
        let pixels = f64::from(shape.width) * f64::from(shape.height) * shape.rate;
        if self.bits() / pixels < GENEROUS {
            return Ok(false);
        }
        let finest = self.encoders.video.finest();
        let spent = self.try_sample(shape, sample, finest)?;
        if spent.is_none_or(|spent| spent * RESERVE > self.bits()) {
            return Ok(false);
        }
        let size = self.pass(shape, finest, "encoding")?;
        if size.is_some_and(|size| self.work.job.limit.admits(size)) {
            self.keep()?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Keeps a result that is the best so far, and tells whether to stop.
    fn is_settled(&self, tries: &mut Tries, size: u64, attempt: usize) -> Result<bool> {
        if !self.work.job.limit.admits(size) {
            tries.smallest = tries.smallest.min(size);
            return Ok(false);
        }
        let share = size as f64 / self.limit();
        // A still picture has no use for more bits.
        let has_grown = tries
            .best
            .is_none_or(|best| size as f64 > best as f64 * 1.02);
        if tries.best.is_none_or(|best| size > best) {
            self.keep()?;
            tries.best = Some(size);
        }
        Ok(share >= ENOUGH
            || (attempt >= 2 && share >= NEARLY_ENOUGH)
            || (!has_grown && tries.smallest == u64::MAX))
    }

    fn keep(&self) -> Result<()> {
        let place = |name| -> PathBuf { self.work.job.workspace.path(name) };
        fs::rename(place(NEXT), place(BEST)).map_err(|source| Problem::Write {
            path: place(BEST),
            source,
        })
    }

    /// Encodes the whole video once and returns the size of the file, or none
    /// when so few bits are impossible in this shape.
    fn pass(&self, shape: Shape, rate: Rate, work: &str) -> Result<Option<u64>> {
        let filters = format!("{}[v]", self.filters(0, shape));
        let mut options: Vec<String> = ["-filter_complex", &filters, "-map", "[v]"]
            .map(str::to_owned)
            .into();
        let pictures = self.seconds * shape.rate;
        options.extend(
            self.encoders
                .video
                .options(rate, shape, pictures, self.work.job.threads),
        );
        let mut inputs = vec![self.work.input.arguments()];
        let mut add = |parts: &[&str]| options.extend(parts.iter().map(|&part| part.to_owned()));
        if matches!(rate, Rate::First(_)) {
            add(&["-f", "null", "-"]);
        } else {
            if self.has_sound {
                inputs.push(vec!["-i".into(), SOUND.into()]);
                add(&["-map", "1:a", "-c:a", "copy"]);
            }
            add(self.work.metadata_options());
            add(&["-movflags", self.work.movflags(), NEXT]);
        }
        let options: Vec<&str> = options.iter().map(String::as_str).collect();
        let work = format!("{work} {}x{}", shape.width, shape.height);
        let progress = self.work.progress(&work, self.seconds);
        let said = self.work.ffmpeg.encode(&inputs, &options, progress)?;
        if said.is_starved {
            return Ok(None);
        }
        if matches!(rate, Rate::First(_)) {
            return Ok(Some(0));
        }
        size_of(&self.work.job.workspace.path(NEXT)).map(Some)
    }
}

/// How the tries at one shape went.
struct Tries {
    best: Option<u64>,
    smallest: u64,
}

impl Default for Tries {
    fn default() -> Self {
        Self {
            best: None,
            smallest: u64::MAX,
        }
    }
}

impl Tries {
    fn failed(&self) -> Option<u64> {
        self.best.is_none().then_some(self.smallest)
    }
}

/// The input arguments that open a file once for each piece.
fn pieces_of(sample: &Sample, file: &[OsString]) -> Vec<Input> {
    let piece = |start: &f64| {
        let mut arguments: Input = Vec::new();
        if sample.starts.len() > 1 {
            arguments.extend(["-ss".into(), format!("{start:.3}").into()]);
            arguments.extend(["-t".into(), format!("{:.3}", sample.length).into()]);
        }
        arguments.extend(file.iter().cloned());
        arguments
    };
    sample.starts.iter().map(piece).collect()
}

/// The average similarity of the brightness from all lines such as
/// `SSIM Y:0.987 (18.9) U:... All:0.991 (20.4)`.
fn similarity(messages: &str) -> Option<f64> {
    let numbers: Option<Vec<f64>> = messages
        .lines()
        .filter_map(|line| line.split("SSIM Y:").nth(1))
        .map(|rest| rest.split_whitespace().next()?.parse().ok())
        .collect();
    let numbers = numbers.filter(|numbers| !numbers.is_empty())?;
    let average = numbers.iter().sum::<f64>() / numbers.len() as f64;
    (0.0..=1.0).contains(&average).then_some(average)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_similarity() {
        let line = "[Parsed_ssim_4 @ 0x1] SSIM Y:0.987654 (18.9) U:0.9 (10.0) V:0.9 (10.0) All:0.99 (20.0)";
        assert_eq!(similarity(&format!("frame\n{line}\n")), Some(0.987_654));
        assert_eq!(similarity("SSIM Y:0.5 (3)\nSSIM Y:1.0 (inf)"), Some(0.75));
        assert_eq!(similarity("SSIM Y:nan (inf)"), None);
        assert_eq!(similarity("nothing"), None);
    }
}
