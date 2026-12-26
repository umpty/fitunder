//! Pictures and other files inside video and sound, which tell as much as a
//! photo on its own.

use serde_json::Value;

use crate::media::{ffmpeg, probe, streams};
use crate::origins::{block, telling};
use crate::{Place, Run};

const SECRETS: [&[u8]; 4] = [b"SecretCam", b"SecretMe", b"SecretPlace", b"SecretTown"];

/// A photo with EXIF, XMP and IPTC.
fn cover() -> Vec<u8> {
    let mut file = telling();
    let city = b"Photoshop 3.0\08BIM\x04\x04\0\0\0\0\0\x0f\x1c\x02\x5a\0\x0aSecretTown\0";
    let length = u16::try_from(city.len() + 2).unwrap().to_be_bytes();
    file.splice(2..2, [&[0xff, 0xed][..], &length, city].concat());
    file
}

/// A PNG with the same EXIF block, right after its header.
fn png(place: &Place) -> Vec<u8> {
    ffmpeg(
        place,
        "-f lavfi -i testsrc2=size=60x40:rate=1:duration=1 -frames:v 1 plain.png",
    );
    let mut file = place.read("plain.png");
    let content = [&b"eXIf"[..], &block()].concat();
    let sum = content.iter().fold(u32::MAX, |sum, &byte| {
        (0..8).fold(sum ^ u32::from(byte), |sum, _| {
            sum >> 1 ^ if sum & 1 == 1 { 0xedb8_8320 } else { 0 }
        })
    });
    let length = u32::try_from(content.len() - 4).unwrap().to_be_bytes();
    let chunk = [&length[..], &content, &(!sum).to_be_bytes()].concat();
    file.splice(33..33, chunk);
    file
}

fn tells(bytes: &[u8]) -> bool {
    SECRETS
        .iter()
        .any(|secret| bytes.windows(secret.len()).any(|part| part == *secret))
}

/// The cover as it is in the file, taken out by ffmpeg.
fn taken_out(place: &Place, name: &str) -> Vec<u8> {
    let answer = probe(place, name);
    let covers = streams(&answer, "video");
    let cover = covers
        .iter()
        .find(|stream| stream["disposition"]["attached_pic"] == 1);
    let index = &cover.unwrap_or_else(|| panic!("{name} has no cover: {answer}"))["index"];
    ffmpeg(
        place,
        &format!("-i {name} -map 0:{index} -c copy -f data taken-out"),
    );
    place.read("taken-out")
}

fn pixels(place: &Place, picture: &[u8]) -> Vec<u8> {
    place.write("one-picture", picture);
    ffmpeg(
        place,
        "-f image2 -i one-picture -pix_fmt rgb24 -f rawvideo pixels",
    );
    place.read("pixels")
}

/// The tag with which Ogg holds a cover, as ffmpeg reads it.
fn cover_tag(picture: &[u8]) -> String {
    let mut block = Vec::new();
    for part in [
        &3_u32.to_be_bytes()[..],
        &10_u32.to_be_bytes(),
        b"image/jpeg",
    ] {
        block.extend(part);
    }
    for number in [0, 200, 120, 24, 0, picture.len() as u32] {
        block.extend(number.to_be_bytes());
    }
    block.extend(picture);
    block.resize(block.len().next_multiple_of(3), 0);
    let digits = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let text = block.chunks(3).flat_map(|group| {
        let bits = usize::from(group[0]) << 16 | usize::from(group[1]) << 8 | usize::from(group[2]);
        [18, 12, 6, 0].map(|shift| char::from(digits[bits >> shift & 63]))
    });
    format!(
        ";FFMETADATA1\ntitle=Song\n[STREAM]\ntitle=Song\nMETADATA_BLOCK_PICTURE={}\n",
        text.collect::<String>()
    )
}

