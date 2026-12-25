//! The search for the version of a picture that is closest to it and fits.

use std::convert::Infallible;
use std::ops::RangeInclusive;

use super::palette;
use super::png::{self, Effort, Extras};
use super::similarity::Reference;
use super::{Picture, Pixels, Profile, Scaling, extra_segments};
use crate::bracket::{Bracket, climb};
use crate::fitted::Job;
use crate::jpeg::{COARSEST, Coefficients, Colour, FINEST, LARGEST_SIDE};
use crate::limit::Limit;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Format {
    Jpeg,
    Png,
}

/// A version of the picture that fits.
pub(super) struct Encoded {
    pub(super) format: Format,
    pub(super) size: (u32, u32),
    pub(super) bytes: Vec<u8>,
    pub(super) similarity: f64,
    pub(super) is_exact: bool,
}

/// Every step makes a picture 16 percent smaller in each direction.
const STEPS_PER_HALF: u32 = 4;
/// No picture gets smaller than this on its longer side, unless it was.
const SMALLEST_SIDE: u32 = 32;
/// How many bits a pixel should have for the first guess at a size.
const BITS_PER_PIXEL: f64 = 0.6;
/// How much of the limit a result has to use before the search stops early.
const CLOSE_ENOUGH: f64 = 0.985;
const MOST_TRIES: usize = 12;
/// Palettes are tried from many colours to few.
const PALETTES: [usize; 5] = [256, 128, 64, 32, 16];

/// Finds the best version in one of the formats, or none when nothing fits.
pub(super) fn best(
    picture: &Picture,
    formats: &[Format],
    exif: Option<&[u8]>,
    job: &Job,
) -> Option<Encoded> {
    let search = Search {
        reference: Reference::new(picture),
        picture,
        exif,
        job,
    };
    if formats.contains(&Format::Png)
        && let Some(exact) = search.exact()
    {
        return Some(exact);
    }
    let versions = formats.iter().filter_map(|format| match format {
        Format::Jpeg => search.jpeg(),
        Format::Png => search.png(),
    });
    let best = versions.max_by(|left, right| left.similarity.total_cmp(&right.similarity));
    // A colour profile is a luxury when the limit is about its size.
    if best.is_none() && picture.profile.is_some() {
        let plain = Picture {
            profile: None,
            ..picture.clone()
        };
        return self::best(&plain, formats, None, job);
    }
    best
}

struct Search<'a> {
    reference: Reference,
    picture: &'a Picture,
    exif: Option<&'a [u8]>,
    job: &'a Job<'a>,
}

