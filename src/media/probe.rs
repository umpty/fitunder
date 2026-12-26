//! What ffprobe says about a file, as far as it matters here.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use crate::metadata::{Trace, Traces};

/// No real file is longer, and the numbers stay small.
const LONGEST: f64 = 1e6;
const LARGEST_SIDE: u32 = 32_768;

#[derive(Debug, Deserialize)]
struct Answer {
    #[serde(default)]
    streams: Vec<Stream>,
    #[serde(default)]
    chapters: Vec<RawChapter>,
    #[serde(default)]
    format: Format,
}

#[derive(Debug, Deserialize)]
struct RawChapter {
    start_time: Option<String>,
    end_time: Option<String>,
    #[serde(default)]
    tags: BTreeMap<String, String>,
}

#[derive(Debug, Default, Deserialize)]
struct Format {
    duration: Option<String>,
    start_time: Option<String>,
    #[serde(default)]
    tags: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
struct Stream {
    index: usize,
    #[serde(default)]
    codec_type: String,
    #[serde(default)]
    codec_name: String,
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
    #[serde(default)]
    pix_fmt: String,
    sample_aspect_ratio: Option<String>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    field_order: Option<String>,
    color_transfer: Option<String>,
    color_space: Option<String>,
    duration: Option<String>,
    start_time: Option<String>,
    bit_rate: Option<String>,
    #[serde(default)]
    channels: u32,
    #[serde(default)]
    disposition: BTreeMap<String, u8>,
    #[serde(default)]
    tags: BTreeMap<String, String>,
    #[serde(default)]
    side_data_list: Vec<SideData>,
}

#[derive(Debug, Deserialize)]
struct SideData {
    rotation: Option<serde_json::Number>,
    dv_profile: Option<u32>,
    dv_bl_signal_compatibility_id: Option<u32>,
}

/// The curve that stands between the numbers and the light.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Light {
    Standard,
    /// Perceptual quantizer, as in HDR10.
    Pq,
    /// Hybrid log-gamma, as most phones record.
    Hlg,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "a video can have any combination of these"
)]
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Video {
    pub(super) index: usize,
    pub(super) codec: String,
    /// Width and height as they are seen, upright and with square pixels.
    pub(super) size: (u32, u32),
    pub(super) rate: f64,
    pub(super) light: Light,
    pub(super) is_interlaced: bool,
    /// Whether the pixels are stored in the way that every decoder knows.
    pub(super) has_usual_pixels: bool,
    /// Whether the pixels are red, green and blue, as on a screen.
    pub(super) is_rgb: bool,
    /// Whether the file says how colours are coded.
    pub(super) has_colour_space: bool,
    /// Whether the picture makes no sense without the layer of Dolby Vision.
    pub(super) needs_dolby: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Audio {
    pub(super) index: usize,
    pub(super) codec: String,
    pub(super) channels: u32,
    pub(super) bit_rate: Option<u64>,
    /// Whether it starts with the file and not a moment later.
    pub(super) starts_at_once: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TrackKind {
    Video,
    Audio,
    Subtitle,
    /// A picture of the whole, as in a music file.
    Cover,
    /// Another file, such as a font for the subtitles.
    Attachment,
}

/// Any track that a copy can hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Track {
    pub(super) index: usize,
    pub(super) kind: TrackKind,
    pub(super) codec: String,
    language: Option<String>,
    /// The name and the type of an attachment.
    file: Option<(String, String)>,
    /// Width and height of a picture.
    pub(super) size: (u32, u32),
    /// Whether it is a picture for each chapter instead of one for all.
    pub(super) is_timed: bool,
}

impl Track {
    /// What a copy has to say about the track so that it stays of use.
    pub(super) fn needed_tags(&self) -> Vec<(&'static str, &str)> {
        let mut tags = Vec::new();
        if let Some(language) = &self.language {
            tags.push(("language", language.as_str()));
        }
        if let Some((name, kind)) = &self.file {
            tags.extend([("filename", name.as_str()), ("mimetype", kind)]);
        }
        tags
    }
}

/// A part of a film with a title, in milliseconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Chapter {
    pub(super) start: u64,
    pub(super) end: u64,
    pub(super) title: String,
}

/// The parts of a file that a result is made of, and what else it has.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Media {
    pub(super) seconds: Option<f64>,
    pub(super) video: Option<Video>,
    pub(super) audio: Option<Audio>,
    pub(super) tracks: Vec<Track>,
    pub(super) chapters: Vec<Chapter>,
    pub(super) traces: Traces,
    /// The names of what the file says about itself.
    pub(super) tags: BTreeSet<String>,
}

