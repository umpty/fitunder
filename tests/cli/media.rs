//! Videos and sounds, made and checked with the real ffmpeg.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::Place;

const MOVING: &str = "testsrc2=size=320x180:rate=30:duration=3";
const TONE: &str = "sine=frequency=330:sample_rate=44100:duration=3";

/// Runs ffmpeg in the directory of the test.
#[track_caller]
pub(crate) fn ffmpeg(place: &Place, arguments: &str) {
    let output = Command::new("ffmpeg")
        .current_dir(place)
        .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"])
        .args(arguments.split_whitespace())
        .output()
        .expect("the tests need ffmpeg on the path");
    let messages = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{arguments}: {messages}");
}

pub(crate) fn probe(place: &Place, name: &str) -> Value {
    let output = Command::new("ffprobe")
        .current_dir(place)
        .args([
            "-v",
            "error",
            "-show_streams",
            "-show_chapters",
            "-show_format",
            "-of",
            "json",
            "-i",
        ])
        .arg(format!("file:{name}"))
        .output()
        .expect("the tests need ffprobe on the path");
    serde_json::from_slice(&output.stdout).unwrap()
}

pub(crate) fn streams<'a>(answer: &'a Value, kind: &str) -> Vec<&'a Value> {
    let streams = answer["streams"].as_array().unwrap();
    streams
        .iter()
        .filter(|stream| stream["codec_type"] == kind)
        .collect()
}

fn seconds(value: &Value) -> f64 {
    value["duration"].as_str().unwrap().parse().unwrap()
}

/// The average colour of a rectangle in the first picture.
pub(crate) fn colour(place: &Place, name: &str, rectangle: &str) -> [u8; 3] {
    ffmpeg(
        place,
        &format!(
            "-i file:{name} -frames:v 1 -vf crop={rectangle},scale=1:1:flags=area,format=rgb24 -f rawvideo colour"
        ),
    );
    place.read("colour")[..3].try_into().unwrap()
}

#[test]
fn a_video_fits_and_plays_everywhere() {
    let place = Place::new();
    ffmpeg(
        &place,
        &format!(
            "-f lavfi -i {MOVING} -f lavfi -i {TONE} -c:v libx264 -qp 1 -preset ultrafast -c:a aac clip.mkv"
        ),
    );
    let run = place.run(&["100KB", "clip.mkv"]).succeeded();
    let result = place.read("clip-under-100KB.mp4");
    assert!(
        result.len() < 100_000 && result.len() > 90_000,
        "{}",
        result.len()
    );
    assert!(run.out.contains("  video     H.264 "), "{}", run.out);
    // There are bits for all pictures, so motion stays as it was.
    assert!(run.out.contains(", 30 fps"), "{}", run.out);

    let answer = probe(&place, "clip-under-100KB.mp4");
    let (video, audio) = (streams(&answer, "video"), streams(&answer, "audio"));
    assert_eq!((video.len(), audio.len()), (1, 1));
    assert_eq!(
        (&video[0]["codec_name"], &video[0]["pix_fmt"]),
        (&"h264".into(), &"yuv420p".into())
    );
    assert_eq!(audio[0]["codec_name"], "aac");
    assert!((seconds(video[0]) - 3.0).abs() < 0.1);
    assert!((seconds(audio[0]) - 3.0).abs() < 0.1);
    // The encoder writes all its settings into the pictures.
    assert!(!result.windows(11).any(|window| window == b"x264 - core"));
    // The index is at the start, so that it plays while it loads.
    let index = result
        .windows(4)
        .position(|window| window == b"moov")
        .unwrap();
    assert!(index < 100);
    assert_eq!(place.names(), ["clip-under-100KB.mp4", "clip.mkv"]);
}

#[test]
fn half_the_pictures_are_not_given_up_for_a_little() {
    let place = Place::new();
    ffmpeg(
        &place,
        "-f lavfi -i mandelbrot=size=320x180:rate=30,trim=duration=3 -c:v libx264 -qp 4 -preset ultrafast -pix_fmt yuv420p zoom.mkv",
    );
    let run = place.run(&["60KB", "zoom.mkv"]).succeeded();
    assert!(run.out.contains(", 30 fps\n"), "{}", run.out);
}

