//! Which codecs, sizes and bit rates are worth trying.

use super::probe::{Audio, Light, Video};

/// Where the result has to play.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum Target {
    /// H.264 and AAC in MP4, which nearly every device plays
    Anywhere,
    /// AV1 and Opus in MP4, much better at small sizes. A clip takes 2 to 5
    /// times as long as it plays with 4 threads, and up to 10 times in 1080p
    /// with 2 threads.
    /// Chrome, Edge and Firefox play it, but Safari only on devices with a
    /// decoder for AV1, from the iPhone 15 Pro and the M3 on
    Web,
}

/// No result has more pixels in a row or more pictures per second, because
/// many devices cannot play that.
const LONGEST_SIDE: f64 = 3840.0;
const FASTEST: f64 = 60.0;
/// A step makes a video smaller by this factor in both directions.
const STEP: f64 = 0.84;
/// Nothing can be recognised in fewer rows than this.
const SMALLEST_SIDE: f64 = 90.0;
const SLOWEST: f64 = 4.0;
/// Bits for every pixel of every picture, for the first guess.
const BITS_PER_PIXEL: f64 = 0.025;

/// Size and pictures per second of a version.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Shape {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) rate: f64,
}

/// The sizes between which the measurement decides, the largest first.
#[derive(Debug, Clone)]
pub(super) struct Sizes {
    full: (f64, f64),
    rate: f64,
}

impl Sizes {
    /// The sizes for an encoder that takes no side shorter than `least`.
    pub(super) fn new(video: &Video, least: u32) -> Self {
        let (width, height) = (f64::from(video.size.0), f64::from(video.size.1));
        let factor = (LONGEST_SIDE / width.max(height)).min(1.0);
        let factor = factor.max(f64::from(least) / width.min(height));
        Self {
            full: (width * factor, height * factor),
            rate: capped_rate(video.rate),
        }
    }

    /// The shape after some steps down, with the even sides that codecs need.
    pub(super) fn shape(&self, step: u32) -> Option<Shape> {
        let factor = STEP.powi(i32::try_from(step).ok()?);
        let shorter = self.full.0.min(self.full.1) * factor;
        if step > 0 && shorter < SMALLEST_SIDE {
            return None;
        }
        let even = |side: f64| ((side * factor / 2.0).round() as u32).max(1) * 2;
        Some(Shape {
            width: even(self.full.0),
            height: even(self.full.1),
            rate: self.rate,
        })
    }

    /// The step to the smallest shape.
    pub(super) fn last_step(&self) -> u32 {
        (0..u32::MAX)
            .take_while(|&step| self.shape(step).is_some())
            .last()
            .unwrap_or(0)
    }

    /// The step at which this many bits per second are about enough.
    pub(super) fn first_step(&self, bits: f64) -> u32 {
        let wanted = bits / self.rate / BITS_PER_PIXEL;
        let steps = (wanted / (self.full.0 * self.full.1)).ln() / STEP.ln() / 2.0;
        (steps.round().max(0.0) as u32).min(self.last_step())
    }
}

/// The pictures per second of a result, for a source with `rate`.
pub(super) fn capped_rate(rate: f64) -> f64 {
    let mut rate = rate;
    // Halves keep the motion even.
    while rate > FASTEST * 1.01 {
        rate /= 2.0;
    }
    rate
}

/// Whether every screen can show a video as it is.
pub(super) fn is_shown_everywhere(video: &Video) -> bool {
    video.light == Light::Standard
        && video.has_usual_pixels
        && !video.is_interlaced
        && f64::from(video.size.0.max(video.size.1)) <= LONGEST_SIDE
        && video.rate <= FASTEST * 1.01
}

/// What motion is worth in decibels, because the similarity of single pictures
/// does not tell how they follow each other. Films have this many per second.
const SMOOTH: f64 = 23.0;
const WORTH_OF_PACE: f64 = 0.3;
const WORTH_OF_SMOOTH: f64 = 1.0;

/// Whether a version with fewer pictures per second is worth it, when it is
/// this many decibels closer to the original.
pub(super) fn is_better_slower(gain: f64, rate: f64) -> bool {
    let least = if rate < SMOOTH {
        WORTH_OF_SMOOTH
    } else {
        WORTH_OF_PACE
    };
    gain >= least
}

