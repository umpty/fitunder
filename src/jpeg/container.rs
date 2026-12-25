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
const PROFILE: &[u8] = b"ICC_PROFILE\0";
/// What fits in a segment after the name of the profile and two numbers.
const PROFILE_PART: usize = 65_533 - PROFILE.len() - 2;

/// The same picture without what it tells, and what that was.
///
/// Orientation and colour stay, because the picture looks wrong without them.
/// `None` when the structure of the file is damaged.
pub(crate) fn stripped(file: &[u8]) -> Option<(Vec<u8>, Traces)> {
    let mut result = START_OF_IMAGE.to_be_bytes().to_vec();
    let mut traces = Traces::default();
    let mut rest = file.strip_prefix(&START_OF_IMAGE.to_be_bytes())?;
    loop {
        // Any number of fill bytes may stand before a marker.
        while rest.starts_with(&[0xff, 0xff]) {
            rest = &rest[1..];
        }
        let marker = u16::from_be_bytes(*rest.first_chunk()?);
        rest = &rest[2..];
        if marker == END_OF_IMAGE {
            result.extend(marker.to_be_bytes());
            if !rest.iter().all(|&byte| byte == 0) {
                traces.add(Trace::Other);
            }
            return Some((result, traces));
        }
        let length = usize::from(u16::from_be_bytes(*rest.first_chunk()?));
        let content = rest.get(2..length)?;
        rest = &rest[length..];
        match marker {
            APPLICATION_1 if content.starts_with(EXIF) => {
                let block = &content[EXIF.len()..];
                traces.extend(Traces::in_exif(block));
                if let Some(value) = orientation(block).filter(|&value| value != 1) {
                    let block = [EXIF, &only_orientation(value)].concat();
                    segment(&mut result, APPLICATION_1, &block);
                }
            }
            APPLICATION_0 | APPLICATION_14 => segment(&mut result, marker, content),
            APPLICATION_2 if content.starts_with(PROFILE) => {
                segment(&mut result, marker, content);
            }
            COMMENT => traces.add(Trace::Text),
            APPLICATION_0..=LAST_APPLICATION => traces.add(Trace::Other),
            0xff01..=0xffff => segment(&mut result, marker, content),
            _ => return None,
        }
        if marker == START_OF_SCAN {
            let end = end_of_scan(rest)?;
            result.extend(&rest[..end]);
            rest = &rest[end..];
        }
    }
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

        assert_eq!(stripped(&plain), Some((plain.clone(), Traces::default())));
        let (result, traces) = stripped(&told).unwrap();
        assert_eq!(result, turned);
        assert_eq!(traces.names(), ["descriptions", "other metadata"]);
    }

    #[test]
    fn keeps_the_profile() {
        let profile = vec![7; 70_000];
        let segments = profile_segments(&profile);
        assert_eq!(segments.len(), profile.len() + 2 * 18);
        let file = picture(&segments);
        assert_eq!(stripped(&file).unwrap().0, file);
    }

    #[test]
    fn damaged_files_are_refused_and_not_guessed() {
        let file = picture(&[]);
        for end in 0..file.len() - 2 {
            assert_eq!(stripped(&file[..end]), None, "{end}");
        }
    }
}