#[test]
fn every_video_is_under_its_limit() {
    let place = Place::new();
    ffmpeg(
        &place,
        "-f lavfi -i testsrc2=size=161x91:rate=25:duration=1 -c:v ffv1 -pix_fmt yuv444p odd.mkv",
    );
    ffmpeg(
        &place,
        "-f lavfi -i life=size=160x120:rate=60:mold=9,scale=320:240:flags=neighbor -f lavfi -i anoisesrc=sample_rate=8000 -t 1 \
         -c:v libx264 -preset ultrafast -qp 5 -c:a pcm_s16le noise.mov",
    );
    ffmpeg(
        &place,
        "-f lavfi -i color=gray:size=640x360:rate=30:duration=2 -c:v mpeg4 still.avi",
    );
    let mut fitted = 0;
    for name in ["odd.mkv", "noise.mov", "still.avi"] {
        for limit in [2_u32, 5, 9, 17, 40, 90] {
            let output = format!("{limit}-{name}.mp4");
            let run = place.run(&[&format!("{limit}KB"), name, "-o", &output]);
            if run.code == 0 {
                let result = place.read(&output);
                assert!(
                    result.len() < limit as usize * 1000,
                    "{name} {limit} {}",
                    result.len()
                );
                assert_eq!(streams(&probe(&place, &output), "video").len(), 1);
                fitted += 1;
            } else {
                let run = run.failed_with(&format!("{name} cannot fit: the "));
                assert!(!run.err.contains(" GB"), "{}", run.err);
                assert!(!place.path(&output).exists());
                assert!(limit < 9, "{name} {limit}");
            }
        }
    }
    assert!(fitted >= 12, "{fitted}");
}

#[test]
fn a_phone_video_is_upright_ordinary_and_anonymous() {
    let place = Place::new();
    // Red on the left, which is at the top once the video is turned.
    ffmpeg(
        &place,
        "-f lavfi -i color=red:size=320x180:rate=30:duration=2,drawbox=x=160:color=blue:t=fill \
         -vf scale=out_color_matrix=bt2020:out_range=tv,format=yuv420p10le,setparams=colorspace=bt2020nc:color_primaries=bt2020:color_trc=arib-std-b67,noise=c0s=12:c0f=t \
         -c:v libx264 -preset ultrafast -qp 4 flat.mov",
    );
    ffmpeg(
        &place,
        "-display_rotation -90 -i flat.mov -c copy -metadata location=+52.3676+004.9041/ -metadata make=Phone \
         -metadata creation_time=2026-01-02T03:04:05Z phone.mov",
    );
    let run = place.run(&["60KB", "phone.mov"]).succeeded();
    assert!(
        run.out.contains("removed   location, date and device"),
        "{}",
        run.out
    );
    assert!(
        run.out.contains(", was H.264 HDR 180x320, 30 fps"),
        "{}",
        run.out
    );

    let name = "phone-under-60KB.mp4";
    let answer = probe(&place, name);
    let video = streams(&answer, "video")[0];
    assert!(video["width"].as_u64() < video["height"].as_u64());
    assert!(video["side_data_list"].is_null(), "{video}");
    assert_eq!(video["color_transfer"], "bt709");
    assert_eq!(video["color_space"], "bt709");
    let (top, bottom) = (
        colour(&place, name, "iw:ih/4:0:0"),
        colour(&place, name, "iw:ih/4:0:ih*3/4"),
    );
    assert!(top[0] > 150 && top[2] < 120, "{top:?}");
    assert!(bottom[2] > 150 && bottom[0] < 90, "{bottom:?}");
    let bytes = place.read(name);
    for secret in [&b"52.3676"[..], b"Phone", b"2026"] {
        assert!(!bytes.windows(secret.len()).any(|window| window == secret));
    }

    place
        .run(&["60KB", "--keep-metadata", "phone.mov", "-o", "kept.mp4"])
        .succeeded();
    assert_eq!(probe(&place, "kept.mp4")["format"]["tags"]["make"], "Phone");
}