/// Half the pictures per second, as long as that is still a film.
pub(super) fn slower(shape: Shape) -> Option<Shape> {
    let rate = shape.rate / 2.0;
    (rate >= SLOWEST).then_some(Shape { rate, ..shape })
}

/// How sound is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Sound {
    pub(super) bit_rate: u64,
    pub(super) channels: u32,
    pub(super) sample_rate: u32,
}

/// The least that speech needs to be understood.
pub(super) const LEAST_SOUND: u64 = 8_000;

impl Sound {
    /// Channels and samples per second for a bit rate, so that what is left
    /// sounds clean.
    pub(super) fn new(bit_rate: u64, channels: u32, target: Target) -> Self {
        // Opus needs about half of what AAC needs and always takes 48 kHz. The
        // encoder of Apple makes more of it than asked at higher sample rates.
        let (stereo_from, sample_rate) = match (target, bit_rate) {
            (Target::Web, _) => (28_000, 48_000),
            (Target::Anywhere, 72_000..) => (56_000, 48_000),
            (Target::Anywhere, 56_000..) if channels > 1 => (56_000, 32_000),
            (Target::Anywhere, 40_000..) => (56_000, 48_000),
            (Target::Anywhere, 28_000..) => (56_000, 32_000),
            (Target::Anywhere, 20_000..) => (56_000, 24_000),
            (Target::Anywhere, _) => (56_000, 16_000),
        };
        // Six channels only with as many bits for each as stereo gets.
        let around_from = match target {
            Target::Anywhere => 384_000,
            Target::Web => 240_000,
        };
        Self {
            bit_rate,
            channels: match channels {
                _ if bit_rate < stereo_from => 1,
                6.. if bit_rate >= around_from => 6,
                _ => channels.min(2),
            },
            sample_rate,
        }
    }

    /// The most that still makes a difference.
    pub(super) fn best(audio: &Audio, target: Target) -> u64 {
        let best = match target {
            Target::Anywhere => 128_000,
            Target::Web => 80_000,
        };
        let channels = if audio.channels < 6 {
            audio.channels.min(2)
        } else {
            6
        };
        let best = best * u64::from(channels);
        audio
            .bit_rate
            .map_or(best, |bits| best.min(bits.max(LEAST_SOUND)))
    }

    /// The share of the sound in a video with this many bits per second.
    pub(super) fn beside_video(total: f64, audio: &Audio, target: Target) -> Self {
        let share = match target {
            Target::Anywhere => 0.05 * total + 700.0 * (total / 1000.0).sqrt() * 3.3,
            Target::Web => 0.03 * total + 700.0 * (total / 1000.0).sqrt() * 2.2,
        };
        let share = share.min(total * 0.4) as u64;
        let most = Self::best(audio, target).min(160_000);
        Self::new(share.max(LEAST_SOUND).min(most), audio.channels, target)
    }
}