impl Search<'_> {
    fn limit(&self) -> &Limit {
        self.job.limit
    }

    fn admits(&self, bytes: &[u8]) -> bool {
        self.limit().admits(bytes.len() as u64)
    }

    fn extras(&self) -> Extras<'_> {
        Extras {
            profile: self
                .picture
                .profile
                .as_ref()
                .map(|Profile(bytes)| &bytes[..]),
            exif: self.exif,
        }
    }

    fn show(&self, format: &str, size: (u32, u32)) {
        self.job
            .status
            .show(&format!("trying {format} {}x{}", size.0, size.1));
    }

    /// The size after a number of steps down.
    fn size(&self, step: u32) -> Option<(u32, u32)> {
        let factor = (-f64::from(step) / f64::from(STEPS_PER_HALF)).exp2();
        let scaled = |side: u32| ((f64::from(side) * factor).round() as u32).max(1);
        let size = (scaled(self.picture.width), scaled(self.picture.height));
        (step == 0 || size.0.max(size.1) >= SMALLEST_SIDE).then_some(size)
    }

    fn similarity(&self, version: &Picture) -> f64 {
        let size = (self.picture.width, self.picture.height);
        let version = Reference::new(&version.resized(size, Scaling::Enlarge));
        self.reference.similarity(&version, self.job.threads)
    }

    /// All pixels as they are, when they fit.
    fn exact(&self) -> Option<Encoded> {
        let size = (self.picture.width, self.picture.height);
        self.show("PNG", size);
        let quick = png::exact(self.picture, self.extras(), Effort::Quick)?;
        let bytes = if self.admits(&quick) {
            quick
        } else {
            png::exact(self.picture, self.extras(), Effort::Thorough)?
        };
        self.admits(&bytes).then_some(Encoded {
            format: Format::Png,
            size,
            bytes,
            similarity: 1.0,
            is_exact: true,
        })
    }

    /// The step to the smallest size.
    fn last_step(&self) -> u32 {
        (0..u32::MAX)
            .take_while(|&step| self.size(step).is_some())
            .last()
            .unwrap_or(0)
    }

    fn jpeg(&self) -> Option<Encoded> {
        let pixels = f64::from(self.picture.width) * f64::from(self.picture.height);
        let wanted = self.limit().bytes() as f64 * 8.0 / BITS_PER_PIXEL;
        let steps = (pixels / wanted).log2() / 2.0 * f64::from(STEPS_PER_HALF);
        let longest = self.picture.width.max(self.picture.height);
        let too_long = f64::from(longest) / f64::from(LARGEST_SIDE);
        let least = (too_long.log2() * f64::from(STEPS_PER_HALF))
            .ceil()
            .max(0.0) as u32;
        let first = (steps.round().max(0.0) as u32).max(least);
        walk(least..=self.last_step().max(least), first, |step| {
            let size = self.size(step)?;
            self.show("JPEG", size);
            self.jpeg_at(size)
        })
    }

    fn jpeg_at(&self, size: (u32, u32)) -> Option<Encoded> {
        let scaled = self.picture.resized(size, Scaling::Reduce);
        let layout = scaled.pixels.layout()?;
        let segments = extra_segments(self.picture.profile.as_ref(), self.exif);
        let version = |colour| {
            let values = scaled.pixels.values();
            let coefficients = Coefficients::new(values, size, layout, colour, self.job.threads);
            let (_, bytes) = finest(self.limit(), |scale| {
                let bytes = coefficients.encode(scale, &segments);
                (bytes.len() as u64, bytes)
            })?;
            let similarity = self.similarity(&decoded(&bytes)?);
            Some(Encoded {
                format: Format::Jpeg,
                size,
                bytes,
                similarity,
                is_exact: false,
            })
        };
        let halved = version(Colour::Halved);
        // Full colour costs bits that only pay off with bits to spare.
        let has_plenty = halved.as_ref().is_none_or(|halved| halved.similarity > 0.9);
        if !has_plenty || matches!(self.picture.pixels, Pixels::Grey(_)) {
            return halved;
        }
        let versions = [halved, version(Colour::Full)].into_iter().flatten();
        versions.max_by(|left, right| left.similarity.total_cmp(&right.similarity))
    }

    /// Fewer colours, and fewer pixels when that is not enough.
    fn png(&self) -> Option<Encoded> {
        let first = self.first_step_with_palette()?;
        let full = PALETTES
            .iter()
            .skip(1)
            .find_map(|&colours| self.png_at(0, colours));
        let smaller = walk(0..=self.last_step(), first, |step| {
            self.png_at(step, PALETTES[0])
        });
        let versions = [full, smaller].into_iter().flatten();
        versions.max_by(|left, right| left.similarity.total_cmp(&right.similarity))
    }

    /// Where a picture of the largest palette is about as large as the limit.
    fn first_step_with_palette(&self) -> Option<u32> {
        let size = self.size(0)?;
        self.show("PNG", size);
        let palette = palette::reduce(&self.colours(self.picture), PALETTES[0]);
        let bytes = png::indexed(size, &palette, self.extras(), Effort::Quick)?;
        let ratio = bytes.len() as f64 / self.limit().bytes() as f64;
        let steps = ratio.log2() / 2.0 * f64::from(STEPS_PER_HALF);
        Some(steps.floor().max(0.0) as u32)
    }

    fn png_at(&self, step: u32, colours: usize) -> Option<Encoded> {
        let size = self.size(step)?;
        self.show("PNG", size);
        let scaled = self.picture.resized(size, Scaling::Reduce);
        let palette = palette::reduce(&self.colours(&scaled), colours);
        let bytes = png::indexed(size, &palette, self.extras(), Effort::Thorough)?;
        if !self.admits(&bytes) {
            return None;
        }
        let seen: Vec<u8> = palette
            .indices
            .iter()
            .flat_map(|&index| palette.palette[usize::from(index)])
            .collect();
        let pixels = match self.picture.pixels {
            Pixels::Grey(_) => Pixels::Grey(
                seen.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|pixel| pixel[0])
                    .collect(),
            ),
            Pixels::Rgb(_) => Pixels::Rgb(
                seen.as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
                    .collect(),
            ),
            Pixels::Rgba(_) => Pixels::Rgba(seen),
        };
        let version = Picture {
            width: size.0,
            height: size.1,
            pixels,
            profile: None,
        };
        Some(Encoded {
            format: Format::Png,
            size,
            bytes,
            similarity: self.similarity(&version),
            is_exact: false,
        })
    }

    #[expect(
        clippy::unused_self,
        reason = "reads as one of the steps of the search"
    )]
    fn colours(&self, picture: &Picture) -> Vec<u8> {
        match &picture.pixels {
            Pixels::Grey(values) => values
                .iter()
                .flat_map(|&value| [value, value, value, u8::MAX])
                .collect(),
            Pixels::Rgb(values) => values
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], u8::MAX])
                .collect(),
            Pixels::Rgba(values) => values.clone(),
        }
    }
}