#[test]
fn white_paper_in_hdr_is_bright_on_an_ordinary_screen() {
    let place = Place::new();
    // White paper has 75 percent of the numbers in HLG, which looks grey as it is.
    ffmpeg(
        &place,
        "-f lavfi -i color=0xbfbfbf:size=160x90:rate=10:duration=1 \
         -vf scale=out_color_matrix=bt2020:out_range=tv,format=yuv420p10le,setparams=colorspace=bt2020nc:color_primaries=bt2020:color_trc=arib-std-b67,noise=c0s=6:c0f=t \
         -c:v ffv1 paper.mkv",
    );
    place.run(&["30KB", "paper.mkv"]).succeeded();
    let paper = colour(&place, "paper-under-30KB.mp4", "80:40:20:20");
    assert!(
        paper.iter().all(|value| (210..240).contains(value)),
        "{paper:?}"
    );
}

#[test]
fn an_original_that_changes_has_no_result() {
    use std::io::Write;

    let place = Place::new();
    ffmpeg(
        &place,
        "-f lavfi -i testsrc2=size=640x360:rate=30:duration=5 -c:v libx264 -preset ultrafast -qp 9 a.mp4",
    );
    let command = place
        .command(&["300KB", "a.mp4"])
        .stderr(Stdio::piped())
        .spawn();
    let child = command.unwrap();
    wait_for_samples(&place);
    let file = std::fs::OpenOptions::new()
        .append(true)
        .open(place.path("a.mp4"));
    file.unwrap().write_all(b"\0\0\0\x08free").unwrap();
    let run = crate::Run::from(child.wait_with_output().unwrap());
    run.failed_with("a.mp4 changed while it was being read");
    assert_eq!(place.names(), ["a.mp4"]);
}

/// Waits until a run is busy with the samples of a video.
fn wait_for_samples(place: &Place) {
    let start = Instant::now();
    let is_encoding = || {
        let names = place.names();
        let workspace = names.iter().find(|name| name.starts_with(".fitunder-"));
        workspace.is_some_and(|name| place.path(name).join("sample.nut").exists())
    };
    while !is_encoding() {
        assert!(start.elapsed() < Duration::from_secs(300));
        std::thread::yield_now();
    }
}

#[test]
fn a_video_that_fits_already_is_not_encoded_again() {
    let place = Place::new();
    ffmpeg(
        &place,
        &format!(
            "-f lavfi -i {MOVING} -f lavfi -i {TONE} -c:v libx264 -c:a aac -metadata location=+52.3676+004.9041/ a.mov"
        ),
    );
    let run = place.run(&["9MB", "a.mov"]).succeeded();
    assert!(
        run.out
            .contains("H.264 320x180, unchanged\n  audio     AAC, unchanged\n  removed   location"),
        "{}",
        run.out
    );
    let pictures = |name: &str| {
        ffmpeg(
            &place,
            &format!("-i {name} -map 0:v -c copy -bsf:v h264_mp4toannexb -f h264 pictures"),
        );
        place.read("pictures")
    };
    assert_eq!(pictures("a.mov"), pictures("a-under-9MB.mp4"));
    let bytes = place.read("a-under-9MB.mp4");
    assert!(!bytes.windows(7).any(|window| window == b"52.3676"));
}

