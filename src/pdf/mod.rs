//! Documents: text and drawings stay as they are, and images get smaller.

mod coding;
mod drawing;
mod image;
mod placement;
mod told;

use std::collections::HashMap;

use lopdf::{Dictionary, Document, LoadOptions, Object, SaveOptions};

use crate::bracket::{Bracket, climb};
use crate::fitted::{Content, Detail, Fitted, Job};
use crate::jpeg::{COARSEST, FINEST};
use crate::limit::Limit;
use crate::metadata::{Metadata, Traces};
use crate::picture::similarity::Reference;
use crate::picture::{Picture, Scaling, finest, plain_jpeg};
use crate::problem::{Obstacle, Problem, Result};
use crate::text::list;
use coding::visit;
use image::Slot;
use told::Told;

/// Pixels per inch that images are reduced to, from sharper than any printer
/// shows to barely readable.
const DENSITIES: [f64; 13] = [
    f64::INFINITY,
    300.0,
    250.0,
    200.0,
    170.0,
    150.0,
    130.0,
    110.0,
    96.0,
    80.0,
    72.0,
    60.0,
    50.0,
];
/// Bits for every pixel that is left, for the first guess.
const BITS_PER_PIXEL: f64 = 0.6;
/// Pixels of the images that versions are compared by.
const SAMPLE_PIXELS: f64 = 2e7;
const FEWEST_SAMPLES: usize = 3;
/// The part of the limit that a try aims for, and the part that is enough.
const AIM: f64 = 0.985;
const ENOUGH: f64 = 0.96;
const MOST_TRIES: usize = 8;
/// After so many tries any result that fits is taken.
const ENOUGH_TRIES: usize = 3;
/// Smaller images never stand in the way.
const WORTH_NAMING: usize = 1000;
/// An image that no page shows is taken for one of this many inches.
const USUAL_WIDTH: f64 = 8.0;

/// Finds the version of a document that is closest to it and under the limit.
pub(crate) fn fit(job: &Job, file: &[u8]) -> Result<Fitted> {
    let wanted = job.destination.extension();
    if wanted.is_some_and(|wanted| wanted != "pdf") {
        return Err(Problem::Extension {
            path: job.path.to_owned(),
            is: "pdf",
        });
    }
    job.destination.check("pdf")?;
    job.status.show("reading");
    let unreadable = |reason: String| Problem::Unreadable {
        path: job.path.to_owned(),
        reason,
    };
    let options = LoadOptions::default();
    let mut document = Document::load_mem_with_options(file, options)
        .map_err(|error| unreadable(error.to_string()))?;
    let pages = document.page_iter().count();
    if pages == 0 {
        return Err(unreadable("it has no pages".to_owned()));
    }
    if let Some(guard) = guard(&document) {
        return untouched(job, file, pages, guard);
    }

    let told = match job.metadata {
        Metadata::Keep => Told::default(),
        Metadata::Remove => told::remove(&mut document),
    };
    coding::drop_text_filters(&mut document);
    document.prune_objects();
    document.compress();
    let exact = written(&document, job)?;
    let mut left_out = Vec::new();
    if told.was_for_archives {
        left_out.push("the marker of PDF/A".to_owned());
    }
    let kept = kept(&told).map(|is| Detail {
        name: "kept",
        is,
        was: None,
    });
    let fitted = |bytes, is: String, similarity| {
        let document = Detail {
            name: "document",
            is: format!("{}, {is}", count(pages, "page")),
            was: None,
        };
        Fitted {
            content: Content::Bytes(bytes),
            extension: "pdf",
            details: std::iter::once(document).chain(kept).collect(),
            removed: told.removed,
            left_out,
            similarity,
        }
    };
    if job.limit.admits(exact.len() as u64) {
        return Ok(fitted(exact, "content unchanged".to_owned(), None));
    }

    let images = Images::new(&document, exact.len(), job);
    let (bytes, similarity, density) = images.fit(&document)?;
    let density = if density.is_finite() {
        format!(", images at most {density:.0} pixels per inch")
    } else {
        String::new()
    };
    let is = format!("all but the images unchanged{density}");
    Ok(fitted(bytes, is, Some(similarity)))
}

/// What a change to the document would break.
fn guard(document: &Document) -> Option<&'static str> {
    if document.is_encrypted() || document.was_encrypted() {
        return Some("protected");
    }
    let mut is_signed = false;
    for object in document.objects.values() {
        visit(object, &mut |dict| {
            is_signed |= is_signature(document, dict);
        });
    }
    is_signed.then_some("signed")
}

