//! What a file holds, told by its first bytes and not by its name.

/// How many bytes at the start of a file are looked at.
pub(crate) const HEAD: usize = 4096;

/// The size of a packet in a transport stream, and in the kind that cameras write.
const PACKETS: [(usize, usize); 2] = [(0, 188), (4, 192)];

/// What a file holds and which part of the program takes care of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Picture(PictureKind),
    /// Video or sound, with the name that ffmpeg has for the container.
    Media(&'static str),
    Pdf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PictureKind {
    Jpeg,
    Png,
    Webp,
    Gif,
    Tiff,
    Bmp,
    /// HEIC and AVIF, which another program has to decode.
    Heif,
}

impl PictureKind {
    /// The ending of the result, where it does not depend on the content.
    pub(crate) fn usual_result(self) -> Option<&'static str> {
        (self == Self::Jpeg).then_some("jpg")
    }
}

impl Kind {
    /// Recognises a file by its `head`, the first [`HEAD`] bytes.
    pub(crate) fn of(head: &[u8]) -> Option<Self> {
        let starts = |magic: &[u8]| head.starts_with(magic);
        let tagged = |offset: usize, tag: &[u8]| {
            head.get(offset..).is_some_and(|rest| rest.starts_with(tag))
        };
        let picture = |kind| Some(Self::Picture(kind));
        let media = |format| Some(Self::Media(format));
        if starts(b"\xff\xd8\xff") {
            return picture(PictureKind::Jpeg);
        }
        if starts(b"\x89PNG\r\n\x1a\n") {
            return picture(PictureKind::Png);
        }
        if starts(b"RIFF") {
            return match head.get(8..12)? {
                b"WEBP" => picture(PictureKind::Webp),
                b"WAVE" => media("wav"),
                b"AVI " => media("avi"),
                _ => None,
            };
        }
        if starts(b"RF64") && tagged(8, b"WAVE") {
            return media("wav");
        }
        if starts(b"GIF87a") || starts(b"GIF89a") {
            return picture(PictureKind::Gif);
        }
        if starts(b"II*\0") || starts(b"MM\0*") {
            return picture(PictureKind::Tiff);
        }
        if starts(b"BM") && tagged(6, &[0; 4]) {
            return picture(PictureKind::Bmp);
        }
        if tagged(4, b"ftyp") {
            return Some(brand(head));
        }
        if [&b"moov"[..], b"mdat", b"wide", b"free", b"skip"]
            .iter()
            .any(|tag| tagged(4, tag))
        {
            return media("mov");
        }
        if starts(b"\x1a\x45\xdf\xa3") {
            return media("matroska");
        }
        if starts(b"\x30\x26\xb2\x75\x8e\x66\xcf\x11") {
            return media("asf");
        }
        if starts(b"OggS") {
            return media("ogg");
        }
        if starts(b"fLaC") {
            return media("flac");
        }
        if starts(b"FORM") && (tagged(8, b"AIFF") || tagged(8, b"AIFC")) {
            return media("aiff");
        }
        if starts(b"caff") {
            return media("caf");
        }
        if starts(b"FLV\x01") {
            return media("flv");
        }
        if starts(b"#!AMR") {
            return media("amr");
        }
        if starts(b"\0\0\x01\xba") {
            return media("mpeg");
        }
        if head.windows(5).take(1024).any(|part| part == b"%PDF-") {
            return Some(Self::Pdf);
        }
        if starts(b"ID3") {
            return media("mp3");
        }
        if is_transport_stream(head) {
            return media("mpegts");
        }
        match *head.first_chunk()? {
            [0xff, second] if second & 0xf6 == 0xf0 => media("aac"),
            [0xff, second] if second & 0xe6 == 0xe2 => media("mp3"),
            _ => None,
        }
    }
}

/// A file of boxes is a picture when one of its brands says so.
fn brand(head: &[u8]) -> Kind {
    let length = head
        .first_chunk()
        .map_or(0, |&length| u32::from_be_bytes(length)) as usize;
    let brands = &head[8..length.clamp(8, head.len())];
    let main = brands.first_chunk::<4>();
    let is_still = main.is_some_and(|main| {
        matches!(
            main,
            b"heic" | b"heix" | b"heim" | b"heis" | b"mif1" | b"mif2" | b"avif"
        )
    });
    if is_still {
        Kind::Picture(PictureKind::Heif)
    } else {
        Kind::Media("mov")
    }
}

fn is_transport_stream(head: &[u8]) -> bool {
    const SYNC: u8 = 0x47;
    const ENOUGH: usize = 5;
    PACKETS.iter().any(|&(first, length)| {
        (0..ENOUGH).all(|packet| head.get(first + packet * length) == Some(&SYNC))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_files_by_content() {
        let media = |head: &[u8]| match Kind::of(head) {
            Some(Kind::Media(format)) => format,
            other => panic!("{other:?}"),
        };
        assert_eq!(media(b"\0\0\0\x14ftypqt  \0\0\0\0qt  "), "mov");
        assert_eq!(media(b"\0\0\0\x08wide\0\0\0\0mdat"), "mov");
        assert_eq!(media(b"RIFF\0\0\0\0AVI LIST"), "avi");
        assert_eq!(media(b"ID3\x04"), "mp3");
        assert_eq!(media(b"\xff\xfb\x90"), "mp3");
        assert_eq!(media(b"\xff\xf1\x50"), "aac");
        let mut stream = vec![0; 1000];
        (0..5).for_each(|packet| stream[packet * 188] = 0x47);
        assert_eq!(media(&stream), "mpegts");
        assert_eq!(Kind::of(b"junk\n%PDF-1.7"), Some(Kind::Pdf));
        let heic = b"\0\0\0\x18ftypheic\0\0\0\0mif1heic";
        assert_eq!(Kind::of(heic), Some(Kind::Picture(PictureKind::Heif)));
    }

    #[test]
    fn refuses_what_could_name_other_files() {
        for text in [
            &b"#EXTM3U\n#EXTINF:1,\n/etc/passwd\n"[..],
            b"ffconcat version 1.0\nfile /etc/passwd\n",
            b"<?xml version=\"1.0\"?><MPD></MPD>",
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
            b"v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\n",
            b"%!PS-Adobe-3.0\n",
            b"RIFF\0\0\0\0",
            b"\xff",
            b"",
        ] {
            assert_eq!(Kind::of(text), None);
        }
    }

    #[test]
    fn a_wrong_length_of_the_first_box_is_harmless() {
        for length in [0_u32, 9, 12, u32::MAX] {
            let head = [&length.to_be_bytes()[..], b"ftypheic\0\0\0\0"].concat();
            assert!(Kind::of(&head).is_some());
        }
    }
}