#[test]
fn a_copy_loses_no_chapters_fonts_and_languages_in_silence() {
    let place = Place::new();
    place.write(
        "chapters.txt",
        ";FFMETADATA1\nartist=SecretMe\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=1000\ntitle=One; two\n\
         [CHAPTER]\nTIMEBASE=1/1000\nSTART=1000\nEND=3000\ntitle=Three\n",
    );
    place.write("some.ttf", "OTTO and no letters");
    ffmpeg(
        &place,
        &format!(
            "-f lavfi -i {MOVING} -f lavfi -i {TONE} -f lavfi -i {TONE} -f ffmetadata -i chapters.txt \
             -map 0 -map 1 -map 2 -map_metadata 3 -map_chapters 3 -c:v libx264 -c:a aac \
             -metadata:s:a:0 language=nld -metadata:s:a:1 language=fra \
             -attach some.ttf -metadata:s:t mimetype=font/ttf a.mkv"
        ),
    );
    for keeping in [false, true] {
        for name in ["a.mp4", "b.mkv"] {
            let mut arguments = vec!["9MB", "a.mkv", "--overwrite", "-o", name];
            arguments.extend(keeping.then_some("--keep-metadata"));
            let run = place.run(&arguments).succeeded();
            let answer = probe(&place, name);
            let titles: Vec<&Value> = answer["chapters"]
                .as_array()
                .unwrap()
                .iter()
                .map(|chapter| &chapter["tags"]["title"])
                .collect();
            assert_eq!(titles, ["One; two", "Three"], "{name} {keeping}");
            let languages: Vec<&Value> = streams(&answer, "audio")
                .iter()
                .map(|stream| &stream["tags"]["language"])
                .collect();
            assert_eq!(languages, ["nld", "fra"], "{name} {keeping}");
            let is_left_out = run.out.contains("left out  an attached file");
            assert_eq!(is_left_out, name == "a.mp4", "{}", run.out);
            let fonts = streams(&answer, "attachment");
            assert_eq!(fonts.len(), usize::from(name == "b.mkv"));
            assert!(
                fonts
                    .iter()
                    .all(|font| font["tags"]["filename"] == "some.ttf")
            );
            let bytes = place.read(name);
            let tells = bytes.windows(8).any(|window| window == b"SecretMe");
            assert_eq!(tells, keeping, "{name}");
        }
    }
    // What is encoded again has one track of each kind, and says so.
    let run = place.run(&["60KB", "a.mkv"]).succeeded();
    assert!(
        run.out
            .contains("left out  a second audio track, an attached file and chapters"),
        "{}",
        run.out
    );
}

#[test]
fn a_file_that_fits_still_plays_where_it_has_to() {
    let place = Place::new();
    ffmpeg(
        &place,
        "-f lavfi -i testsrc2=size=160x90:rate=10:duration=1 \
         -vf scale=out_color_matrix=bt2020:out_range=tv,format=yuv420p10le,setparams=colorspace=bt2020nc:color_primaries=bt2020:color_trc=arib-std-b67 \
         -c:v libx264 -preset ultrafast bright.mov",
    );
    for (target, codec) in [("anywhere", "h264"), ("web", "av1")] {
        place
            .run(&["--for", target, "40MB", "bright.mov", "--overwrite"])
            .succeeded();
        let answer = probe(&place, "bright-under-40MB.mp4");
        let video = streams(&answer, "video")[0];
        assert_eq!(video["codec_name"], codec);
        assert_eq!(video["pix_fmt"], "yuv420p");
        assert_eq!(video["color_transfer"], "bt709");
    }
    let run = place
        .run(&["40MB", "bright.mov", "-o", "same.mov"])
        .succeeded();
    assert!(
        run.out
            .contains("H.264 HDR 160x90, unchanged, which not every device plays"),
        "{}",
        run.out
    );
}

#[test]
fn a_result_is_never_larger_than_an_original_that_fits() {
    let place = Place::new();
    // Few bits and many pixels, as from the encoder of a phone.
    ffmpeg(
        &place,
        &format!(
            "-f lavfi -i {MOVING} -f lavfi -i {TONE} -c:v libx264 -preset slow -crf 30 -pix_fmt yuv444p -c:a aac -b:a 64k a.mp4"
        ),
    );
    ffmpeg(
        &place,
        &format!("-f lavfi -i {TONE} -c:a libopus -b:a 48k a.ogg"),
    );
    for (name, result) in [("a.mp4", "a-under-40MB.mp4"), ("a.ogg", "a-under-40MB.m4a")] {
        let run = place.run(&["40MB", name]).succeeded();
        assert!(!run.out.contains("unchanged"), "{}", run.out);
        let (before, after) = (place.read(name).len(), place.read(result).len());
        assert!(after <= before, "{name} {before} {after}");
        assert!(after * 10 > before * 8, "{name} {before} {after}");
    }
}