/// How to make a file with a cover for each container, and whether that is the
/// JPEG or the PNG.
fn with_covers() -> Vec<(&'static str, String, bool)> {
    const TONE: &str = "-f lavfi -i sine=frequency=330:duration=2";
    const ATTACHED: &str = "-c:v copy -disposition:v attached_pic -metadata title=Song";
    vec![
        (
            "a.mp3",
            format!("{TONE} -i cover.jpg -map 0 -map 1 -c:a libmp3lame {ATTACHED}"),
            true,
        ),
        (
            "b.mp3",
            format!("{TONE} -i cover.png -map 0 -map 1 -c:a libmp3lame {ATTACHED}"),
            false,
        ),
        (
            "a.flac",
            format!("{TONE} -i cover.jpg -map 0 -map 1 -c:a flac {ATTACHED}"),
            true,
        ),
        (
            "a.m4a",
            format!("{TONE} -i cover.jpg -map 0 -map 1 -c:a aac {ATTACHED}"),
            true,
        ),
        (
            "b.m4a",
            format!("{TONE} -i cover.png -map 0 -map 1 -c:a aac {ATTACHED}"),
            false,
        ),
        (
            "a.ogg",
            format!(
                "{TONE} -f ffmetadata -i tag.txt -map 0 -map_metadata:s:0 1:s:0 -c:a libvorbis"
            ),
            true,
        ),
        (
            "a.opus",
            format!("{TONE} -f ffmetadata -i tag.txt -map 0 -map_metadata:s:0 1:s:0 -c:a libopus"),
            true,
        ),
        (
            "a.mp4",
            format!(
                "{TONE} -i cover.jpg -f lavfi -i testsrc2=size=64x64:rate=10:duration=2 -map 2 -map 0 -map 1 \
                 -c:a aac -c:v:0 libx264 -c:v:1 copy -disposition:v:1 attached_pic -metadata title=Song"
            ),
            true,
        ),
        (
            "a.mkv",
            format!(
                "-f lavfi -i testsrc2=size=64x64:rate=10:duration=2 {TONE} -map 0 -map 1 -c:v libx264 -c:a aac \
                 -metadata title=Song -attach cover.jpg -metadata:s:t mimetype=image/jpeg -metadata:s:t filename=cover.jpg"
            ),
            true,
        ),
    ]
}

#[test]
fn a_cover_tells_nothing_in_any_container() {
    let place = Place::new();
    let (jpeg, png) = (cover(), png(&place));
    place.write("cover.jpg", &jpeg);
    place.write("cover.png", &png);
    place.write("tag.txt", cover_tag(&jpeg));
    for (name, arguments, is_jpeg) in with_covers() {
        let picture = if is_jpeg { &jpeg } else { &png };
        ffmpeg(&place, &format!("{arguments} {name}"));
        assert_eq!(&taken_out(&place, name)[..picture.len()], picture, "{name}");

        let output = format!("clean-{name}");
        let run = place
            .run(&["--for", "web", "9MB", name, "-o", &output])
            .succeeded();
        assert!(run.out.contains("unchanged"), "{name} {}", run.out);
        assert!(!run.out.contains("left out"), "{name} {}", run.out);
        assert!(
            run.out.contains("removed   location, "),
            "{name} {}",
            run.out
        );
        assert!(run.out.contains("device, author"), "{name} {}", run.out);
        assert!(!tells(&place.read(&output)), "{name}");
        let result = taken_out(&place, &output);
        assert!(!tells(&result), "{name}");
        assert_eq!(pixels(&place, &result), pixels(&place, picture), "{name}");

        let output = format!("kept-{name}");
        let run = place
            .run(&[
                "--for",
                "web",
                "--keep-metadata",
                "9MB",
                name,
                "-o",
                &output,
            ])
            .succeeded();
        assert!(!run.out.contains("left out"), "{name} {}", run.out);
        assert_eq!(
            &taken_out(&place, &output)[..picture.len()],
            picture,
            "{name}"
        );
        let answer = probe(&place, &output);
        let has_title = |tags: &Value| {
            tags.as_object()
                .is_some_and(|tags| tags.values().any(|value| value == "Song"))
        };
        assert!(
            has_title(&answer["format"]["tags"]) || has_title(&answer["streams"][0]["tags"]),
            "{answer}"
        );
    }
}

