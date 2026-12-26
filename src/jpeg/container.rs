//! Reads the segments of an existing JPEG file and leaves out what tells about
//! its author, without touching the pixels.

use super::{APPLICATION_0, END_OF_IMAGE, START_OF_IMAGE, START_OF_SCAN, segment};
use crate::metadata::{Trace, Traces, only_orientation, orientation};

pub(crate) const APPLICATION_1: u16 = 0xffe1;
const APPLICATION_2: u16 = 0xffe2;
const APPLICATION_14: u16 = 0xffee;
const LAST_APPLICATION: u16 = 0xffef;
const COMMENT: u16 = 0xfffe;
const RESTARTS: std::ops::RangeInclusive<u8> = 0xd0..=0xd7;

pub(crate) const EXIF: &[u8] = b"Exif\0\0";
const XMP: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const PROFILE: &[u8] = b"ICC_PROFILE\0";
/// What fits in a segment after the name of the profile and two numbers.
const PROFILE_PART: usize = 65_533 - PROFILE.len() - 2;

/// The same picture without what it tells.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Stripped {
    pub(crate) bytes: Vec<u8>,
    /// What the EXIF block told.
    pub(crate) exif: Traces,
    /// What stood anywhere else.
    pub(crate) outside: Traces,
    /// Where the picture ends in the original, or none when its end is missing.
    pub(crate) end: Option<usize>,
}

impl Stripped {
    pub(crate) fn traces(&self) -> Traces {
        let mut traces = self.exif.clone();
        traces.extend(self.outside.clone());
        traces
    }
}

/// Leaves out what a file tells, and everything that comes after the picture.
///
/// Orientation and colour stay, because the picture looks wrong without them.
/// `None` when the structure before the pixels is damaged.
pub(crate) fn stripped(file: &[u8]) -> Option<Stripped> {
    let mut result = without_traces(file)?;
    if result
        .end
        .is_some_and(|end| file[end..].iter().any(|&byte| byte != 0))
    {
        result.outside.add(Trace::Other);
    }
    Some(result)
}

/// The same for a picture that other data may follow.
pub(crate) fn without_traces(file: &[u8]) -> Option<Stripped> {
    let mut result = Stripped {
        bytes: START_OF_IMAGE.to_be_bytes().to_vec(),
        exif: Traces::default(),
        outside: Traces::default(),
        end: None,
    };
    let mut rest = file.strip_prefix(&START_OF_IMAGE.to_be_bytes())?;
    let mut has_pixels = false;
    loop {
        // Any number of fill bytes may stand before a marker.
        while rest.starts_with(&[0xff, 0xff]) {
            rest = &rest[1..];
        }
        let marker = rest.first_chunk().map(|&marker| u16::from_be_bytes(marker));
        if marker == Some(END_OF_IMAGE) {
            result.bytes.extend(END_OF_IMAGE.to_be_bytes());
            result.end = Some(file.len() - rest.len() + 2);
            return Some(result);
        }
        let Some((marker, content)) = next_segment(&mut rest) else {
            // Viewers show what there is of a picture that was cut off.
            return has_pixels.then_some(result);
        };
        match marker {
            APPLICATION_1 if content.starts_with(EXIF) => {
                let block = &content[EXIF.len()..];
                result.exif.extend(Traces::in_exif(block));
                if let Some(value) = orientation(block).filter(|&value| value != 1) {
                    let block = [EXIF, &only_orientation(value)].concat();
                    segment(&mut result.bytes, APPLICATION_1, &block);
                }
            }
            APPLICATION_1 if content.starts_with(XMP) => {
                result.outside.extend(Traces::in_xmp(content));
            }
            APPLICATION_0 | APPLICATION_14 => segment(&mut result.bytes, marker, content),
            APPLICATION_2 if content.starts_with(PROFILE) => {
                segment(&mut result.bytes, marker, content);
            }
            COMMENT => result.outside.add(Trace::Text),
            APPLICATION_0..=LAST_APPLICATION => result.outside.add(Trace::Other),
            _ => segment(&mut result.bytes, marker, content),
        }
        if marker == START_OF_SCAN {
            has_pixels = true;
            let end = end_of_scan(rest).unwrap_or(rest.len());
            result.bytes.extend(&rest[..end]);
            rest = &rest[end..];
        }
    }
}