#[test]
fn six_channels_stay_when_there_is_room() {
    let place = Place::new();
    ffmpeg(
        &place,
        "-f lavfi -i anoisesrc=color=pink:duration=5:sample_rate=48000 -af aformat=channel_layouts=5.1(side) around.wav",
    );
    for (target, name) in [
        ("anywhere", "around-under-2MB.m4a"),
        ("web", "around-under-2MB.ogg"),
    ] {
        place
            .run(&["--for", target, "2MB", "around.wav"])
            .succeeded();
        assert_eq!(probe(&place, name)["streams"][0]["channels"], 6, "{name}");
    }
}

#[test]
fn sound_alone_fits() {
    let place = Place::new();
    ffmpeg(
        &place,
        "-f lavfi -i anoisesrc=color=pink:duration=8:sample_rate=48000 -ac 2 -metadata artist=me noise.wav",
    );
    let mut least = u64::MAX;
    for limit in ["13KB", "20KB", "31KB", "50KB", "77KB", "130KB", "400KB"] {
        let run = place.run(&["--json", limit, "noise.wav"]).succeeded();
        let result: Value = serde_json::from_str(&run.out).unwrap();
        let size = result["size"].as_u64().unwrap();
        assert!(size < result["limit"].as_u64().unwrap(), "{result}");
        least = least.min(size);
        let answer = probe(&place, &format!("noise-under-{limit}.m4a"));
        assert!((seconds(&answer["format"]) - 8.0).abs() < 0.2);
        assert_eq!(answer["streams"][0]["codec_name"], "aac");
    }
    assert!(least < 13_000);
    place
        .run(&["5KB", "noise.wav"])
        .failed_with("noise.wav cannot fit: the smallest version that is still of use takes ");
}

#[test]
fn the_web_gets_newer_codecs() {
    let place = Place::new();
    ffmpeg(
        &place,
        &format!(
            "-f lavfi -i {MOVING} -f lavfi -i {TONE} -c:v libx264 -qp 1 -preset ultrafast -c:a pcm_s16le a.mov"
        ),
    );
    place.run(&["--for", "web", "70KB", "a.mov"]).succeeded();
    let answer = probe(&place, "a-under-70KB.mp4");
    assert_eq!(streams(&answer, "video")[0]["codec_name"], "av1");
    assert_eq!(streams(&answer, "audio")[0]["codec_name"], "opus");
    assert!(place.read("a-under-70KB.mp4").len() < 70_000);

    // A first level that is far off is no reason to stop.
    for limit in [20_u32, 24] {
        let output = format!("{limit}.mp4");
        let limit_text = format!("{limit}KB");
        let run = place.run(&["--for", "web", &limit_text, "a.mov", "-o", &output]);
        let run = run.succeeded();
        assert!(run.out.contains(", 30 fps"), "{}", run.out);
        let share = place.read(&output).len() as f64 / f64::from(limit * 1000);
        assert!(share > 0.85, "{limit} {share}");
    }

    // Its encoder takes no side under 64 pixels and no more than 100 Mbit/s.
    ffmpeg(
        &place,
        "-f lavfi -i testsrc2=size=66x34:rate=15:duration=1 -c:v ffv1 tiny.mkv",
    );
    for limit in ["3KB", "9KB", "90MB"] {
        place
            .run(&[
                "--for",
                "web",
                limit,
                "tiny.mkv",
                "-o",
                "tiny.mp4",
                "--overwrite",
            ])
            .succeeded();
    }

    // This encoder makes less of its bits than it was asked to.
    ffmpeg(
        &place,
        "-f lavfi -i aevalsrc=exprs='0.4*sin(2*PI*t*(200+90*t))|0.3*sin(900*t)':duration=12:sample_rate=48000 sweep.wav",
    );
    for limit in ["60KB", "150KB"] {
        let run = place.run(&["--for", "web", "--json", limit, "sweep.wav"]);
        let result: Value = serde_json::from_str(&run.succeeded().out).unwrap();
        let share = result["size"].as_f64().unwrap() / result["limit"].as_f64().unwrap();
        assert!((0.93..1.0).contains(&share), "{result}");
    }

    ffmpeg(&place, "-i a.mov -vn sound.wav");
    place
        .run(&["--for", "web", "20KB", "sound.wav"])
        .succeeded();
    assert_eq!(
        probe(&place, "sound-under-20KB.ogg")["streams"][0]["codec_name"],
        "opus"
    );
}

