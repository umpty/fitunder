//! The same streams without what they tell, for a file that fits already.

use std::ffi::OsString;
use std::fmt::Write;
use std::fs;

use super::cover::{COVER_TAG, Enclosed};
use super::ffmpeg::Input;
use super::plan::{Target, is_shown_everywhere};
use super::probe::{Media, Track, TrackKind, Video};
use super::{Work, size_of};
use crate::fitted::{Content, Detail, Fitted};
use crate::metadata::Metadata;
use crate::problem::{Problem, Result};

const TAGS: &str = "tags.txt";
const COPY: &str = "copy";

/// A container, and which tracks go into it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Plan {
    ending: &'static str,
    muxer: &'static str,
    tracks: Vec<usize>,
    /// Whether every place that was asked for can play it.
    is_suitable: bool,
}

impl Plan {
    /// Decides whether a copy will do. `format` is the container of the
    /// original and `wanted` the ending that the user gave.
    fn new(media: &Media, format: &str, wanted: Option<&str>, target: Target) -> Option<Self> {
        let suitable = Self::suitable(media, format, target);
        if let Some(plan) = suitable
            && wanted.is_none_or(|wanted| wanted == plan.ending)
        {
            return Some(plan);
        }
        // Who names another kind of file gets that, with everything in it.
        let (ending, muxer) = match (format, wanted?) {
            ("mov", "mov") => ("mov", "mov"),
            ("matroska", "mkv") => ("mkv", "matroska"),
            ("matroska", "webm") => ("webm", "webm"),
            ("flac", "flac") => ("flac", "flac"),
            ("ogg", "ogg") => ("ogg", "ogg"),
            ("ogg", "opus") => ("opus", "opus"),
            _ => return None,
        };
        let has_place = |track: &&Track| match track.kind {
            TrackKind::Attachment => muxer == "matroska",
            TrackKind::Subtitle => muxer != "webm" || track.codec == "webvtt",
            TrackKind::Cover => !matches!(muxer, "webm" | "mov"),
            TrackKind::Video | TrackKind::Audio => true,
        };
        Some(Self {
            ending,
            muxer,
            tracks: indices(media.tracks.iter().filter(has_place)),
            is_suitable: ending == "mov" && Self::suitable(media, format, target).is_some(),
        })
    }

    fn suitable(media: &Media, format: &str, target: Target) -> Option<Self> {
        let sound = media.audio.as_ref().map(|audio| audio.codec.as_str());
        let Some(video) = &media.video else {
            return Self::sound(media, format, sound?, target);
        };
        let is_ordinary = is_shown_everywhere(video);
        let (ending, muxer) = match (format, target, video.codec.as_str(), sound) {
            _ if !is_ordinary => return None,
            ("mov" | "matroska", _, "H.264", None | Some("AAC"))
            | ("mov", Target::Web, "AV1" | "VP9", None | Some("AAC" | "Opus" | "MP3")) => {
                ("mp4", "mp4")
            }
            ("matroska", Target::Web, "AV1" | "VP8" | "VP9", None | Some("Opus" | "Vorbis")) => {
                ("webm", "webm")
            }
            _ => return None,
        };
        let is_kept = |track: &&Track| {
            track.index == video.index
                || track.kind == TrackKind::Cover && muxer == "mp4"
                || track.kind == TrackKind::Audio && Some(track.codec.as_str()) == sound
        };
        Some(Self {
            ending,
            muxer,
            tracks: indices(media.tracks.iter().filter(is_kept)),
            is_suitable: true,
        })
    }

