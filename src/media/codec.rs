//! The encoders that this ffmpeg has, and how they are asked.

use super::ffmpeg::Ffmpeg;
use super::plan::{Shape, Target};
use crate::problem::{Problem, Result};

/// The encoders for a result.
#[derive(Debug, Clone, Copy)]
pub(super) struct Encoders {
    pub(super) video: Codec,
    sound: &'static str,
    /// Options for pieces of the original that are compared with.
    pub(super) sample: &'static [&'static str],
}

/// Close to the original and quick to read again.
const SMALL_SAMPLE: &[&str] = &["-c:v", "libx264", "-preset", "ultrafast", "-crf", "6"];
/// Ten times as large, but every ffmpeg can write it.
const RAW_SAMPLE: &[&str] = &["-c:v", "rawvideo"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Codec {
    H264,
    /// AV1 by the encoder of SVT.
    Svt,
    /// AV1 by the one of AOM, which is slower and in more builds of ffmpeg.
    Aom,
}

/// How many bits a video gets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Rate {
    /// Bits per second in one pass, for samples.
    Average(f64),
    /// The first and the second of two passes with this many bits per second.
    First(f64),
    Second(f64),
    /// The same quality all the time, less for a larger number.
    Constant(u32),
}

/// The encoder of Apple has no lower bit rates than this.
const LEAST_OF_APPLE: u64 = 15_000;

impl Encoders {
    /// The encoder for sound with this many bits per second.
    pub(super) fn sound(&self, bit_rate: u64) -> &'static str {
        if self.sound == "aac_at" && bit_rate < LEAST_OF_APPLE {
            "aac"
        } else {
            self.sound
        }
    }

    /// Picks the best encoders there are, or names the missing one.
    pub(super) fn choose(ffmpeg: &Ffmpeg, target: Target, has_video: bool) -> Result<Self> {
        let known = ffmpeg.encoders()?;
        Self::among(&known, target, has_video).map_err(Problem::Missing)
    }

    fn among(
        known: &[String],
        target: Target,
        has_video: bool,
    ) -> std::result::Result<Self, String> {
        let first = |names: &[&'static str]| {
            let found = names
                .iter()
                .find(|&&name| known.iter().any(|known| known == name));
            found.copied().ok_or_else(|| {
                format!(
                    "the ffmpeg on this machine was built without {}. Install a complete one",
                    names[0]
                )
            })
        };
        // The first two sound better at low bit rates, where they exist.
        let sounds = match target {
            Target::Anywhere => &["libfdk_aac", "aac_at", "aac"][..],
            Target::Web => &["libopus"],
        };
        let codec = match target {
            _ if !has_video => Codec::H264,
            Target::Anywhere => first(&["libx264"]).map(|_| Codec::H264)?,
            Target::Web if first(&["libsvtav1", "libaom-av1"])? == "libsvtav1" => Codec::Svt,
            Target::Web => Codec::Aom,
        };
        Ok(Self {
            video: codec,
            sound: first(sounds)?,
            sample: if first(&["libx264"]).is_ok() {
                SMALL_SAMPLE
            } else {
                RAW_SAMPLE
            },
        })
    }
}

/// The highest quality that is worth its bits. More looks the same.
const FINEST_H264: u32 = 17;
const FINEST_AV1: u32 = 20;