#[test]
fn a_first_try_that_is_far_too_large_is_not_the_last() {
    let place = Place::new();
    // The noise is where no samples are taken, so that they promise too much.
    ffmpeg(
        &place,
        "-f lavfi -i testsrc2=size=160x120:rate=10:duration=24,noise=c0s=30:c0f=t:enable='lt(mod(t,8),2)+gt(mod(t,8),6)' \
         -c:v libx264 -qp 8 -preset ultrafast -pix_fmt yuv420p a.mov",
    );
    let run = place.run(&["--for", "web", "120KB", "a.mov"]).succeeded();
    assert!(run.out.contains("AV1 160x120, 10 fps"), "{}", run.out);
}

#[test]
fn an_animated_gif_becomes_a_video() {
    let place = Place::new();
    ffmpeg(
        &place,
        "-f lavfi -i testsrc=size=160x120:rate=10:duration=2 -vf colorkey=black:0.1,split[a][b];[a]palettegen[p];[b][p]paletteuse a.gif",
    );
    let run = place.run(&["20KB", "a.gif"]).succeeded();
    assert!(run.out.contains("was GIF 160x120, 10 fps"), "{}", run.out);
    let answer = probe(&place, "a-under-20KB.mp4");
    assert!((seconds(streams(&answer, "video")[0]) - 2.0).abs() < 0.2);

    // The left half is blue and the right half transparent red.
    ffmpeg(
        &place,
        "-f lavfi -i color=blue:size=32x64:rate=5:duration=1,format=rgba[l];color=red@0.0:size=32x64:rate=5:duration=1,format=rgba[r];[l][r]hstack \
         -vf split[a][b];[a]palettegen[p];[b][p]paletteuse half.gif",
    );
    place.run(&["10KB", "half.gif"]).succeeded();
    let [left, right] = ["20:40:0:0", "20:40:44:0"]
        .map(|rectangle| colour(&place, "half-under-10KB.mp4", rectangle));
    assert!(left[2] > 200 && left[0] < 60, "{left:?}");
    assert!(right.iter().all(|&value| value > 240), "{right:?}");
}

#[test]
fn a_single_picture_is_still_a_video() {
    let place = Place::new();
    ffmpeg(
        &place,
        "-f lavfi -i testsrc2=size=640x360:rate=30:duration=0.04 -c:v libx264 -qp 6 one.mkv",
    );
    for limit in ["3KB", "8KB"] {
        place
            .run(&[limit, "one.mkv", "-o", "one.mp4", "--overwrite"])
            .succeeded();
        let answer = probe(&place, "one.mp4");
        assert_eq!(streams(&answer, "video").len(), 1);
    }
    let run = place.run(&["1600B", "one.mkv"]);
    let run = run.failed_with("one.mkv cannot fit: ");
    assert!(!run.err.contains("GB"), "{}", run.err);
}

#[test]
fn a_recording_without_a_length_is_measured() {
    let place = Place::new();
    ffmpeg(
        &place,
        &format!(
            "-f lavfi -i {MOVING} -c:v libx264 -qp 5 -preset ultrafast -f matroska -live 1 a.mkv"
        ),
    );
    assert!(probe(&place, "a.mkv")["format"]["duration"].is_null());
    place.run(&["50KB", "a.mkv"]).succeeded();
    assert!(place.read("a-under-50KB.mp4").len() > 40_000);
}