fn attached(place: &Place, arguments: &[&str]) -> (Run, Vec<String>) {
    let run = place.run(arguments).succeeded();
    let answer = probe(place, arguments[arguments.len() - 1]);
    let streams = answer["streams"].as_array().unwrap();
    let names = streams
        .iter()
        .filter_map(|stream| Some(stream["tags"]["filename"].as_str()?.to_owned()));
    (run, names.collect())
}

#[test]
fn an_attachment_is_told_by_its_content() {
    let place = Place::new();
    place.write("photo.jpg", cover());
    place.write("letter.txt", "SecretMe wrote this");
    place.write("font.otf", "OTTO and no letters");
    ffmpeg(
        &place,
        "-f lavfi -i testsrc2=size=64x64:rate=10:duration=1 -c:v libx264 \
         -attach photo.jpg -attach letter.txt -attach font.otf \
         -metadata:s:1 mimetype=application/octet-stream -metadata:s:1 filename=SecretMe.bin \
         -metadata:s:2 mimetype=font/ttf -metadata:s:2 filename=letter.ttf \
         -metadata:s:3 mimetype=font/otf -metadata:s:3 filename=font.otf a.mkv",
    );
    let (run, names) = attached(&place, &["9MB", "a.mkv", "-o", "b.mkv"]);
    assert_eq!(names, ["cover.jpg", "font.otf"]);
    assert!(
        run.out.contains("left out  an attached file\n"),
        "{}",
        run.out
    );
    assert!(run.out.contains("removed   location, "), "{}", run.out);
    assert!(!tells(&place.read("b.mkv")));

    let (run, names) = attached(&place, &["--keep-metadata", "9MB", "a.mkv", "-o", "c.mkv"]);
    assert_eq!(names, ["SecretMe.bin", "letter.ttf", "font.otf"]);
    assert!(!run.out.contains("left out"), "{}", run.out);
}

/// Corrects the checksum of every page of an Ogg file.
fn mend(file: &mut [u8]) {
    let mut start = 0;
    while file[start..].starts_with(b"OggS") {
        let lengths = 27 + usize::from(file[start + 26]);
        let content: usize = file[start + 27..start + lengths]
            .iter()
            .map(|&length| usize::from(length))
            .sum();
        let page = &mut file[start..start + lengths + content];
        page[22..26].fill(0);
        let sum = page.iter().fold(0_u32, |sum, &byte| {
            (0..8).fold(sum ^ u32::from(byte) << 24, |sum, _| {
                sum << 1 ^ if sum >> 31 == 1 { 0x04c1_1db7 } else { 0 }
            })
        });
        page[22..26].copy_from_slice(&sum.to_le_bytes());
        start += page.len();
        if start == file.len() {
            break;
        }
    }
}

#[test]
fn a_second_cover_is_not_lost_in_silence() {
    let place = Place::new();
    let tag = cover_tag(&cover());
    let second = tag.lines().last().unwrap().replace("PICTURE", "PICTURX");
    place.write("tag.txt", format!("{tag}{second}\n"));
    ffmpeg(
        &place,
        "-f lavfi -i sine=duration=1 -f ffmetadata -i tag.txt -map 0 -map_metadata:s:0 1:s:0 -c:a libopus one.opus",
    );
    // ffmpeg writes no tag twice, but other programs do.
    let mut file = place.read("one.opus");
    let name = b"PICTURX";
    let position = file.windows(name.len()).position(|part| part == name);
    file[position.unwrap() + name.len() - 1] = b'E';
    mend(&mut file);
    place.write("a.opus", file);
    assert_eq!(streams(&probe(&place, "a.opus"), "video").len(), 2);
    for (name, option) in [("b.opus", "--overwrite"), ("c.opus", "--keep-metadata")] {
        let run = place
            .run(&["9MB", "a.opus", option, "-o", name])
            .succeeded();
        assert_eq!(streams(&probe(&place, name), "video").len(), 1, "{name}");
        assert!(
            run.out.contains("left out  the cover image\n"),
            "{}",
            run.out
        );
    }
}