impl Codec {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::Svt | Self::Aom => "AV1",
        }
    }

    /// The shortest side that the encoder takes.
    pub(super) fn least_side(self) -> u32 {
        match self {
            Self::Svt => 64,
            Self::H264 | Self::Aom => 1,
        }
    }

    pub(super) fn finest(self) -> Rate {
        Rate::Constant(match self {
            Self::H264 => FINEST_H264,
            Self::Svt | Self::Aom => FINEST_AV1,
        })
    }

    /// The options for a video with `pictures` in total.
    pub(super) fn options(
        self,
        rate: Rate,
        shape: Shape,
        pictures: f64,
        threads: usize,
    ) -> Vec<String> {
        let work = f64::from(shape.width) * f64::from(shape.height) * pictures;
        let mut options: Vec<String> = Vec::new();
        let mut add = |parts: &[&str]| options.extend(parts.iter().map(|&part| part.to_owned()));
        let threads = threads.to_string();
        match self {
            Self::H264 => {
                let preset = match rate {
                    Rate::Average(_) => "medium",
                    _ if work < 6e10 => "slow",
                    _ => "medium",
                };
                add(&["-c:v", "libx264", "-preset", preset, "-profile:v", "high"]);
                add(&[
                    "-threads",
                    &threads,
                    "-bsf:v",
                    "filter_units=remove_types=6",
                ]);
            }
            Self::Svt => {
                let preset = match rate {
                    Rate::Average(_) => "8",
                    // Slower ones take twice the time for what nobody sees.
                    _ if work < 6e10 => "6",
                    _ => "8",
                };
                add(&["-c:v", "libsvtav1", "-preset", preset]);
                add(&["-svtav1-params", &format!("lp={threads}")]);
            }
            Self::Aom => {
                let speed = match rate {
                    Rate::Average(_) => "8",
                    _ if work < 2e9 => "6",
                    _ => "8",
                };
                add(&["-c:v", "libaom-av1", "-cpu-used", speed, "-row-mt", "1"]);
                add(&["-threads", &threads]);
            }
        }
        add(&["-pix_fmt", "yuv420p", "-fps_mode", "vfr"]);
        match rate {
            Rate::Constant(level) => {
                add(&["-crf", &level.to_string()]);
                if self == Self::Aom {
                    // Without this the usual bit rate is a limit for it.
                    add(&["-b:v", "0"]);
                }
            }
            Rate::Average(bits) => add(&["-b:v", &format!("{bits:.0}")]),
            Rate::First(bits) | Rate::Second(bits) => {
                let pass = if matches!(rate, Rate::First(_)) {
                    "1"
                } else {
                    "2"
                };
                add(&[
                    "-b:v",
                    &format!("{bits:.0}"),
                    "-pass",
                    pass,
                    "-passlogfile",
                    "pass",
                ]);
            }
        }
        options
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(names: &[&str]) -> Vec<String> {
        names.iter().map(|&name| name.to_owned()).collect()
    }

    #[test]
    fn picks_the_best_encoder_there_is() {
        let few = known(&["aac", "libx264"]);
        let encoders = Encoders::among(&few, Target::Anywhere, true).unwrap();
        assert_eq!((encoders.video, encoders.sound), (Codec::H264, "aac"));
        let more = known(&["aac", "aac_at", "libx264"]);
        let encoders = Encoders::among(&more, Target::Anywhere, true).unwrap();
        assert_eq!(
            [12_000, 20_000].map(|bits| encoders.sound(bits)),
            ["aac", "aac_at"]
        );
    }

    #[test]
    fn names_the_missing_encoder() {
        let few = known(&["aac", "libopus"]);
        let problem = Encoders::among(&few, Target::Anywhere, true).unwrap_err();
        assert!(problem.contains("libx264"), "{problem}");
        assert!(Encoders::among(&few, Target::Anywhere, false).is_ok());
        let problem = Encoders::among(&few, Target::Web, true).unwrap_err();
        assert!(problem.contains("libsvtav1"), "{problem}");
        for (codec, name) in [(Codec::Aom, "libaom-av1"), (Codec::Svt, "libsvtav1")] {
            let known = known(&["libopus", name]);
            let encoders = Encoders::among(&known, Target::Web, true).unwrap();
            assert_eq!(encoders.video, codec);
        }
    }

    #[test]
    fn long_videos_get_less_time_per_picture() {
        let shape = Shape {
            width: 1280,
            height: 720,
            rate: 30.0,
        };
        let preset =
            |pictures| Codec::H264.options(Rate::First(1e6), shape, pictures, 4)[3].clone();
        assert_eq!([300.0, 300_000.0].map(preset), ["slow", "medium"]);
    }
}
