//! Images: found with the best similarity that a size allows.

mod boxes;
mod colour;
mod decode;
mod heif;
mod palette;
mod png;
mod search;
pub(crate) mod similarity;

use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::{AnimationDecoder, ImageDecoder, ImageResult};

use crate::fitted::{Content, Detail, Fitted, Job};
use crate::jpeg::container::{APPLICATION_1, EXIF, stripped};
use crate::jpeg::{LONGEST_SEGMENT, Layout, segment};
use crate::kind::PictureKind;
use crate::metadata::{Metadata, Trace, Traces, pages, upright};
use crate::problem::{Obstacle, Problem, Result};
use crate::text::list;
use colour::Profile;
pub(crate) use decode::plain_jpeg;
pub(crate) use search::finest;
use search::{Encoded, Format};

/// Upright pixels in the colours that the result shall have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Picture {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixels: Pixels,
    pub(crate) profile: Option<Profile>,
}

/// The coded picture without what it tells, and the ending of its file. None for
/// a damaged one, and for formats that cannot be cleaned.
pub(crate) fn cleaned(file: &[u8]) -> Option<(Vec<u8>, Traces, &'static str)> {
    if let Some(picture) = stripped(file) {
        let traces = picture.traces();
        return Some((picture.bytes, traces, "jpg"));
    }
    let (bytes, traces) = png::stripped(file)?;
    Some((bytes, traces, "png"))
}

/// What decoding changed already, because no result can have it.
pub(crate) type Changes = Vec<&'static str>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Pixels {
    Grey(Vec<u8>),
    Rgb(Vec<u8>),
    Rgba(Vec<u8>),
}

impl Pixels {
    pub(crate) fn values(&self) -> &[u8] {
        match self {
            Self::Grey(values) | Self::Rgb(values) | Self::Rgba(values) => values,
        }
    }

    /// The layout for a format without transparency.
    pub(crate) fn layout(&self) -> Option<Layout> {
        match self {
            Self::Grey(_) => Some(Layout::Grey),
            Self::Rgb(_) => Some(Layout::Rgb),
            Self::Rgba(_) => None,
        }
    }
}

/// How a picture gets another size.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Scaling {
    /// The sharpest, for a smaller version that is kept.
    Reduce,
    /// What viewers do to fill the screen with a smaller picture.
    Enlarge,
}

impl Picture {
    pub(crate) fn resized(&self, (width, height): (u32, u32), scaling: Scaling) -> Self {
        if (width, height) == (self.width, self.height) {
            return self.clone();
        }
        let kind = match self.pixels {
            Pixels::Grey(_) => PixelType::U8,
            Pixels::Rgb(_) => PixelType::U8x3,
            Pixels::Rgba(_) => PixelType::U8x4,
        };
        let filter = match scaling {
            Scaling::Reduce => FilterType::Lanczos3,
            Scaling::Enlarge => FilterType::CatmullRom,
        };
        let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(filter));
        let source = ImageRef::new(self.width, self.height, self.pixels.values(), kind)
            .expect("the values match the size and the layout");
        let mut target = Image::new(width, height, kind);
        Resizer::new()
            .resize(&source, &mut target, &options)
            .expect("both pictures have the same layout");
        let values = target.into_vec();
        Self {
            width,
            height,
            pixels: match self.pixels {
                Pixels::Grey(_) => Pixels::Grey(values),
                Pixels::Rgb(_) => Pixels::Rgb(values),
                Pixels::Rgba(_) => Pixels::Rgba(values),
            },
            profile: self.profile.clone(),
        }
    }

    /// The picture on a white background.
    fn opaque(self) -> Self {
        let Pixels::Rgba(values) = &self.pixels else {
            return self;
        };
        let on_white = |pixel: &[u8; 4]| {
            let alpha = u32::from(pixel[3]);
            [pixel[0], pixel[1], pixel[2]]
                .map(|value| ((u32::from(value) * alpha + 255 * (255 - alpha) + 127) / 255) as u8)
        };
        let values = values
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(on_white)
            .collect();
        Self {
            pixels: Pixels::Rgb(values),
            ..self
        }
    }
}

/// Whether a GIF moves.
pub(crate) fn is_animated(gif: &[u8]) -> bool {
    let decoder = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(gif));
    decoder.is_ok_and(|decoder| decoder.into_frames().take(2).flatten().count() > 1)
}

/// Whether the pixels lost something already. Then more bytes than the original
/// has bring nothing back.
pub(crate) fn is_lossy(file: &[u8], kind: PictureKind) -> bool {
    match kind {
        PictureKind::Heif => true,
        PictureKind::Webp => {
            let mut rest = file.get(12..).unwrap_or_default();
            while let Some((name, after)) = rest.split_first_chunk::<4>() {
                if name == b"VP8 " {
                    return true;
                }
                let Some((&length, content)) = after.split_first_chunk() else {
                    break;
                };
                let length = u32::from_le_bytes(length) as usize;
                rest = content
                    .get(length.next_multiple_of(2)..)
                    .unwrap_or_default();
            }
            false
        }
        _ => false,
    }
}