#[test]
fn sound_stays_with_the_picture() {
    let place = Place::new();
    ffmpeg(
        &place,
        &format!(
            "-f lavfi -i {MOVING} -itsoffset 0.7 -f lavfi -i {TONE} -t 3 -c:v libx264 -qp 5 -preset ultrafast -c:a aac -b:a 40k late.mkv"
        ),
    );
    place.run(&["90KB", "late.mkv"]).succeeded();
    let output = Command::new("ffmpeg")
        .current_dir(&place)
        .args(["-hide_banner", "-nostdin", "-i", "late-under-90KB.mp4"])
        .args([
            "-map",
            "0:a",
            "-af",
            "silencedetect=noise=-40dB:d=0.2",
            "-f",
            "null",
            "-",
        ])
        .output()
        .unwrap();
    let messages = String::from_utf8_lossy(&output.stderr);
    let end = messages.split("silence_end: ").nth(1).expect(&messages);
    let end: f64 = end.split(' ').next().unwrap().parse().unwrap();
    assert!((end - 0.7).abs() < 0.06, "{end}");
}

#[test]
fn a_length_that_cannot_be_true_is_measured() {
    let place = Place::new();
    ffmpeg(
        &place,
        &format!("-f lavfi -i {MOVING} -c:v libx264 -qp 5 -preset ultrafast a.mkv"),
    );
    let mut bytes = place.read("a.mkv");
    let duration = bytes
        .windows(3)
        .position(|window| window == b"\x44\x89\x88");
    let start = duration.unwrap() + 3;
    bytes[start..start + 8].copy_from_slice(&2e8_f64.to_be_bytes());
    place.write("a.mkv", bytes);
    let answer = probe(&place, "a.mkv");
    assert!(seconds(&answer["format"]) > 1e5);
    place.run(&["50KB", "a.mkv"]).succeeded();
    // With the wrong length there would be bits for a tiny picture only.
    let answer = probe(&place, "a-under-50KB.mp4");
    assert!(streams(&answer, "video")[0]["width"].as_u64() > Some(200));
}

#[test]
fn a_list_of_other_files_is_never_opened() {
    let place = Place::new();
    ffmpeg(
        &place,
        &format!("-f lavfi -i {MOVING} -c:v libx264 secret.mp4"),
    );
    for (name, content) in [
        ("a.mp4", "ffconcat version 1.0\nfile secret.mp4\n"),
        ("b.mp4", "#EXTM3U\n#EXTINF:3,\nsecret.mp4\n#EXT-X-ENDLIST\n"),
        (
            "c.mp4",
            "\0\0\0\x18ftypmp42\0\0\0\0mp42isom#EXTM3U\n#EXTINF:3,\nsecret.mp4\n",
        ),
    ] {
        place.write(name, content);
        let run = place.run(&["10KB", name]);
        assert_eq!((run.code, run.out.as_str()), (1, ""), "{name}");
        assert!(
            !place
                .path(&format!("{}-under-10KB.mp4", &name[..1]))
                .exists()
        );
    }
}

#[test]
fn names_what_is_missing() {
    let place = Place::new();
    ffmpeg(&place, &format!("-f lavfi -i {MOVING} -c:v libx264 a.mp4"));
    let run = place
        .command(&["10KB", "a.mp4"])
        .env("PATH", "")
        .output()
        .unwrap();
    let run = crate::Run::from(run);
    run.failed_with("video and audio need ffprobe, which is not installed. Install");
    assert_eq!(place.names(), ["a.mp4"]);
}

#[test]
fn tells_early_that_the_place_is_taken() {
    let place = Place::new();
    ffmpeg(
        &place,
        &format!("-f lavfi -i {MOVING} -c:v libx264 -qp 1 a.mp4"),
    );
    place.write("a-under-50KB.mp4", "mine");
    place
        .run(&["50KB", "a.mp4"])
        .failed_with("a-under-50KB.mp4 exists already");
    place.run(&["50KB", "a.mp4", "-o", "a.webm"]).failed_with(
        "the result for a.mp4 is a .mp4 file, so --output needs a name with this ending",
    );
}