/// Whether this is a signature, or a field that has one.
fn is_signature(document: &Document, dict: &Dictionary) -> bool {
    let is_name = |key, name: &[u8]| {
        let value = dict.get_deref(key, document).and_then(Object::as_name);
        value.is_ok_and(|value| value == name)
    };
    let has_value = dict
        .get_deref(b"V", document)
        .is_ok_and(|value| !value.is_null());
    dict.has(b"ByteRange") && dict.has(b"Contents")
        || is_name(b"Type", b"Sig")
        || is_name(b"Type", b"DocTimeStamp")
        || is_name(b"FT", b"Sig") && has_value
}

/// What still tells something about the origin of the document.
fn kept(told: &Told) -> Option<String> {
    let mut parts = Vec::new();
    match told.unread_images {
        0 => {}
        1 => parts.push("the metadata of 1 image that cannot be read".to_owned()),
        many => parts.push(format!("the metadata of {many} images that cannot be read")),
    }
    if told.attachments > 0 {
        parts.push(format!(
            "the metadata of {}",
            count(told.attachments, "attachment")
        ));
    }
    if told.has_names_in_comments {
        parts.push("the names in the comments".to_owned());
    }
    (!parts.is_empty()).then(|| list(&parts))
}

/// The same bytes, for a document that must not be changed.
fn untouched(job: &Job, file: &[u8], pages: usize, guard: &str) -> Result<Fitted> {
    if !job.limit.admits(file.len() as u64) {
        return Err(Problem::Unsupported {
            path: job.path.to_owned(),
            what: format!("a {guard} PDF, and any change would break that"),
        });
    }
    Ok(Fitted {
        content: Content::Bytes(file.to_vec()),
        extension: "pdf",
        details: vec![Detail {
            name: "document",
            is: format!(
                "{}, unchanged with its metadata, because it is {guard}",
                count(pages, "page")
            ),
            was: None,
        }],
        removed: Traces::default(),
        left_out: Vec::new(),
        similarity: None,
    })
}

fn count(number: usize, noun: &str) -> String {
    let ending = if number == 1 { "" } else { "s" };
    format!("{number} {noun}{ending}")
}

/// The document as a file, with everything packed that can be.
fn written(document: &Document, job: &Job) -> Result<Vec<u8>> {
    let options = SaveOptions::builder()
        .use_object_streams(true)
        .use_xref_streams(true)
        .compression_level(9)
        .build();
    let mut bytes = Vec::new();
    document
        .clone()
        .save_with_options(&mut bytes, options)
        .map_err(|error| Problem::Unreadable {
            path: job.path.to_owned(),
            reason: error.to_string(),
        })?;
    checked(bytes, document.page_iter().count(), job)
}

/// Reads a new file back, because a document that nobody can open is no result.
fn checked(bytes: Vec<u8>, pages: usize, job: &Job) -> Result<Vec<u8>> {
    let is_whole = Document::load_mem(&bytes).is_ok_and(|again| again.page_iter().count() == pages);
    if is_whole {
        return Ok(bytes);
    }
    Err(Problem::Unreadable {
        path: job.path.to_owned(),
        reason: "it cannot be written again without loss".to_owned(),
    })
}

/// The images of a document and everything around them.
struct Images<'a> {
    job: &'a Job<'a>,
    slots: Vec<Slot>,
    /// Bytes of all that is no image, or one that has to stay.
    rest: f64,
    /// Images that are in a format that is not decoded here, and their bytes.
    stuck: (usize, f64),
    /// Decoded images that stand for all, with where they are in `slots`.
    samples: Vec<(usize, Picture)>,
    densest: f64,
}

impl<'a> Images<'a> {
    fn new(document: &Document, size: usize, job: &'a Job) -> Self {
        let shown = placement::sizes(document);
        let mut slots = Vec::new();
        let mut stuck = (0, 0.0);
        for (&id, object) in &document.objects {
            let Ok(stream) = object.as_stream() else {
                continue;
            };
            let Some((width, height)) = image::candidate(document, stream) else {
                if stream.content.len() >= WORTH_NAMING && image::is_stuck(document, stream) {
                    stuck.0 += 1;
                    stuck.1 += stream.content.len() as f64;
                }
                continue;
            };
            let (wide, high) = shown.get(&id).copied().unwrap_or((USUAL_WIDTH, 0.0));
            let density =
                (f64::from(width) / wide.max(0.01)).min(f64::from(height) / high.max(1e-6));
            slots.push(Slot {
                id,
                size: (width, height),
                bytes: stream.content.len(),
                density: density.max(1.0),
            });
        }
        let images: usize = slots.iter().map(|slot| slot.bytes).sum();
        let mut samples = Vec::new();
        let mut pixels = 0.0;
        let mut order: Vec<usize> = (0..slots.len()).collect();
        // The largest ones decide, and are likely to look like the others.
        order.sort_by_key(|&index| std::cmp::Reverse(slots[index].bytes));
        for index in order {
            if pixels > SAMPLE_PIXELS && samples.len() >= FEWEST_SAMPLES {
                break;
            }
            let stream = document
                .get_object(slots[index].id)
                .and_then(Object::as_stream);
            if let Some(picture) = stream
                .ok()
                .and_then(|stream| image::decoded(document, stream))
            {
                pixels += slots[index].pixels();
                samples.push((index, picture));
            }
        }
        Self {
            job,
            rest: size.saturating_sub(images) as f64,
            densest: slots.iter().map(|slot| slot.density).fold(0.0, f64::max),
            slots,
            stuck,
            samples,
        }
    }