/// Walks from a first guess at the size to the one with the best version.
fn walk(
    steps: RangeInclusive<u32>,
    first: u32,
    version: impl Fn(u32) -> Option<Encoded>,
) -> Option<Encoded> {
    let mut best: Option<Encoded> = None;
    let steps = climb::<Infallible>(steps, first, |step| {
        let Some(version) = version(step) else {
            return Ok(None);
        };
        let similarity = version.similarity;
        if best
            .as_ref()
            .is_none_or(|best| similarity > best.similarity)
        {
            best = Some(version);
        }
        Ok(Some(similarity))
    });
    steps.ok().flatten().and(best)
}

fn decoded(bytes: &[u8]) -> Option<Picture> {
    super::decode::decode(bytes, crate::kind::PictureKind::Jpeg).ok()
}

/// The finest steps whose result is under the limit, and that result.
///
/// `encode` returns the size for given steps with what it belongs to.
pub(crate) fn finest<T>(limit: &Limit, encode: impl Fn(f32) -> (u64, T)) -> Option<(f32, T)> {
    /// How much larger a file gets for steps of half the size, as an exponent.
    const USUAL_SLOPE: f64 = 0.7;
    let aim = limit.bytes() as f64 * f64::midpoint(CLOSE_ENOUGH, 1.0);
    let (coarsest, finest) = (-f64::from(COARSEST).ln(), -f64::from(FINEST).ln());

    let mut bracket = Bracket::default();
    let mut best: Option<(u64, f32, T)> = None;
    let mut fineness = 0.0_f64;
    for _ in 0..MOST_TRIES {
        let scale = (-fineness).exp() as f32;
        let (size, result) = encode(scale);
        let excess = (size.max(1) as f64 / aim).ln();
        let is_fitting = limit.admits(size);
        if is_fitting {
            if best.as_ref().is_none_or(|best| size > best.0) {
                best = Some((size, scale, result));
            }
            if size as f64 >= limit.bytes() as f64 * CLOSE_ENOUGH || fineness >= finest {
                break;
            }
        } else if fineness <= coarsest {
            return None;
        }
        fineness = bracket
            .next(fineness, excess, is_fitting, USUAL_SLOPE)
            .clamp(coarsest, finest);
    }
    best.map(|(_, scale, result)| (scale, result))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A size that falls from `largest` as the steps grow.
    fn size_of(largest: f32, scale: f32) -> u64 {
        (largest / (1.0 + 20.0 * scale)) as u64 + 50
    }

    #[test]
    fn comes_close_to_any_limit_and_never_over_it() {
        for bytes in (60..100_000).step_by(997) {
            let limit = Limit::of(bytes);
            let result = finest(&limit, |scale| {
                let size = size_of(80_000.0, scale);
                (size, size)
            });
            let smallest = size_of(80_000.0, COARSEST);
            let largest = size_of(80_000.0, FINEST);
            let Some((_, size)) = result else {
                assert!(smallest >= bytes, "{bytes}");
                continue;
            };
            assert!(size < bytes);
            assert!(size as f64 >= largest.min(bytes) as f64 * 0.97, "{bytes}");
        }
    }
}