/// Whether the programs of Adobe, or one like them, wrote the file.
pub(crate) fn is_by_adobe(file: &[u8]) -> bool {
    let mut rest = file.get(2..).unwrap_or_default();
    loop {
        while rest.starts_with(&[0xff, 0xff]) {
            rest = &rest[1..];
        }
        match next_segment(&mut rest) {
            Some((APPLICATION_14, content)) if content.starts_with(b"Adobe") => return true,
            None | Some((START_OF_SCAN, _)) => return false,
            Some(_) => {}
        }
    }
}

/// Takes the next marker with its content, unless the file is damaged there.
fn next_segment<'a>(rest: &mut &'a [u8]) -> Option<(u16, &'a [u8])> {
    let marker = u16::from_be_bytes(*rest.first_chunk()?);
    let length = usize::from(u16::from_be_bytes(*rest.get(2..)?.first_chunk()?));
    let content = rest.get(4..2 + length)?;
    *rest = &rest[2 + length..];
    (0xff01..0xffff)
        .contains(&marker)
        .then_some((marker, content))
}

/// Where the next marker after the coded pixels is.
fn end_of_scan(data: &[u8]) -> Option<usize> {
    let is_marker = |pair: &[u8]| pair[0] == 0xff && pair[1] != 0 && !RESTARTS.contains(&pair[1]);
    data.windows(2).position(is_marker)
}

/// The segments that hold a colour profile.
pub(crate) fn profile_segments(profile: &[u8]) -> Vec<u8> {
    let parts: Vec<&[u8]> = profile.chunks(PROFILE_PART).collect();
    let mut segments = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        let numbers = [index as u8 + 1, parts.len() as u8];
        segment(
            &mut segments,
            APPLICATION_2,
            &[PROFILE, &numbers, part].concat(),
        );
    }
    segments
}

#[cfg(test)]
mod tests {
    use super::super::{Coefficients, Colour, Layout};
    use super::*;

    fn picture(segments: &[u8]) -> Vec<u8> {
        let pixels: Vec<u8> = (0..32 * 32 * 3).map(|index| (index % 256) as u8).collect();
        Coefficients::new(&pixels, (32, 32), Layout::Rgb, Colour::Full, 1).encode(0.5, segments)
    }

    #[test]
    fn removes_everything_but_what_the_eye_needs() {
        let plain = picture(&[]);
        let mut segments = Vec::new();
        let block = [EXIF, &only_orientation(6)].concat();
        segment(&mut segments, APPLICATION_1, &block);
        let turned = picture(&segments);
        segment(
            &mut segments,
            APPLICATION_1,
            b"http://ns.adobe.com/xap/1.0/\0<x/>",
        );
        segment(&mut segments, 0xffed, b"Photoshop 3.0\0");
        segment(&mut segments, COMMENT, b"at home");
        let mut told = picture(&segments);
        told.extend(b"a second picture or a film");

        let same = stripped(&plain).unwrap();
        assert_eq!((&same.bytes, same.end), (&plain, Some(plain.len())));
        assert!(same.traces().is_empty());
        let result = stripped(&told).unwrap();
        assert_eq!(result.bytes, turned);
        assert_eq!(result.traces().names(), ["descriptions", "other metadata"]);
    }

    #[test]
    fn finds_the_mark_of_adobe_behind_a_small_picture() {
        let mut segments = Vec::new();
        segment(
            &mut segments,
            APPLICATION_1,
            &[EXIF, &picture(&[])].concat(),
        );
        assert!(!is_by_adobe(&picture(&segments)));
        segment(&mut segments, APPLICATION_14, b"Adobe\0d");
        assert!(is_by_adobe(&picture(&segments)));
        assert!(!is_by_adobe(b"") && !is_by_adobe(b"\xff\xd8\xff\xee\0"));
    }

    #[test]
    fn keeps_the_profile() {
        let profile = vec![7; 70_000];
        let segments = profile_segments(&profile);
        assert_eq!(segments.len(), profile.len() + 2 * 18);
        let file = picture(&segments);
        assert_eq!(stripped(&file).unwrap().bytes, file);
    }

    #[test]
    fn a_picture_that_was_cut_off_is_known_as_such() {
        let file = picture(&[]);
        let scan = START_OF_SCAN.to_be_bytes();
        let pixels = file.windows(2).position(|pair| pair == scan).unwrap();
        for end in 0..file.len() {
            let result = stripped(&file[..end]);
            if end < pixels {
                assert_eq!(result, None, "{end}");
            } else if let Some(result) = result {
                assert_eq!(result.end, None, "{end}");
            }
        }
        assert!(stripped(&file[..file.len() - 9]).is_some());
    }
}