    fn impossible(&self, smallest: f64) -> Problem {
        Problem::Impossible {
            path: self.job.path.to_owned(),
            reason: if self.stuck.0 > 0 && smallest - self.stuck.1 < self.job.limit.bytes() as f64 {
                Obstacle::Stuck {
                    smallest: smallest as u64,
                    images: count(self.stuck.0, "image"),
                }
            } else {
                Obstacle::Floor(smallest as u64)
            },
        }
    }

    /// The bytes that all images take when the samples take these.
    fn estimated(&self, density: f64, samples: &[usize]) -> f64 {
        let reduced = |slot: &Slot| {
            let (width, height) = slot.reduced(density);
            f64::from(width) * f64::from(height)
        };
        let (mut bytes, mut pixels) = (0.0, 0.0);
        for (&size, (index, _)) in samples.iter().zip(&self.samples) {
            bytes += size as f64;
            pixels += reduced(&self.slots[*index]);
        }
        let per_pixel = bytes / pixels.max(1.0);
        let known: HashMap<usize, usize> = self
            .samples
            .iter()
            .zip(samples)
            .map(|((index, _), &size)| (*index, size))
            .collect();
        let size = |(index, slot): (usize, &Slot)| {
            let size = known
                .get(&index)
                .map_or(per_pixel * reduced(slot), |&size| size as f64);
            size.min(slot.bytes as f64)
        };
        self.slots.iter().enumerate().map(size).sum()
    }

    /// Finds the density and the quality that look best, and writes the file.
    fn fit(&self, document: &Document) -> Result<(Vec<u8>, f64, f64)> {
        let least = self.estimated(50.0, &vec![0; self.samples.len()]) + self.rest;
        let room = self.job.limit.bytes() as f64 * AIM - self.rest;
        if self.samples.is_empty() || room <= 0.0 {
            return Err(self.impossible(least));
        }
        let densities: Vec<f64> = DENSITIES
            .into_iter()
            .enumerate()
            .filter(|&(index, density)| index == 0 || density < self.densest)
            .map(|(_, density)| density)
            .collect();
        let pixels = |density: f64| -> f64 {
            let sizes = self.slots.iter().map(|slot| slot.reduced(density));
            sizes
                .map(|(width, height)| f64::from(width) * f64::from(height))
                .sum()
        };
        let enough = |&density: &f64| pixels(density) * BITS_PER_PIXEL / 8.0 <= room;
        let final_step = densities.len() - 1;
        let first = densities.iter().position(enough).unwrap_or(final_step);
        let references: Vec<Reference> = self
            .samples
            .iter()
            .map(|(_, picture)| Reference::new(picture))
            .collect();

        let mut best: Option<(f64, f64, f32)> = None;
        let steps = climb(0..=final_step as u32, first as u32, |step| {
            let density = densities[step as usize];
            let Some((similarity, scale)) = self.score(density, room, &references) else {
                return Ok(None);
            };
            if best.is_none_or(|best| similarity > best.0) {
                best = Some((similarity, density, scale));
            }
            Ok(Some(similarity))
        });
        steps.map_err(|problem: Problem| problem)?;
        let Some((similarity, density, scale)) = best else {
            let samples = self.sample(50.0, COARSEST);
            let sizes: Vec<usize> = samples.iter().map(Vec::len).collect();
            return Err(self.impossible(self.estimated(50.0, &sizes) + self.rest));
        };
        self.finished(document, density, scale)
            .map(|bytes| (bytes, similarity, density))
    }

    /// The samples at a density and a quality.
    fn sample(&self, density: f64, scale: f32) -> Vec<Vec<u8>> {
        let jobs: Vec<&(usize, Picture)> = self.samples.iter().collect();
        parallel(&jobs, self.job.threads, |(index, picture)| {
            let size = self.slots[*index].reduced(density);
            image::encoded(picture, size, scale).unwrap_or_default()
        })
    }