/// Finds the version of an image that is closest to it and under the limit.
pub(crate) fn fit(job: &Job, file: &[u8], kind: PictureKind) -> Result<Fitted> {
    let wanted = wanted(job, kind)?;
    if let Some(name) = animation(file, kind) {
        return Err(Problem::Unsupported {
            path: job.path.to_owned(),
            what: format!("an animated {name} image"),
        });
    }
    if kind == PictureKind::Jpeg
        && wanted != Some(Format::Png)
        && let Some(fitted) = untouched(job, file)
    {
        return Ok(fitted);
    }

    job.status.show("reading");
    let unreadable = |reason| Problem::Unreadable {
        path: job.path.to_owned(),
        reason,
    };
    let picture = if kind == PictureKind::Heif {
        decode::decode(&heif::to_png(job, file)?, PictureKind::Png)
    } else {
        decode::decode(file, kind)
    };
    let (picture, mut changes) = picture.map_err(unreadable)?;
    if kind == PictureKind::Jpeg && stripped(file).is_some_and(|jpeg| jpeg.end.is_none()) {
        changes.push(CUT_OFF);
    }
    let was = (picture.width, picture.height);
    let has_transparency = matches!(picture.pixels, Pixels::Rgba(_));
    let is_flattened = has_transparency && wanted == Some(Format::Jpeg);
    let picture = if is_flattened {
        picture.opaque()
    } else {
        picture
    };

    let tells = tells(file, kind);
    let kept = match job.metadata {
        Metadata::Keep => tells.exif.as_deref().map(upright),
        Metadata::Remove => None,
    };
    let is_short = kept
        .as_ref()
        .is_none_or(|block| block.len() + EXIF.len() <= LONGEST_SEGMENT);
    let is_photo = matches!(kind, PictureKind::Jpeg | PictureKind::Heif);
    let formats = match wanted {
        Some(Format::Png) => &[Format::Png][..],
        None if has_transparency => &[Format::Png],
        Some(Format::Jpeg) if is_short => &[Format::Jpeg],
        None if is_photo && is_short => &[Format::Jpeg],
        None if is_photo => &[],
        None if is_short => &[Format::Png, Format::Jpeg],
        None => &[Format::Png],
        Some(Format::Jpeg) => &[],
    };
    if formats.is_empty() {
        let reason = "a JPEG file cannot keep that much metadata. Leave out --keep-metadata";
        return Err(unreadable(reason.to_owned()));
    }
    let best = search::best(&picture, formats, kept.as_deref(), job).ok_or_else(|| {
        Problem::Impossible {
            path: job.path.to_owned(),
            reason: Obstacle::NoRoom,
        }
    })?;
    let mut best = best;
    if kind == PictureKind::Png && best.is_exact {
        let same = match job.metadata {
            Metadata::Keep => Some(file.to_vec()),
            Metadata::Remove => png::stripped(file).map(|(bytes, _)| bytes),
        };
        // Some programs pack better than this one.
        if let Some(same) = same.filter(|same| same.len() < best.bytes.len()) {
            best.bytes = same;
            changes.clear();
        }
    }
    let mut fitted = described(best, kind, was, &changes);
    match job.metadata {
        Metadata::Remove => {
            fitted.removed = tells.traces;
            fitted.removed.extend(tells.outside);
        }
        // Only an EXIF block has the same place in every format.
        Metadata::Keep if !tells.outside.is_empty() => {
            let lost = format!("metadata outside of EXIF: {}", list(&tells.outside.names()));
            fitted.left_out.push(lost);
        }
        Metadata::Keep => {}
    }
    if kind == PictureKind::Tiff {
        fitted.left_out.extend(lost_pages(file));
    }
    if is_flattened {
        fitted.left_out.push("transparency".to_owned());
    }
    Ok(fitted)
}

/// The format that the user asked for by the ending of the output.
fn wanted(job: &Job, kind: PictureKind) -> Result<Option<Format>> {
    Ok(match job.destination.extension().as_deref() {
        None => None,
        Some("jpg" | "jpeg") => Some(Format::Jpeg),
        Some("png") => Some(Format::Png),
        Some(_) => {
            let is_photo = matches!(kind, PictureKind::Jpeg | PictureKind::Heif);
            return Err(Problem::Extension {
                path: job.path.to_owned(),
                is: if is_photo { "jpg" } else { "png" },
            });
        }
    })
}

/// Names the pages of a scan after the first one.
fn lost_pages(file: &[u8]) -> Option<String> {
    match pages(file) {
        0 | 1 => None,
        2 => Some("the second page".to_owned()),
        many => Some(format!("{} more pages", many - 1)),
    }
}

/// Stands in the output for a JPEG file without an end.
const CUT_OFF: &str = "cut off in the original";

