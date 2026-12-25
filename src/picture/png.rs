//! Writes PNG files, and reads what they tell.

use std::time::Duration;

use oxipng::{BitDepth, ColorType, Options, RawImage, StripChunks};

use super::palette::Indexed;
use super::{Picture, Pixels};
use crate::metadata::{Trace, Traces};

/// How hard the writer tries, from 0 to 6.
#[derive(Debug, Clone, Copy)]
pub(super) enum Effort {
    /// To see how large a version is.
    Quick = 1,
    /// For the version that is kept.
    Thorough = 4,
}

/// After this time the smallest version found so far is taken.
const PATIENCE: Duration = Duration::from_secs(20);

/// Everything that a file holds beside its pixels.
#[derive(Clone, Copy)]
pub(super) struct Extras<'a> {
    pub(super) profile: Option<&'a [u8]>,
    pub(super) exif: Option<&'a [u8]>,
}

/// Writes a picture without losing anything.
pub(super) fn exact(picture: &Picture, extras: Extras, effort: Effort) -> Option<Vec<u8>> {
    let colour = match picture.pixels {
        Pixels::Grey(_) => ColorType::Grayscale {
            transparent_shade: None,
        },
        Pixels::Rgb(_) => ColorType::RGB {
            transparent_color: None,
        },
        Pixels::Rgba(_) => ColorType::RGBA,
    };
    let size = (picture.width, picture.height);
    write(
        size,
        colour,
        picture.pixels.values().to_vec(),
        extras,
        effort,
    )
}

/// Writes a picture with a palette.
pub(super) fn indexed(
    size: (u32, u32),
    image: &Indexed,
    extras: Extras,
    effort: Effort,
) -> Option<Vec<u8>> {
    let palette = image.palette.iter().map(|&colour| colour.into()).collect();
    let colour = ColorType::Indexed { palette };
    write(size, colour, image.indices.clone(), extras, effort)
}

fn write(
    (width, height): (u32, u32),
    colour: ColorType,
    data: Vec<u8>,
    extras: Extras,
    effort: Effort,
) -> Option<Vec<u8>> {
    let mut image = RawImage::new(width, height, colour, BitDepth::Eight, data).ok()?;
    if let Some(profile) = extras.profile {
        image.add_icc_profile(profile);
    }
    if let Some(exif) = extras.exif {
        image.add_png_chunk(*b"eXIf", exif.to_vec());
    }
    let mut options = Options::from_preset(effort as u8);
    options.strip = StripChunks::None;
    options.optimize_alpha = true;
    options.timeout = Some(PATIENCE);
    image.create_optimized_png(&options).ok()
}

/// What the chunks beside the pixels tell.
pub(super) fn traces(file: &[u8]) -> Traces {
    let mut traces = Traces::default();
    let mut rest = file.get(8..).unwrap_or_default();
    while let Some((&length, body)) = rest.split_first_chunk::<4>() {
        let length = u32::from_be_bytes(length) as usize;
        let Some(content) = length.checked_add(4).and_then(|end| body.get(..end)) else {
            break;
        };
        let (name, content) = content.split_at(4);
        match name {
            b"tEXt" | b"zTXt" | b"iTXt" => {
                let keyword = content.split(|&byte| byte == 0).next().unwrap_or_default();
                traces.add_named(&String::from_utf8_lossy(keyword));
            }
            b"tIME" => traces.add(Trace::Date),
            _ => {}
        }
        rest = body.get(length + 8..).unwrap_or_default();
    }
    traces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_chunks_tell() {
        let mut file = b"\x89PNG\r\n\x1a\n".to_vec();
        for (name, content) in [
            (b"tEXt", &b"Author\0me"[..]),
            (b"iTXt", b"XML:com.adobe.xmp\0"),
            (b"tIME", b"1234567"),
            (b"IDAT", b""),
        ] {
            file.extend((content.len() as u32).to_be_bytes());
            file.extend(name);
            file.extend(content);
            file.extend([0; 4]);
        }
        assert_eq!(traces(&file).names(), ["date", "author", "other metadata"]);
        file.extend(u32::MAX.to_be_bytes());
        file.extend(b"tEXt");
        assert_eq!(traces(&file).names().len(), 3);
        assert_eq!(traces(b"").names().len(), 0);
    }
}