    fn sound(media: &Media, format: &str, codec: &str, target: Target) -> Option<Self> {
        let (ending, muxer) = match (format, target, codec) {
            ("mov" | "aac", _, "AAC") => ("m4a", "ipod"),
            ("mp3", _, "MP3") => ("mp3", "mp3"),
            ("wav", _, "PCM") => ("wav", "wav"),
            ("flac", Target::Web, "FLAC") => ("flac", "flac"),
            ("ogg", Target::Web, "Opus" | "Vorbis") => ("ogg", "ogg"),
            _ => return None,
        };
        let is_kept = |track: &&Track| {
            matches!(track.kind, TrackKind::Audio | TrackKind::Cover)
                && (track.kind == TrackKind::Audio || muxer != "wav")
        };
        Some(Self {
            ending,
            muxer,
            tracks: indices(media.tracks.iter().filter(is_kept)),
            is_suitable: true,
        })
    }
}

fn indices<'a>(tracks: impl Iterator<Item = &'a Track>) -> Vec<usize> {
    tracks.map(|track| track.index).collect()
}

impl Work<'_> {
    /// Copies the streams when the result suits its place, or when the user
    /// named the kind of file that it is.
    pub(super) fn copied(&self, format: &str) -> Result<Option<Fitted>> {
        let wanted = self.job.destination.extension();
        let Some(plan) = Plan::new(&self.media, format, wanted.as_deref(), self.target) else {
            return Ok(None);
        };
        self.job.destination.check(plan.ending)?;

        // One picture for each chapter has no place in what ffmpeg writes.
        let tracks = self.media.tracks.iter();
        let (inside, streams): (Vec<&Track>, Vec<&Track>) = tracks
            .filter(|track| plan.tracks.contains(&track.index) && !track.is_timed)
            .partition(|track| matches!(track.kind, TrackKind::Cover | TrackKind::Attachment));
        let Ok(mut enclosed) = self.enclosed(&inside) else {
            return Ok(None);
        };
        if is_ogg(plan.muxer) {
            // ffmpeg writes a tag only once.
            enclosed.truncate(1);
        }

        let Ok((inputs, options)) = self.arranged(plan.muxer, &streams, &enclosed) else {
            return Ok(None);
        };
        let options: Vec<&str> = options.iter().map(String::as_str).collect();
        // Some streams cannot be copied. They are encoded like in a large file.
        if self.ffmpeg.encode(&inputs, &options, |_| {}).is_err() {
            return Ok(None);
        }
        let path = self.job.workspace.path(COPY);
        if !self.job.limit.admits(size_of(&path)?) {
            return Ok(None);
        }
        let note = if plan.is_suitable {
            "unchanged"
        } else {
            "unchanged, which not every device plays"
        };
        let detail = |(name, is): (_, String)| Detail {
            name,
            is: format!("{is}, {note}"),
            was: None,
        };
        let video = self
            .media
            .video
            .as_ref()
            .map(|video| ("video", shown(video)));
        let audio = self.media.audio.as_ref();
        let audio = audio.map(|audio| ("audio", audio.codec.clone()));
        let mut removed = self.removed();
        let mut kept: Vec<usize> = streams.iter().map(|track| track.index).collect();
        for one in enclosed {
            kept.push(one.track.index);
            removed.extend(one.traces);
        }
        let mut left_out = self.media.left_out(&kept, plan.muxer != "webm");
        if self.has_cover_instead_of_tags(plan.muxer, kept.len() - streams.len()) {
            let input = Input::new(&path, "mov")?;
            let result = Media::read(&self.ffmpeg.probe(&input)?);
            let result = result.map_or_default(|media| media.tags);
            match self.media.tags.difference(&result).count() {
                0 => {}
                1 => left_out.push("a tag".to_owned()),
                count => left_out.push(format!("{count} tags")),
            }
        }
        Ok(Some(Fitted {
            content: Content::File(path),
            extension: plan.ending,
            details: video.into_iter().chain(audio).map(detail).collect(),
            removed,
            left_out,
            similarity: None,
        }))
    }

    /// Whether the usual tags are all that is kept, because ffmpeg writes either
    /// any tag or a cover.
    fn has_cover_instead_of_tags(&self, muxer: &str, covers: usize) -> bool {
        self.job.metadata == Metadata::Keep && matches!(muxer, "mp4" | "ipod") && covers > 0
    }

    /// The inputs and options that put these parts together.
    fn arranged(
        &self,
        muxer: &str,
        streams: &[&Track],
        enclosed: &[Enclosed],
    ) -> Result<(Vec<Vec<OsString>>, Vec<String>)> {
        let is_kept = self.job.metadata == Metadata::Keep;
        let mut inputs = vec![self.input.arguments()];
        let mut maps: Vec<String> = Vec::new();
        let mut options: Vec<String> = Vec::new();
        let mut add = |parts: &[&str]| options.extend(parts.iter().map(|&part| part.to_owned()));
        let mut place = 0;
        for track in streams {
            maps.extend(["-map".to_owned(), format!("0:{}", track.index)]);
            if !is_kept {
                for (name, value) in track.needed_tags() {
                    add(&[&format!("-metadata:s:{place}"), &format!("{name}={value}")]);
                }
            }
            place += 1;
        }
        let mut tags = String::new();
        for one in enclosed {
            if is_ogg(muxer) {
                let _ = writeln!(tags, "{COVER_TAG}={}", escaped(&self.cover_value(one)?));
                continue;
            }
            if muxer == "matroska" {
                add(&["-attach", &one.name]);
                let tags = match &one.called {
                    Some((name, kind)) => vec![("filename", name.as_str()), ("mimetype", *kind)],
                    None => one.track.needed_tags(),
                };
                for (name, value) in tags {
                    add(&[&format!("-metadata:s:{place}"), &format!("{name}={value}")]);
                }
            } else {
                maps.extend(["-map".to_owned(), format!("{}:0", inputs.len())]);
                inputs.push(["-f", "image2", "-i", &one.name].map(Into::into).into());
                add(&[&format!("-disposition:{place}"), "attached_pic"]);
            }
            place += 1;
        }
        add(&["-c", "copy"]);
        if is_kept {
            add(&["-map_metadata", "0", "-map_chapters", "0"]);
        } else {
            add(&["-map_metadata:s", "-1", "-fflags", "+bitexact"]);
        }
        if !is_kept || !tags.is_empty() {
            // The titles of chapters are only kept from a file that tells
            // nothing else, and a cover is too long for an argument.
            let text = if is_kept {
                self.own_tags()? + &tags
            } else {
                self.chapters() + "[STREAM]\n" + &tags
            };
            let path = self.job.workspace.path(TAGS);
            fs::write(&path, text).map_err(|source| Problem::Write { path, source })?;
            let input = inputs.len().to_string();
            inputs.push(["-f", "ffmetadata", "-i", TAGS].map(Into::into).into());
            if !is_kept {
                add(&["-map_metadata", &input, "-map_chapters", &input]);
            }
            if !tags.is_empty() {
                add(&["-map_metadata:s:0", &format!("{input}:s:0")]);
            }
        }
        if matches!(muxer, "mov" | "mp4" | "ipod") {
            add(&[
                "-movflags",
                if self.has_cover_instead_of_tags(muxer, enclosed.len()) {
                    "+faststart"
                } else {
                    self.movflags()
                },
            ]);
        }
        add(&["-f", muxer, COPY]);
        maps.extend(options);
        Ok((inputs, maps))
    }

    /// The chapters in the format of ffmpeg.
    fn chapters(&self) -> String {
        let mut text = ";FFMETADATA1\n".to_owned();
        for chapter in &self.media.chapters {
            let _ = write!(
                text,
                "[CHAPTER]\nTIMEBASE=1/1000\nSTART={}\nEND={}\ntitle={}\n",
                chapter.start,
                chapter.end,
                escaped(&chapter.title)
            );
        }
        text
    }

    /// All tags of the sound in the format of ffmpeg, which ends with them.
    fn own_tags(&self) -> Result<String> {
        const OWN: &str = "own.txt";
        let options = ["-map", "0:a:0", "-c", "copy", "-f", "ffmetadata", OWN];
        self.ffmpeg
            .encode(&[self.input.arguments()], &options, |_| {})?;
        let path = self.job.workspace.path(OWN);
        fs::read_to_string(&path).map_err(|source| Problem::Read { path, source })
    }
}

