//! Pictures and other files inside a video or sound, which can tell as much as
//! the file around them.

use std::ffi::OsString;
use std::fs;

use super::Work;
use super::probe::{Track, TrackKind};
use crate::metadata::{Metadata, Traces};
use crate::picture;
use crate::problem::{Problem, Result};

/// The tag that holds a cover in Ogg. ffmpeg reads it as a picture and does not
/// write it back.
pub(super) const COVER_TAG: &str = "METADATA_BLOCK_PICTURE";

/// A file from inside the original, in the workspace.
#[derive(Debug)]
pub(super) struct Enclosed<'a> {
    pub(super) track: &'a Track,
    pub(super) name: String,
    /// What a new attachment has to be called, for a picture.
    pub(super) called: Option<(String, &'static str)>,
    pub(super) traces: Traces,
}

impl Work<'_> {
    /// Takes out covers and attachments, and cleans them unless the metadata is
    /// kept. Those that cannot be cleaned are not among the result.
    pub(super) fn enclosed<'a>(&self, inside: &[&'a Track]) -> Result<Vec<Enclosed<'a>>> {
        if inside.is_empty() {
            return Ok(Vec::new());
        }
        let mut input: Vec<OsString> = Vec::new();
        let mut options = Vec::new();
        for track in inside {
            let index = track.index;
            if track.kind == TrackKind::Attachment {
                input.extend([
                    format!("-dump_attachment:{index}").into(),
                    raw(track).into(),
                ]);
            } else {
                options.extend(["-map".to_owned(), format!("0:{index}")]);
                options.extend(["-c", "copy", "-frames:v", "1", "-f", "data"].map(str::to_owned));
                options.push(raw(track));
            }
        }
        // Without any output the attachments are written and yet it fails.
        for index in self.media.main_tracks().into_iter().take(1) {
            options.extend(["-map".to_owned(), format!("0:{index}")]);
            options.extend(["-c", "copy", "-t", "0", "-f", "null", "-"].map(str::to_owned));
        }
        input.extend(self.input.arguments());
        let options: Vec<&str> = options.iter().map(String::as_str).collect();
        self.ffmpeg.encode(&[input], &options, |_| {})?;

        let mut enclosed = Vec::new();
        for &track in inside {
            let path = self.job.workspace.path(&raw(track));
            let Ok(file) = fs::read(&path) else {
                continue;
            };
            let is_kept = self.job.metadata == Metadata::Keep;
            if is_kept || track.kind == TrackKind::Attachment && is_font(&file) {
                enclosed.push(Enclosed {
                    track,
                    name: raw(track),
                    called: None,
                    traces: Traces::default(),
                });
                continue;
            }
            let Some((bytes, told, ending)) = picture::cleaned(&file) else {
                continue;
            };
            let number = enclosed.iter().filter(|one| one.called.is_some()).count();
            let called = match number {
                0 => format!("cover.{ending}"),
                _ => format!("cover{}.{ending}", number + 1),
            };
            let name = format!("clean-{}.{ending}", track.index);
            let path = self.job.workspace.path(&name);
            fs::write(&path, bytes).map_err(|source| Problem::Write { path, source })?;
            enclosed.push(Enclosed {
                track,
                name,
                called: Some((
                    called,
                    if ending == "jpg" {
                        "image/jpeg"
                    } else {
                        "image/png"
                    },
                )),
                traces: told,
            });
        }
        Ok(enclosed)
    }

    /// The value of [`COVER_TAG`] for a cover.
    pub(super) fn cover_value(&self, cover: &Enclosed) -> Result<String> {
        let path = self.job.workspace.path(&cover.name);
        let picture = fs::read(&path).map_err(|source| Problem::Read { path, source })?;
        let kind = match cover.track.codec.as_str() {
            "mjpeg" => "image/jpeg".to_owned(),
            codec => format!("image/{codec}"),
        };
        Ok(base_64(&block(&picture, &kind, cover.track.size)))
    }
}

fn raw(track: &Track) -> String {
    format!("inside-{}", track.index)
}

/// A font tells who drew its letters, and subtitles need it as it is.
fn is_font(file: &[u8]) -> bool {
    [b"\0\x01\0\0", b"OTTO", b"ttcf", b"true", b"wOFF", b"wOF2"]
        .iter()
        .any(|magic| file.starts_with(*magic))
}

/// A picture in the way of FLAC.
fn block(picture: &[u8], mime: &str, (width, height): (u32, u32)) -> Vec<u8> {
    const FRONT_COVER: u32 = 3;
    const BITS_PER_PIXEL: u32 = 24;
    let mut block = Vec::new();
    let mut add = |number: u32| block.extend(number.to_be_bytes());
    add(FRONT_COVER);
    add(mime.len() as u32);
    block.extend(mime.bytes());
    // It has no description, and no palette.
    for number in [0, width, height, BITS_PER_PIXEL, 0, picture.len() as u32] {
        block.extend(number.to_be_bytes());
    }
    block.extend(picture);
    block
}

fn base_64(data: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(data.len().div_ceil(3) * 4);
    for group in data.chunks(3) {
        let bits = (0..3).fold(0, |bits, index| {
            bits << 8 | usize::from(group.get(index).copied().unwrap_or(0))
        });
        for index in 0..4 {
            text.push(if index <= group.len() {
                char::from(DIGITS[bits >> (18 - 6 * index) & 63])
            } else {
                '='
            });
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_base_64() {
        let texts = [&b""[..], b"f", b"fo", b"foo", b"\xff\xfe\xfd\xfc"].map(base_64);
        assert_eq!(texts, ["", "Zg==", "Zm8=", "Zm9v", "//79/A=="]);
    }

    #[test]
    fn knows_a_font() {
        assert!(is_font(b"OTTO\0\x0b") && is_font(b"\0\x01\0\0\0"));
        assert!(!is_font(b"%PDF-1.7") && !is_font(b""));
    }
}