impl Media {
    /// Reads the answer of ffprobe, or says what is wrong with the file.
    pub(super) fn read(answer: &[u8]) -> Result<Self, String> {
        let answer: Answer =
            serde_json::from_slice(answer).map_err(|error| format!("ffprobe: {error}"))?;
        let of_type = |kind: &'static str| {
            let streams = answer.streams.iter();
            streams.filter(move |stream| stream.codec_type == kind)
        };
        let is_cover = |stream: &&Stream| stream.disposition.get("attached_pic") == Some(&1);
        let is_default = |stream: &&Stream| stream.disposition.get("default") == Some(&1);

        let films: Vec<&Stream> = of_type("video")
            .filter(|stream| !is_cover(stream))
            .collect();
        let video = films
            .iter()
            .max_by_key(|stream| {
                (
                    is_default(stream),
                    u64::from(stream.width) * u64::from(stream.height),
                )
            })
            .map(|stream| stream.video())
            .transpose()?;
        let sounds: Vec<&Stream> = of_type("audio")
            .filter(|stream| stream.channels > 0)
            .collect();
        let audio = sounds
            .iter()
            .find(|stream| is_default(stream))
            .or(sounds.first());
        let audio = audio.map(|stream| stream.audio(answer.format.start_time.as_ref()));
        if video.is_none() && audio.is_none() {
            return Err("it has neither video nor sound".to_owned());
        }

        let seconds = [answer.format.duration.as_ref()]
            .into_iter()
            .chain(answer.streams.iter().map(|stream| stream.duration.as_ref()))
            .flatten()
            .filter_map(|text| text.parse().ok())
            .filter(|&seconds: &f64| seconds > 0.0 && seconds < LONGEST)
            .fold(None, |longest: Option<f64>, seconds| {
                Some(longest.map_or(seconds, |longest| longest.max(seconds)))
            });
        Ok(Self {
            seconds,
            video,
            audio,
            tracks: answer.streams.iter().filter_map(Stream::track).collect(),
            chapters: answer
                .chapters
                .iter()
                .filter_map(RawChapter::read)
                .collect(),
            traces: answer.traces(),
            tags: (answer.format.tags.keys())
                .map(|name| name.to_ascii_lowercase())
                .collect(),
        })
    }
}

impl Media {
    /// The tracks that an encoded result is made of.
    pub(super) fn main_tracks(&self) -> Vec<usize> {
        let video = self.video.iter().map(|video| video.index);
        video
            .chain(self.audio.iter().map(|audio| audio.index))
            .collect()
    }

    /// The language of the sound, when the file tells it.
    pub(super) fn language(&self) -> Option<&str> {
        let index = self.audio.as_ref()?.index;
        let track = self.tracks.iter().find(|track| track.index == index)?;
        track.language.as_deref()
    }

    /// Names what a result with only these tracks does not have.
    pub(super) fn left_out(&self, kept: &[usize], has_chapters: bool) -> Vec<String> {
        const NAMES: [(TrackKind, &str, &str); 5] = [
            (
                TrackKind::Video,
                "a second video track",
                "more video tracks",
            ),
            (
                TrackKind::Audio,
                "a second audio track",
                "more audio tracks",
            ),
            (TrackKind::Subtitle, "subtitles", "tracks of subtitles"),
            (TrackKind::Cover, "the cover image", "cover images"),
            (TrackKind::Attachment, "an attached file", "attached files"),
        ];
        let mut names = Vec::new();
        for (kind, one, many) in NAMES {
            let lost = self.tracks.iter();
            let lost = lost.filter(|track| track.kind == kind && !kept.contains(&track.index));
            match lost.count() {
                0 => {}
                1 => names.push(one.to_owned()),
                count => names.push(format!("{count} {many}")),
            }
        }
        if !has_chapters && !self.chapters.is_empty() {
            names.push("chapters".to_owned());
        }
        names
    }
}

impl RawChapter {
    fn read(&self) -> Option<Chapter> {
        let time = |text: Option<&String>| {
            let seconds: f64 = text?.parse().ok()?;
            (0.0..LONGEST)
                .contains(&seconds)
                .then_some((seconds * 1000.0) as u64)
        };
        Some(Chapter {
            start: time(self.start_time.as_ref())?,
            end: time(self.end_time.as_ref())?,
            title: self.tags.get("title").cloned().unwrap_or_default(),
        })
    }
}