#[cfg(unix)]
#[test]
fn a_signal_also_stops_ffmpeg() {
    let place = Place::new();
    ffmpeg(
        &place,
        "-f lavfi -i testsrc2=size=1280x720:rate=30:duration=20 -c:v libx264 -preset ultrafast -qp 9 a.mp4",
    );
    let mut child = place.command(&["1MB", "a.mp4"]).spawn().unwrap();
    wait_for_samples(&place);
    let id = child.id().to_string();
    Command::new("kill").arg(&id).status().unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(143));
    assert_eq!(place.names(), ["a.mp4"]);
    let left = Command::new("pgrep").args(["-P", &id]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&left.stdout), "");
}

/// Takes many minutes. Run with `make promise`.
#[test]
#[ignore = "takes many minutes"]
fn hundreds_of_combinations_stay_under_the_limit() {
    let place = Place::new();
    let clips = [
        ("still.mp4", "color=navy:size=1280x720:rate=30:duration=20"),
        (
            "busy.mkv",
            "life=size=320x180:rate=30:mold=9:seed=3,scale=1280:720:flags=neighbor,trim=duration=6",
        ),
        ("test.mov", "testsrc2=size=1080x1920:rate=60:duration=5"),
        ("tiny.avi", "testsrc=size=66x34:rate=15:duration=2"),
        (
            "fractal.mp4",
            "mandelbrot=size=640x480:rate=25,trim=duration=9",
        ),
        ("one.mp4", "testsrc2=size=640x360:rate=30:duration=0.04"),
        ("slow.mp4", "testsrc2=size=640x360:rate=1:duration=60"),
    ];
    for (name, source) in clips {
        ffmpeg(
            &place,
            &format!(
                "-f lavfi -i {source} -f lavfi -i anoisesrc=color=pink:duration=60 -shortest -c:v libx264 -preset ultrafast -qp 6 -pix_fmt yuv420p -c:a pcm_s16le -f matroska {name}"
            ),
        );
    }
    ffmpeg(
        &place,
        "-f lavfi -i anoisesrc=color=pink:duration=30 -ac 2 noise.flac",
    );
    ffmpeg(
        &place,
        "-f lavfi -i sine=frequency=900:duration=90 -c:a pcm_s16le tone.wav",
    );
    let (mut fitted, mut refused) = (0, 0);
    for name in clips
        .map(|(name, _)| name)
        .into_iter()
        .chain(["noise.flac", "tone.wav"])
    {
        for target in ["anywhere", "web"] {
            let mut limit = 3_000_u64;
            while limit < 30_000_000 {
                let output = if name.ends_with("flac") || name.ends_with("wav") {
                    if target == "web" {
                        "out.ogg"
                    } else {
                        "out.m4a"
                    }
                } else {
                    "out.mp4"
                };
                let limit_text = format!("{limit}B");
                let arguments = [
                    &limit_text,
                    name,
                    "--for",
                    target,
                    "--overwrite",
                    "--threads",
                    "4",
                    "-o",
                    output,
                ];
                let _ = std::fs::remove_file(place.path(output));
                let run = place.run(&arguments);
                if run.code == 0 {
                    let size = place.read(output).len() as u64;
                    assert!(size < limit, "{name} {target} {limit} {size}");
                    fitted += 1;
                } else {
                    assert!(!run.err.contains(" GB"), "{}", run.err);
                    assert!(
                        run.err.contains(" cannot fit: ")
                            || run.err.contains("a name with this ending"),
                        "{name} {target} {limit}: {}",
                        run.err
                    );
                    assert!(!place.path(output).exists());
                    refused += 1;
                }
                limit = limit * 5 / 3;
            }
        }
    }
    println!("{fitted} results under the limit, {refused} refused");
    assert!(fitted > 200);
}