    /// The similarity at a density, and the steps that make everything fit.
    fn score(&self, density: f64, room: f64, references: &[Reference]) -> Option<(f64, f32)> {
        self.job.status.show(&if density.is_finite() {
            format!("trying images at {density:.0} pixels per inch")
        } else {
            "trying images in their size".to_owned()
        });
        let limit = Limit::of(room as u64);
        let (scale, samples) = finest(&limit, |scale| {
            let samples = self.sample(density, scale);
            let sizes: Vec<usize> = samples.iter().map(Vec::len).collect();
            (self.estimated(density, &sizes) as u64, samples)
        })?;
        let jobs: Vec<usize> = (0..samples.len()).collect();
        let scores = parallel(&jobs, self.job.threads, |&index| {
            let (slot, picture) = &self.samples[index];
            if samples[index].len() >= self.slots[*slot].bytes {
                return 1.0;
            }
            let Ok(version) = plain_jpeg(&samples[index]) else {
                return 0.0;
            };
            let version = version.resized((picture.width, picture.height), Scaling::Enlarge);
            references[index].similarity(&Reference::new(&version), 1)
        });
        let weights = self
            .samples
            .iter()
            .map(|(slot, _)| self.slots[*slot].pixels());
        let total: f64 = weights.clone().sum();
        let sum: f64 = scores
            .iter()
            .zip(weights)
            .map(|(score, weight)| score * weight)
            .sum();
        Some((sum / total, scale))
    }

    /// Encodes all images, until the file is close to the limit and under it.
    fn finished(&self, document: &Document, density: f64, scale: f32) -> Result<Vec<u8>> {
        /// How much larger the images get for steps of half the size.
        const SLOPE: f64 = 0.7;
        let (coarsest, finest) = (-f64::from(COARSEST).ln(), -f64::from(FINEST).ln());
        let limit = self.job.limit.bytes() as f64;
        let mut fineness = -f64::from(scale).ln();
        let mut bracket = Bracket::default();
        let (mut best, mut smallest) = (None::<Vec<u8>>, f64::INFINITY);
        for attempt in 1..=MOST_TRIES {
            self.job.status.show("encoding the images");
            let bytes = self.with_steps(document, density, (-fineness).exp() as f32)?;
            let size = bytes.len() as f64;
            let is_fitting = self.job.limit.admits(bytes.len() as u64);
            if is_fitting && best.as_ref().is_none_or(|best| bytes.len() > best.len()) {
                best = Some(bytes);
            }
            smallest = smallest.min(size);
            let is_enough = is_fitting && (size >= limit * ENOUGH || attempt >= ENOUGH_TRIES);
            let is_last = if is_fitting {
                fineness >= finest
            } else {
                fineness <= coarsest
            };
            if is_enough || is_last {
                break;
            }
            let part = |total: f64| (total - self.rest).max(1.0);
            let excess = (part(size) / part(limit * AIM)).ln();
            fineness = bracket
                .next(fineness, excess, is_fitting, SLOPE)
                .clamp(coarsest, finest);
        }
        best.ok_or_else(|| self.impossible(smallest))
    }

    /// The whole document with images of a density and a quality.
    fn with_steps(&self, document: &Document, density: f64, scale: f32) -> Result<Vec<u8>> {
        let slots: Vec<&Slot> = self.slots.iter().collect();
        let versions = parallel(&slots, self.job.threads, |slot| {
            let stream = document.get_object(slot.id).ok()?.as_stream().ok()?;
            let picture = image::decoded(document, stream)?;
            let bytes = image::encoded(&picture, slot.reduced(density), scale)?;
            (bytes.len() < slot.bytes).then_some(bytes)
        });
        let mut result = document.clone();
        for (slot, version) in self.slots.iter().zip(versions) {
            if let Some(bytes) = version {
                image::replace(&mut result, slot.id, bytes, slot.reduced(density));
            }
        }
        written(&result, self.job)
    }
}

/// Does the same with every item, some at the same time, and keeps the order.
fn parallel<T: Sync, R: Send>(
    items: &[T],
    threads: usize,
    work: impl Fn(&T) -> R + Sync,
) -> Vec<R> {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let next = AtomicUsize::new(0);
    let threads = threads.clamp(1, items.len().max(1));
    let mut results: Vec<(usize, R)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    while let index = next.fetch_add(1, Ordering::Relaxed)
                        && let Some(item) = items.get(index)
                    {
                        done.push((index, work(item)));
                    }
                    done
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| {
                worker
                    .join()
                    .expect("the work reports failure in its result")
            })
            .collect()
    });
    results.sort_by_key(|&(index, _)| index);
    results.into_iter().map(|(_, result)| result).collect()
}