impl Answer {
    fn traces(&self) -> Traces {
        // These say how the file is built and not who made it.
        const HARMLESS: [&str; 10] = [
            "major_brand",
            "minor_version",
            "compatible_brands",
            "language",
            "vendor_id",
            "duration",
            "timecode",
            "rotate",
            "bps",
            "number_of",
        ];
        let mut traces = Traces::default();
        let tags = self.streams.iter().map(|stream| &stream.tags);
        for (name, value) in tags.chain([&self.format.tags]).flatten() {
            let is_harmless = HARMLESS.iter().any(|known| name.to_ascii_lowercase().starts_with(known))
                // Every program writes these names of its own.
                || name.eq_ignore_ascii_case("handler_name") && value.ends_with("Handler")
                || name.eq_ignore_ascii_case("encoder") && value.starts_with("Lav");
            if !is_harmless {
                traces.add_named(name);
            }
        }
        if self
            .streams
            .iter()
            // The titles of chapters are a track of their own in some files.
            .any(|stream| stream.codec_type == "data" && self.chapters.is_empty())
        {
            traces.add(Trace::Other);
        }
        traces
    }
}

impl Stream {
    /// A track for a copy, or none for data that no result takes.
    fn track(&self) -> Option<Track> {
        let is_cover = self.disposition.get("attached_pic") == Some(&1);
        let kind = match self.codec_type.as_str() {
            "video" if is_cover => TrackKind::Cover,
            "video" => TrackKind::Video,
            "audio" if self.channels > 0 => TrackKind::Audio,
            "subtitle" => TrackKind::Subtitle,
            "attachment" => TrackKind::Attachment,
            _ => return None,
        };
        let tag = |wanted: &str| {
            let mut tags = self.tags.iter();
            let found = tags.find(|(name, _)| name.eq_ignore_ascii_case(wanted));
            found.map(|(_, value)| value.clone())
        };
        let is_language = |text: &String| {
            text != "und"
                && (2..=35).contains(&text.len())
                && text
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        };
        Some(Track {
            index: self.index,
            kind,
            codec: name(&self.codec_name),
            language: tag("language").filter(is_language),
            file: tag("filename").zip(tag("mimetype")),
            size: (self.width, self.height),
            is_timed: self.disposition.get("timed_thumbnails") == Some(&1),
        })
    }

    fn video(&self) -> Result<Video, String> {
        let (width, height) = (self.width, self.height);
        if width == 0 || height == 0 || width > LARGEST_SIDE || height > LARGEST_SIDE {
            return Err(format!("its video has a size of {width}x{height}"));
        }
        let aspect = self
            .sample_aspect_ratio
            .as_deref()
            .and_then(|text| ratio(text, ':'));
        let aspect = aspect
            .filter(|aspect| (0.1..10.0).contains(aspect))
            .unwrap_or(1.0);
        // Nobody sees less than this, and it only makes the numbers odd.
        let aspect = if (aspect - 1.0).abs() < 0.02 {
            1.0
        } else {
            aspect
        };
        // Growing the shorter side keeps every pixel there is.
        let (wide, high) = if aspect >= 1.0 {
            (f64::from(width) * aspect, f64::from(height))
        } else {
            (f64::from(width), f64::from(height) / aspect)
        };
        let size = (wide.round() as u32, high.round() as u32);
        let rotation = self
            .side_data_list
            .iter()
            .find_map(|data| data.rotation.as_ref()?.as_f64());
        let is_sideways = rotation.is_some_and(|angle| (angle.abs() % 180.0 - 90.0).abs() < 45.0);
        let rate = [&self.avg_frame_rate, &self.r_frame_rate]
            .into_iter()
            .filter_map(|rate| ratio(rate.as_deref()?, '/'))
            .find(|rate| (0.01..1000.0).contains(rate));
        Ok(Video {
            index: self.index,
            codec: name(&self.codec_name),
            size: if is_sideways { (size.1, size.0) } else { size },
            rate: rate.unwrap_or(25.0),
            light: match self.color_transfer.as_deref() {
                Some("smpte2084") => Light::Pq,
                Some("arib-std-b67") => Light::Hlg,
                _ => Light::Standard,
            },
            is_interlaced: matches!(self.field_order.as_deref(), Some("tt" | "bb" | "tb" | "bt")),
            has_usual_pixels: matches!(self.pix_fmt.as_str(), "yuv420p" | "yuvj420p"),
            is_rgb: ["rgb", "bgr", "gbr", "argb", "abgr", "0rgb", "0bgr", "pal8"]
                .iter()
                .any(|layout| self.pix_fmt.starts_with(layout)),
            has_colour_space: self
                .color_space
                .as_deref()
                .is_some_and(|space| space != "unknown"),
            needs_dolby: self.side_data_list.iter().any(|data| {
                data.dv_profile == Some(5) && data.dv_bl_signal_compatibility_id.unwrap_or(0) == 0
            }),
        })
    }