/// The name of an image format when the file moves in a way that is not read.
fn animation(file: &[u8], kind: PictureKind) -> Option<&'static str> {
    let input = std::io::Cursor::new(file);
    match kind {
        PictureKind::Png => {
            let decoder = image::codecs::png::PngDecoder::new(input).ok()?;
            decoder.is_apng().ok()?.then_some("PNG")
        }
        PictureKind::Webp => {
            let decoder = image::codecs::webp::WebPDecoder::new(input).ok()?;
            decoder.has_animation().then_some("WebP")
        }
        _ => None,
    }
}

/// The same pixels, when leaving out the metadata is enough.
fn untouched(job: &Job, file: &[u8]) -> Option<Fitted> {
    let jpeg = stripped(file)?;
    let note = if jpeg.end.is_none() {
        format!(", {CUT_OFF}")
    } else {
        String::new()
    };
    let (bytes, removed) = match job.metadata {
        Metadata::Keep => (file.to_vec(), Traces::default()),
        Metadata::Remove => {
            let traces = jpeg.traces();
            (jpeg.bytes, traces)
        }
    };
    if !job.limit.admits(bytes.len() as u64) {
        return None;
    }
    let (width, height) = image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(file))
        .ok()?
        .dimensions();
    Some(Fitted {
        content: Content::Bytes(bytes),
        extension: "jpg",
        details: vec![Detail {
            name: "image",
            is: format!("JPEG {width}x{height}, pixels unchanged{note}"),
            was: None,
        }],
        removed,
        left_out: Vec::new(),
        similarity: None,
    })
}

struct Tells {
    /// What the EXIF block tells, and the block.
    traces: Traces,
    exif: Option<Vec<u8>>,
    /// What stands anywhere else.
    outside: Traces,
}

/// What the file says beside its pixels.
fn tells(file: &[u8], kind: PictureKind) -> Tells {
    let input = std::io::Cursor::new(file);
    let mut outside = Traces::default();
    let (exif, xmp) = match kind {
        PictureKind::Jpeg => {
            if let Some(jpeg) = stripped(file) {
                outside.extend(jpeg.outside);
            }
            (blocks(image::codecs::jpeg::JpegDecoder::new(input)).0, None)
        }
        PictureKind::Png => {
            outside.extend(png::traces(file));
            blocks(image::codecs::png::PngDecoder::new(input))
        }
        PictureKind::Webp => blocks(image::codecs::webp::WebPDecoder::new(input)),
        PictureKind::Tiff => {
            outside.extend(Traces::in_exif(file));
            (None, blocks(image::codecs::tiff::TiffDecoder::new(input)).1)
        }
        PictureKind::Heif => {
            let told = boxes::told(file);
            if told.is_unread {
                outside.add(Trace::Other);
            }
            (told.exif, told.xmp)
        }
        PictureKind::Gif => blocks(image::codecs::gif::GifDecoder::new(input)),
        PictureKind::Bmp => (None, None),
    };
    if let Some(packet) = xmp {
        outside.extend(Traces::in_xmp(&packet));
    }
    Tells {
        traces: exif.as_deref().map_or_default(Traces::in_exif),
        exif,
        outside,
    }
}

/// The EXIF block and the XMP packet that a decoder finds.
fn blocks(decoder: ImageResult<impl ImageDecoder>) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
    let Ok(mut decoder) = decoder else {
        return (None, None);
    };
    let exif = decoder.exif_metadata().ok().flatten();
    (exif, decoder.xmp_metadata().ok().flatten())
}

fn described(best: Encoded, kind: PictureKind, was: (u32, u32), changes: &Changes) -> Fitted {
    let name = match kind {
        PictureKind::Jpeg => "JPEG",
        PictureKind::Png => "PNG",
        PictureKind::Webp => "WebP",
        PictureKind::Gif => "GIF",
        PictureKind::Tiff => "TIFF",
        PictureKind::Bmp => "BMP",
        PictureKind::Heif => "HEIF",
    };
    let format = match best.format {
        Format::Jpeg => "JPEG",
        Format::Png => "PNG",
    };
    let size = format!("{format} {}x{}", best.size.0, best.size.1);
    let was = format!("{name} {}x{}", was.0, was.1);
    let is = if best.is_exact && changes.is_empty() {
        format!("{size}, pixels unchanged")
    } else {
        std::iter::once(size.as_str())
            .chain(changes.iter().copied())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let detail = Detail {
        name: "image",
        is,
        was: (size != was).then_some(was),
    };
    Fitted {
        content: Content::Bytes(best.bytes),
        extension: match best.format {
            Format::Jpeg => "jpg",
            Format::Png => "png",
        },
        details: vec![detail],
        removed: Traces::default(),
        left_out: Vec::new(),
        similarity: (!best.is_exact).then_some(best.similarity),
    }
}

/// The segments of a JPEG file for what is kept beside the pixels.
fn extra_segments(profile: Option<&Profile>, exif: Option<&[u8]>) -> Vec<u8> {
    let mut segments = Vec::new();
    if let Some(block) = exif {
        segment(&mut segments, APPLICATION_1, &[EXIF, block].concat());
    }
    if let Some(profile) = profile {
        segments.extend(crate::jpeg::container::profile_segments(&profile.0));
    }
    segments
}
