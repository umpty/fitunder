//! Images: found with the best similarity that a size allows.

mod colour;
mod decode;
mod heif;
mod palette;
mod png;
mod search;
pub(crate) mod similarity;

use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::{AnimationDecoder, ImageDecoder};

use crate::fitted::{Content, Detail, Fitted, Job};
use crate::jpeg::container::{APPLICATION_1, EXIF, stripped};
use crate::jpeg::{Layout, segment};
use crate::kind::PictureKind;
use crate::metadata::{Metadata, Traces, pages, upright};
use crate::problem::{Obstacle, Problem, Result};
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

/// Finds the version of an image that is closest to it and under the limit.
pub(crate) fn fit(job: &Job, file: &[u8], kind: PictureKind) -> Result<Fitted> {
    let wanted = match job.destination.extension().as_deref() {
        None => None,
        Some("jpg" | "jpeg") => Some(Format::Jpeg),
        Some("png") => Some(Format::Png),
        Some(_) => {
            return Err(Problem::Extension {
                path: job.path.to_owned(),
                is: if matches!(kind, PictureKind::Jpeg | PictureKind::Heif) {
                    "jpg"
                } else {
                    "png"
                },
            });
        }
    };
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
    let (picture, changes) = picture.map_err(unreadable)?;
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
    let formats = match wanted {
        Some(Format::Jpeg) => &[Format::Jpeg][..],
        Some(Format::Png) => &[Format::Png],
        None if has_transparency => &[Format::Png],
        None if matches!(kind, PictureKind::Jpeg | PictureKind::Heif) => &[Format::Jpeg],
        None => &[Format::Png, Format::Jpeg],
    };
    let best = search::best(&picture, formats, kept.as_deref(), job).ok_or_else(|| {
        Problem::Impossible {
            path: job.path.to_owned(),
            reason: Obstacle::NoRoom,
        }
    })?;
    let removed = match job.metadata {
        Metadata::Keep => Traces::default(),
        Metadata::Remove => tells.traces,
    };
    let mut fitted = described(best, kind, was, &changes);
    fitted.removed = removed;
    let pages = if kind == PictureKind::Tiff {
        pages(file)
    } else {
        1
    };
    match pages {
        0 | 1 => {}
        2 => fitted.left_out.push("the second page".to_owned()),
        _ => fitted.left_out.push(format!("{} more pages", pages - 1)),
    }
    if is_flattened {
        fitted.left_out.push("transparency".to_owned());
    }
    Ok(fitted)
}

/// The same pixels, when leaving out the metadata is enough.
fn untouched(job: &Job, file: &[u8]) -> Option<Fitted> {
    let (bytes, removed) = match job.metadata {
        Metadata::Keep => (file.to_vec(), Traces::default()),
        Metadata::Remove => stripped(file)?,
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
            is: format!("JPEG {width}x{height}, pixels unchanged"),
            was: None,
        }],
        removed,
        left_out: Vec::new(),
        similarity: None,
    })
}

struct Tells {
    traces: Traces,
    exif: Option<Vec<u8>>,
}

/// What the file says beside its pixels.
fn tells(file: &[u8], kind: PictureKind) -> Tells {
    let mut traces = Traces::default();
    let mut exif = None;
    match kind {
        PictureKind::Jpeg => {
            if let Some((_, found)) = stripped(file) {
                traces.extend(found);
            }
            let decoder = image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(file));
            exif = decoder
                .ok()
                .and_then(|mut decoder| decoder.exif_metadata().ok()?);
        }
        PictureKind::Png => {
            traces.extend(png::traces(file));
            let decoder = image::codecs::png::PngDecoder::new(std::io::Cursor::new(file));
            exif = decoder
                .ok()
                .and_then(|mut decoder| decoder.exif_metadata().ok()?);
        }
        PictureKind::Webp => {
            let decoder = image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(file));
            exif = decoder
                .ok()
                .and_then(|mut decoder| decoder.exif_metadata().ok()?);
        }
        PictureKind::Tiff => traces.extend(Traces::in_exif(file)),
        PictureKind::Heif => exif = heif::exif(file).map(<[u8]>::to_vec),
        PictureKind::Gif | PictureKind::Bmp => {}
    }
    if let Some(block) = &exif {
        traces.extend(Traces::in_exif(block));
    }
    Tells { traces, exif }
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
    let is = format!("{format} {}x{}", best.size.0, best.size.1);
    let was = format!("{name} {}x{}", was.0, was.1);
    let detail = if best.is_exact {
        Detail {
            name: "image",
            is: if changes.is_empty() {
                format!("{is}, pixels unchanged")
            } else {
                format!("{is}, {}", changes.join(", "))
            },
            was: (name != format).then_some(was),
        }
    } else {
        Detail::new("image", is, was)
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