    fn audio(&self, start: Option<&String>) -> Audio {
        /// Nobody hears a shift of less than this many seconds.
        const UNHEARD: f64 = 0.02;
        let seconds =
            |text: Option<&String>| text.and_then(|text| text.parse().ok()).unwrap_or(0.0);
        let delay: f64 = seconds(self.start_time.as_ref()) - seconds(start);
        Audio {
            starts_at_once: delay.abs() < UNHEARD,
            index: self.index,
            codec: name(&self.codec_name),
            channels: self.channels,
            bit_rate: self.bit_rate.as_ref().and_then(|text| text.parse().ok()),
        }
    }
}

/// Reads a fraction such as `30000/1001`.
fn ratio(text: &str, separator: char) -> Option<f64> {
    let (above, below) = text.split_once(separator)?;
    let (above, below): (f64, f64) = (above.parse().ok()?, below.parse().ok()?);
    (above > 0.0 && below > 0.0).then(|| above / below)
}

/// The name that people use for a codec.
fn name(codec: &str) -> String {
    match codec {
        "h264" => "H.264".to_owned(),
        "hevc" => "HEVC".to_owned(),
        "av1" | "vp8" | "vp9" | "aac" | "mp3" | "flac" | "gif" => codec.to_uppercase(),
        "opus" => "Opus".to_owned(),
        "vorbis" => "Vorbis".to_owned(),
        "prores" => "ProRes".to_owned(),
        "" => "unknown".to_owned(),
        _ if codec.starts_with("pcm_") => "PCM".to_owned(),
        _ => codec.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHONE: &str = r#"{"streams":[
        {"index":0,"codec_type":"video","codec_name":"hevc","width":3840,"height":2160,
         "sample_aspect_ratio":"801:800","avg_frame_rate":"18000/301","r_frame_rate":"60/1",
         "color_transfer":"arib-std-b67","color_space":"bt2020nc","duration":"12.5",
         "disposition":{"default":1},"tags":{"creation_time":"2026-01-01"},
         "side_data_list":[{"side_data_type":"DOVI configuration record","dv_profile":8,
         "dv_bl_signal_compatibility_id":4},{"rotation":-90}]},
        {"index":1,"codec_type":"audio","codec_name":"aac","channels":2,"bit_rate":"191000",
         "disposition":{"default":1}},
        {"index":2,"codec_type":"audio","codec_name":"ac3","channels":6},
        {"index":3,"codec_type":"data"},
        {"index":4,"codec_type":"subtitle"}],
        "chapters":[{"start_time":"0","end_time":"1.5","tags":{"title":"One"}}],
        "format":{"duration":"12.6","tags":{"major_brand":"qt  ","encoder":"Lavf61",
        "com.apple.quicktime.location.ISO6709":"+52","com.apple.quicktime.model":"phone"}}}"#;

    #[test]
    fn reads_the_answer_about_a_phone_video() {
        let media = Media::read(PHONE.as_bytes()).unwrap();
        let video = media.video.as_ref().unwrap();
        assert_eq!(video.size, (2160, 3840));
        assert_eq!((video.light, video.codec.as_str()), (Light::Hlg, "HEVC"));
        assert!((video.rate - 59.8).abs() < 0.01 && !video.needs_dolby);
        let audio = media.audio.as_ref().unwrap();
        assert_eq!((audio.index, audio.bit_rate), (1, Some(191_000)));
        assert_eq!(media.seconds, Some(12.6));
        let lost = ["a second audio track", "subtitles", "chapters"];
        assert_eq!(media.left_out(&media.main_tracks(), false), lost);
        assert_eq!(media.left_out(&[0, 1, 2, 4], true), [""; 0]);
        assert_eq!(media.traces.names(), ["location", "date", "device"]);
    }

    #[test]
    fn refuses_what_has_nothing_to_show() {
        for answer in [
            "",
            "{}",
            r#"{"streams":[{"index":0,"codec_type":"video","width":0,"height":9}]}"#,
            r#"{"streams":[{"index":0,"codec_type":"video","width":99999,"height":9}]}"#,
            r#"{"streams":[{"index":0,"codec_type":"audio","channels":0}]}"#,
        ] {
            assert!(Media::read(answer.as_bytes()).is_err(), "{answer}");
        }
    }

    #[test]
    fn strange_numbers_fall_back_to_usual_ones() {
        let answer = r#"{"streams":[{"index":0,"codec_type":"video","width":720,"height":576,
            "sample_aspect_ratio":"16:11","avg_frame_rate":"0/0","r_frame_rate":"90000/1"},
            {"index":1,"codec_type":"audio","channels":1,"start_time":"0.7"}],
            "format":{"duration":"-3"}}"#;
        let media = Media::read(answer.as_bytes()).unwrap();
        let video = media.video.unwrap();
        assert_eq!(video.size, (1047, 576));
        assert!((video.rate - 25.0).abs() < 1e-9);
        assert_eq!(media.seconds, None);
        assert!(!media.audio.unwrap().starts_at_once);
    }
}