fn is_ogg(muxer: &str) -> bool {
    matches!(muxer, "ogg" | "opus")
}

/// A text as a value of a tag in the format of ffmpeg.
fn escaped(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        if matches!(character, '=' | ';' | '#' | '\\' | '\n') {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

fn shown(video: &Video) -> String {
    let range = if video.light == super::probe::Light::Standard {
        ""
    } else {
        " HDR"
    };
    format!("{}{range} {}x{}", video.codec, video.size.0, video.size.1)
}

#[cfg(test)]
mod tests {
    use super::super::probe::Light;
    use super::*;

    fn media(video: &str, audio: &str, light: Light) -> Media {
        let stream = |index, kind, codec: &str| {
            format!(
                r#"{{"index":{index},"codec_type":"{kind}","codec_name":"{codec}","width":64,"height":64,"pix_fmt":"yuv420p","channels":2}}"#
            )
        };
        let mut streams = Vec::new();
        if !video.is_empty() {
            streams.push(stream(0, "video", video));
        }
        if !audio.is_empty() {
            streams.push(stream(1, "audio", audio));
        }
        let answer = format!(r#"{{"streams":[{}]}}"#, streams.join(","));
        let mut media = Media::read(answer.as_bytes()).unwrap();
        if let Some(video) = &mut media.video {
            video.light = light;
        }
        media
    }

    fn ending(media: &Media, format: &str, wanted: Option<&str>, target: Target) -> String {
        let plan = Plan::new(media, format, wanted, target);
        plan.map_or("encoded".to_owned(), |plan| {
            format!("{} {}", plan.ending, plan.is_suitable)
        })
    }

    #[test]
    fn copies_only_what_plays_where_it_has_to() {
        use Target::{Anywhere, Web};
        let ordinary = media("h264", "aac", Light::Standard);
        let new = media("av1", "opus", Light::Standard);
        let phone = media("hevc", "aac", Light::Hlg);
        let bright = media("h264", "aac", Light::Pq);
        for (media, format, wanted, target, expected) in [
            (&ordinary, "mov", None, Anywhere, "mp4 true"),
            (&ordinary, "matroska", None, Anywhere, "mp4 true"),
            (&ordinary, "mov", None, Web, "mp4 true"),
            (&ordinary, "mov", Some("mov"), Anywhere, "mov true"),
            (&ordinary, "avi", None, Anywhere, "encoded"),
            (&new, "matroska", None, Web, "webm true"),
            (&new, "mov", None, Web, "mp4 true"),
            (&new, "mov", None, Anywhere, "encoded"),
            (&phone, "mov", None, Anywhere, "encoded"),
            (&phone, "mov", None, Web, "encoded"),
            (&phone, "mov", Some("mp4"), Anywhere, "encoded"),
            (&phone, "mov", Some("mov"), Anywhere, "mov false"),
            (&bright, "mov", None, Anywhere, "encoded"),
            (&ordinary, "matroska", Some("mkv"), Anywhere, "mkv false"),
        ] {
            assert_eq!(
                ending(media, format, wanted, target),
                expected,
                "{format} {wanted:?} {target:?}"
            );
        }
        for (codec, format, target, expected) in [
            ("aac", "mov", Anywhere, "m4a true"),
            ("mp3", "mp3", Web, "mp3 true"),
            ("flac", "flac", Anywhere, "encoded"),
            ("flac", "flac", Web, "flac true"),
            ("opus", "ogg", Anywhere, "encoded"),
            ("pcm_s16le", "wav", Anywhere, "wav true"),
        ] {
            let media = media("", codec, Light::Standard);
            assert_eq!(ending(&media, format, None, target), expected, "{codec}");
        }
    }
}
