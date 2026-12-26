//! Writes PNG files, and reads what they tell.

use std::time::Duration;

use oxipng::{BitDepth, ColorType, Options, RawImage, StripChunks};

use super::palette::Indexed;
use super::{Picture, Pixels};
use crate::metadata::{Trace, Traces, only_orientation, orientation};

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

const START: &[u8] = b"\x89PNG\r\n\x1a\n";

/// Takes the name and the content of the next chunk, or none when it is cut off.
fn next_chunk<'a>(rest: &mut &'a [u8]) -> Option<(&'a [u8], &'a [u8])> {
    let (&length, body) = rest.split_first_chunk::<4>()?;
    let end = (u32::from_be_bytes(length) as usize).checked_add(4)?;
    let chunk = body.get(..end)?.split_at(4);
    *rest = body.get(end + 4..).unwrap_or_default();
    Some(chunk)
}

/// What the chunks beside the pixels tell.
pub(super) fn traces(file: &[u8]) -> Traces {
    let mut traces = Traces::default();
    let mut rest = file.get(START.len()..).unwrap_or_default();
    while let Some((name, content)) = next_chunk(&mut rest) {
        match name {
            b"tEXt" | b"zTXt" | b"iTXt" => {
                let keyword = content.split(|&byte| byte == 0).next().unwrap_or_default();
                traces.add_named(&String::from_utf8_lossy(keyword));
            }
            b"tIME" => traces.add(Trace::Date),
            _ => {}
        }
    }
    traces
}

/// The same pixels without what the file tells and what follows them, or none
/// when it is damaged.
pub(super) fn stripped(file: &[u8]) -> Option<(Vec<u8>, Traces)> {
    /// Without these the picture looks different or does not move.
    const NEEDED: [&[u8]; 18] = [
        b"IHDR", b"PLTE", b"IDAT", b"tRNS", b"gAMA", b"cHRM", b"sRGB", b"iCCP", b"cICP", b"mDCV",
        b"cLLI", b"sBIT", b"bKGD", b"pHYs", b"hIST", b"acTL", b"fcTL", b"fdAT",
    ];
    let mut traces = traces(file);
    let mut bytes = START.to_vec();
    let mut rest = file.strip_prefix(START)?;
    loop {
        let (name, content) = next_chunk(&mut rest)?;
        match name {
            b"IEND" => {
                chunk(&mut bytes, name, &[]);
                if rest.iter().any(|&byte| byte != 0) {
                    traces.add(Trace::Other);
                }
                return Some((bytes, traces));
            }
            b"eXIf" => {
                traces.extend(Traces::in_exif(content));
                if let Some(value) = orientation(content).filter(|&value| value != 1) {
                    chunk(&mut bytes, name, &only_orientation(value));
                }
            }
            _ if NEEDED.contains(&name) => chunk(&mut bytes, name, content),
            b"tEXt" | b"zTXt" | b"iTXt" | b"tIME" => {}
            // A capital says that no reader can do without it.
            _ if name[0].is_ascii_uppercase() => return None,
            _ => traces.add(Trace::Other),
        }
    }
}

fn chunk(file: &mut Vec<u8>, name: &[u8], content: &[u8]) {
    file.extend((content.len() as u32).to_be_bytes());
    let start = file.len();
    file.extend(name);
    file.extend(content);
    file.extend(checksum(&file[start..]).to_be_bytes());
}

fn checksum(data: &[u8]) -> u32 {
    !data.iter().fold(u32::MAX, |sum, &byte| {
        (0..8).fold(sum ^ u32::from(byte), |sum, _| {
            sum >> 1 ^ if sum & 1 == 1 { 0xedb8_8320 } else { 0 }
        })
    })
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

    #[test]
    fn keeps_the_pixels_and_nothing_that_tells() {
        let mut file = START.to_vec();
        for (name, content) in [
            (b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 0, 0, 0, 0][..]),
            (b"gAMA", &[0, 0, 177, 143]),
        ] {
            chunk(&mut file, name, content);
        }
        let mut plain = file.clone();
        chunk(&mut plain, b"eXIf", &only_orientation(6));
        chunk(&mut file, b"tEXt", b"Author\0me");
        chunk(&mut file, b"eXIf", &only_orientation(6));
        chunk(&mut file, b"maKe", b"camera");
        for (name, content) in [(b"IDAT", &b"pixels"[..]), (b"IEND", b"")] {
            chunk(&mut file, name, content);
            chunk(&mut plain, name, content);
        }
        assert!(file.ends_with(b"\0\0\0\0IEND\xaeB`\x82"));
        assert_eq!(stripped(&plain), Some((plain.clone(), Traces::default())));
        file.extend(b"and more");
        let (bytes, traces) = stripped(&file).unwrap();
        assert_eq!(bytes, plain);
        assert_eq!(traces.names(), ["author", "other metadata"]);
        for end in 0..file.len() - 12 {
            let _ = stripped(&file[..end]);
        }
        chunk(&mut plain, b"WHAT", b"");
        assert_eq!(stripped(&plain[..plain.len() - 24]), None);
    }
}
