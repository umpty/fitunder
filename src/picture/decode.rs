//! From an image file to upright pixels.

use std::io::Cursor;

use image::codecs::{bmp, gif, jpeg, png, tiff, webp};
use image::metadata::Orientation;
use image::{ColorType, DynamicImage, ImageDecoder, ImageError, Limits, RgbImage};

use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

use super::colour::{Profile, seen};
use super::{Changes, Picture, Pixels};
use crate::jpeg::LARGEST_SIDE;
use crate::kind::PictureKind;
use crate::metadata::orientation;

/// More than the largest camera sensors have, and little enough for the memory.
const MOST_PIXELS: u64 = 300_000_000;
/// What decoding may take at most, for the largest picture with 16 bits per value.
const MOST_MEMORY: u64 = MOST_PIXELS * 8;

/// Decodes a picture and turns it upright.
///
/// # Errors
///
/// Says why when the file is damaged or larger than any real picture.
pub(super) fn decode(bytes: &[u8], kind: PictureKind) -> Result<(Picture, Changes), String> {
    let input = Cursor::new(bytes);
    let explain = |error: ImageError| error.to_string();
    match kind {
        PictureKind::Jpeg => match printed(bytes) {
            Some(ink) => ink,
            None => read(jpeg::JpegDecoder::new(input).map_err(explain)?),
        },
        PictureKind::Png => {
            let decoder = png::PngDecoder::with_limits(input, limits()).map_err(explain)?;
            read(decoder)
        }
        PictureKind::Webp => {
            let decoder = webp::WebPDecoder::new(input).map_err(explain)?;
            read(decoder)
        }
        PictureKind::Gif => read(gif::GifDecoder::new(input).map_err(explain)?),
        PictureKind::Tiff => read(tiff::TiffDecoder::new(input).map_err(explain)?),
        PictureKind::Bmp => read(bmp::BmpDecoder::new(input).map_err(explain)?),
        PictureKind::Heif => Err("another program has to decode it first".to_owned()),
    }
}

/// Decodes a JPEG file in the four inks of a printer, or returns none when it
/// is an ordinary one.
fn printed(bytes: &[u8]) -> Option<Result<(Picture, Changes), String>> {
    let options = DecoderOptions::default()
        .set_max_width(LARGEST_SIDE as usize)
        .set_max_height(LARGEST_SIDE as usize)
        .set_strict_mode(false)
        .jpeg_set_out_colorspace(ColorSpace::CMYK);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    decoder.decode_headers().ok()?;
    let has_inks = matches!(
        decoder.input_colorspace(),
        Some(ColorSpace::CMYK | ColorSpace::YCCK)
    );
    let (width, height) = decoder.dimensions().filter(|_| has_inks)?;
    if (width * height) as u64 > MOST_PIXELS / 2 {
        return Some(Err(format!("{width}x{height} pixels are too many")));
    }
    let profile = decoder.icc_profile();
    let orientation = decoder
        .exif()
        .and_then(|block| Orientation::from_exif(orientation(block)?))
        .unwrap_or(Orientation::NoTransforms);
    Some(match decoder.decode() {
        Err(error) => Err(error.to_string()),
        Ok(mut inks) => {
            // Adobe stores how much paper is left and not how much ink there is.
            if is_by_adobe(bytes) {
                for value in &mut inks {
                    *value = !*value;
                }
            }
            let (pixels, change) = seen(&inks, profile.as_deref());
            let size = (width as u32, height as u32);
            let image = RgbImage::from_raw(size.0, size.1, pixels);
            image
                .ok_or_else(|| "its pixels are missing".to_owned())
                .map(|image| {
                    let mut image = DynamicImage::from(image);
                    image.apply_orientation(orientation);
                    let picture = Picture {
                        width: image.width(),
                        height: image.height(),
                        pixels: Pixels::Rgb(image.into_rgb8().into_raw()),
                        profile: None,
                    };
                    (picture, vec![change])
                })
        }
    })
}

fn is_by_adobe(bytes: &[u8]) -> bool {
    let pixels = bytes.windows(2).position(|pair| pair == [0xff, 0xda]);
    let head = &bytes[..pixels.unwrap_or(bytes.len())];
    head.windows(9)
        .any(|part| part.starts_with(&[0xff, 0xee]) && part.ends_with(b"Adobe"))
}

/// Decodes a JPEG file as it is stored, as documents show it.
pub(crate) fn plain_jpeg(bytes: &[u8]) -> Result<Picture, String> {
    let explain = |error: ImageError| error.to_string();
    let decoder = jpeg::JpegDecoder::new(Cursor::new(bytes)).map_err(explain)?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MOST_PIXELS {
        return Err("it is too large".to_owned());
    }
    let is_grey = decoder.color_type() == ColorType::L8;
    let image = DynamicImage::from_decoder(decoder).map_err(explain)?;
    let pixels = if is_grey {
        Pixels::Grey(image.into_luma8().into_raw())
    } else {
        Pixels::Rgb(image.into_rgb8().into_raw())
    };
    Ok(Picture {
        width,
        height,
        pixels,
        profile: None,
    })
}

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(LARGEST_SIDE);
    limits.max_image_height = Some(LARGEST_SIDE);
    limits.max_alloc = Some(MOST_MEMORY);
    limits
}

fn read(mut decoder: impl ImageDecoder) -> Result<(Picture, Changes), String> {
    let explain = |error: ImageError| error.to_string();
    decoder.set_limits(limits()).map_err(explain)?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MOST_PIXELS {
        return Err(format!(
            "{width}x{height} pixels are more than any camera makes"
        ));
    }
    if width == 0 || height == 0 {
        return Err("it has no pixels".to_owned());
    }
    let is_grey = matches!(
        decoder.color_type(),
        ColorType::L8 | ColorType::L16 | ColorType::La8 | ColorType::La16
    );
    let mut changes = Changes::new();
    let values = u16::from(decoder.color_type().channel_count());
    if decoder.color_type().bits_per_pixel() / values > 8 {
        changes.push("8 bits per colour");
    }
    let profile = decoder.icc_profile().ok().flatten();
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder).map_err(explain)?;
    image.apply_orientation(orientation);

    let pixels = if image.color().has_alpha() {
        let image = image.into_rgba8();
        if image.pixels().all(|pixel| pixel[3] == u8::MAX) {
            Pixels::Rgb(DynamicImage::from(image).into_rgb8().into_raw())
        } else {
            Pixels::Rgba(image.into_raw())
        }
    } else if is_grey {
        Pixels::Grey(image.into_luma8().into_raw())
    } else {
        Pixels::Rgb(image.into_rgb8().into_raw())
    };
    let (width, height) = match orientation {
        Orientation::Rotate90
        | Orientation::Rotate270
        | Orientation::Rotate90FlipH
        | Orientation::Rotate270FlipH => (height, width),
        _ => (width, height),
    };
    let mut picture = Picture {
        width,
        height,
        pixels,
        profile: None,
    };
    if let Some(profile) = profile {
        let (profile, is_converted) = Profile::settle(&profile, &mut picture.pixels);
        picture.profile = profile;
        if is_converted {
            changes.push("colours converted to sRGB");
        }
    }
    Ok((picture, changes))
}
