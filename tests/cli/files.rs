//! What happens to the files around the result.

use std::fs;
use std::io::Write;
use std::process::Stdio;

use image::{Rgb, RgbImage};

use crate::{Place, Run};

fn picture() -> Vec<u8> {
    let picture = RgbImage::from_fn(300, 200, |x, y| Rgb([(x * y) as u8, x as u8, y as u8]));
    let mut bytes = std::io::Cursor::new(Vec::new());
    picture
        .write_to(&mut bytes, image::ImageFormat::Bmp)
        .unwrap();
    bytes.into_inner()
}

#[test]
fn never_replaces_a_file_unasked() {
    let place = Place::new();
    place.write("a.bmp", picture());
    place.write("b.png", "mine");
    let arguments = ["5KB", "a.bmp", "-o", "b.png"];
    place
        .run(&arguments)
        .failed_with("b.png exists already. --overwrite replaces it");
    assert_eq!(place.read("b.png"), b"mine");
    place
        .run(&[&arguments[..], &["--overwrite"]].concat())
        .succeeded();
    assert!(place.read("b.png").len() > 1000);
}

#[test]
fn never_replaces_the_original() {
    let place = Place::new();
    place.write("a.png", picture());
    fs::hard_link(place.path("a.png"), place.path("same.png")).unwrap();
    // Elsewhere the other name is replaced, and the original stays.
    let names = if cfg!(unix) { 3 } else { 2 };
    fs::create_dir(place.path("b")).unwrap();
    for name in &["a.png", "b/../a.png", "same.png"][..names] {
        place
            .run(&["5KB", "a.png", "--overwrite", "-o", name])
            .failed_with("is the original, which is never replaced");
    }
    assert_eq!(place.read("a.png"), picture());
}

#[test]
fn says_where_it_cannot_write() {
    let place = Place::new();
    place.write("a.bmp", picture());
    place
        .run(&["5KB", "a.bmp", "-o", "missing/b.png"])
        .failed_with("cannot write missing: ");
    assert_eq!(place.names(), ["a.bmp"]);
}

#[test]
fn reads_and_writes_pipes() {
    let place = Place::new();
    let mut child = place
        .command(&["5KB", "-", "--output", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&picture()).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{}", Run::from(output).err);
    assert!(output.stdout.len() < 5000);
    assert!(image::load_from_memory(&output.stdout).is_ok());
}

#[test]
fn a_closed_pipe_does_not_stop_the_work() {
    let place = Place::new();
    place.write("a.bmp", picture());
    place.write("b.bmp", picture());
    let mut child = place
        .command(&["5KB", "a.bmp", "b.bmp"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let run = Run::from(child.wait_with_output().unwrap());
    assert_eq!((run.code, run.err.as_str()), (0, ""));
    assert_eq!(place.names().len(), 4);
}

#[test]
fn takes_any_name() {
    let place = Place::new();
    for name in ["-y.bmp", "a b\u{e9}.bmp", "http:x.bmp", "%d.bmp"] {
        if cfg!(windows) && name.contains(':') {
            continue;
        }
        place.write(name, picture());
        place.run(&["5KB", "--", name]).succeeded();
        let stem = name.strip_suffix(".bmp").unwrap();
        let is_there = ["png", "jpg"]
            .iter()
            .any(|ending| place.path(&format!("{stem}-under-5KB.{ending}")).exists());
        assert!(is_there, "{name}");
    }
}

#[test]
fn goes_on_after_a_file_that_fails() {
    let place = Place::new();
    place.write("a.bmp", picture());
    place.write("text.txt", "text");
    let run = place
        .run(&["5KB", "--json", "text.txt", "a.bmp"])
        .failed_with("text.txt is not");
    let lines: Vec<&str> = run.out.lines().collect();
    assert_eq!(lines.len(), 2);
    let result: serde_json::Value = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(result["input"], "a.bmp");
    assert_eq!(result["limit"], 5000);
    assert_eq!(result["original_size"], picture().len());
    let output = result["output"].as_str().unwrap();
    assert_eq!(result["size"], place.read(output).len());
}

#[test]
fn a_mail_leaves_less_room() {
    let place = Place::new();
    place.write("a.bmp", picture());
    let run = place
        .run(&["60KB", "--mail", "--json", "a.bmp"])
        .succeeded();
    let result: serde_json::Value = serde_json::from_str(&run.out).unwrap();
    assert_eq!(result["limit"], 29_230);
}

#[cfg(unix)]
mod unix {
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::time::{Duration, Instant};

    use super::*;

    fn mode(place: &Place, name: &str) -> u32 {
        let metadata = fs::metadata(place.path(name)).unwrap();
        metadata.permissions().mode() & 0o777
    }

    #[test]
    fn the_result_is_as_private_as_the_original() {
        let place = Place::new();
        place.write("a.bmp", picture());
        for wanted in [0o600, 0o644] {
            fs::set_permissions(place.path("a.bmp"), fs::Permissions::from_mode(wanted)).unwrap();
            place
                .run(&["5KB", "a.bmp", "-o", "b.png", "--overwrite"])
                .succeeded();
            assert_eq!(mode(&place, "b.png"), wanted);
        }
    }

    #[test]
    fn replaces_a_link_and_not_its_target() {
        let place = Place::new();
        place.write("a.bmp", picture());
        place.write("target", "mine");
        symlink("target", place.path("b.png")).unwrap();
        place
            .run(&["5KB", "a.bmp", "-o", "b.png", "--overwrite"])
            .succeeded();
        assert_eq!(place.read("target"), b"mine");
        assert!(place.read("b.png").len() > 1000);
    }

    #[test]
    fn a_signal_leaves_nothing_behind() {
        let place = Place::new();
        for (signal, code) in [("-INT", 130), ("-TERM", 143)] {
            let mut child = place
                .command(&["5KB", "-", "--output", "b.png"])
                .stdin(Stdio::piped())
                .spawn()
                .unwrap();
            let input = child.stdin.take();
            let start = Instant::now();
            // It waits for its input in the workspace by now.
            while !place
                .names()
                .iter()
                .any(|name| name.starts_with(".fitunder-"))
            {
                assert!(start.elapsed() < Duration::from_secs(300));
                std::thread::yield_now();
            }
            let id = child.id().to_string();
            std::process::Command::new("kill")
                .args([signal, &id])
                .status()
                .unwrap();
            assert_eq!(child.wait().unwrap().code(), Some(code));
            drop(input);
            assert_eq!(place.names(), [""; 0]);
        }
    }
}