/// Bytes that the container needs beside the coded pictures and sounds.
pub(super) fn overhead(seconds: f64, rate: f64, has_sound: bool) -> f64 {
    const HEADERS: f64 = 1500.0;
    const PER_PICTURE: f64 = 16.0;
    const PER_SECOND_OF_SOUND: f64 = 200.0;
    let sound = if has_sound { PER_SECOND_OF_SOUND } else { 0.0 };
    HEADERS + seconds * (rate * PER_PICTURE + sound)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(width: u32, height: u32, rate: f64) -> Video {
        Video {
            index: 0,
            codec: "H.264".to_owned(),
            size: (width, height),
            rate,
            light: Light::Standard,
            is_interlaced: false,
            is_rgb: false,
            has_usual_pixels: true,
            has_colour_space: true,
            needs_dolby: false,
        }
    }

    fn stereo() -> Audio {
        Audio {
            index: 1,
            codec: "AAC".to_owned(),
            channels: 2,
            bit_rate: Some(192_000),
            starts_at_once: true,
        }
    }

    #[test]
    fn sizes_are_even_and_keep_the_proportions() {
        let sizes = Sizes::new(&video(7681, 4321, 240.0), 1);
        let shapes: Vec<Shape> = (0..).map_while(|step| sizes.shape(step)).collect();
        assert_eq!((shapes[0].width, shapes[0].height), (3840, 2160));
        assert!(shapes.len() > 10);
        for shape in shapes {
            assert_eq!((shape.width % 2, shape.height % 2), (0, 0));
            let proportion = f64::from(shape.width) / f64::from(shape.height);
            assert!((proportion - 16.0 / 9.0).abs() < 0.03);
            assert!((shape.rate - 60.0).abs() < 1e-9);
        }
    }

    #[test]
    fn a_tiny_video_keeps_its_size() {
        let sizes = Sizes::new(&video(64, 1, 25.0), 1);
        let shape = sizes.shape(0).unwrap();
        assert_eq!((shape.width, shape.height), (64, 2));
        assert_eq!(sizes.shape(1), None);
        assert_eq!(sizes.first_step(10.0), 0);
        let shape = Sizes::new(&video(66, 34, 25.0), 64).shape(0).unwrap();
        assert_eq!((shape.width, shape.height), (124, 64));
    }

    #[test]
    fn fewer_bits_mean_fewer_pixels() {
        let sizes = Sizes::new(&video(1920, 1080, 30.0), 1);
        assert_eq!(sizes.first_step(20e6), 0);
        let steps = [4e6, 1e6, 2e5, 1e3].map(|bits| sizes.first_step(bits));
        assert!(steps.is_sorted() && steps[0] < steps[1]);
        assert!(sizes.shape(steps[3]).is_some());
    }

    #[test]
    fn slow_motion_is_halved_until_every_screen_shows_it() {
        assert!((capped_rate(239.76) - 59.94).abs() < 1e-9);
        assert!((capped_rate(60.0) - 60.0).abs() < 1e-9);
        let shape = Shape {
            width: 2,
            height: 2,
            rate: 10.0,
        };
        assert!((slower(shape).unwrap().rate - 5.0).abs() < 1e-9);
        assert_eq!(slower(slower(shape).unwrap()), None);
    }

    #[test]
    fn half_the_pace_has_to_be_worth_it() {
        assert!(!is_better_slower(0.0, 30.0) && !is_better_slower(0.2, 30.0));
        assert!(is_better_slower(0.4, 30.0));
        assert!(!is_better_slower(0.4, 15.0) && !is_better_slower(0.9, 12.0));
        assert!(is_better_slower(1.1, 12.0));
    }

    #[test]
    fn six_channels_stay_when_there_are_bits_for_them() {
        let around = Audio {
            channels: 6,
            bit_rate: None,
            ..stereo()
        };
        assert_eq!(Sound::best(&around, Target::Anywhere), 768_000);
        let channels = |bits| Sound::new(bits, 6, Target::Anywhere).channels;
        assert_eq!([40_000, 200_000, 768_000].map(channels), [1, 2, 6]);
        assert_eq!(
            Sound::beside_video(1e8, &around, Target::Anywhere).channels,
            2
        );
    }

    #[test]
    fn sound_gets_a_fitting_share() {
        let share = |total: f64| Sound::beside_video(total, &stereo(), Target::Anywhere);
        assert_eq!(share(1e8).bit_rate, 160_000);
        assert!(
            (90_000..130_000).contains(&share(1e6).bit_rate),
            "{:?}",
            share(1e6)
        );
        assert_eq!(share(1e6).channels, 2);
        let little = share(1e5);
        assert!((20_000..40_000).contains(&little.bit_rate), "{little:?}");
        assert_eq!(little.channels, 1);
        assert_eq!(share(1000.0).bit_rate, LEAST_SOUND);
        let web = Sound::beside_video(1e6, &stereo(), Target::Web);
        assert!(web.bit_rate < share(1e6).bit_rate);
    }

    #[test]
    fn sound_never_gets_more_than_it_had() {
        let poor = Audio {
            bit_rate: Some(24_000),
            ..stereo()
        };
        assert_eq!(Sound::best(&poor, Target::Anywhere), 24_000);
        assert_eq!(
            Sound::best(
                &Audio {
                    bit_rate: None,
                    ..poor
                },
                Target::Web
            ),
            160_000
        );
    }
}
