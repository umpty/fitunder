//! Arguments, messages and exit codes.

use crate::Place;

#[test]
fn explains_itself() {
    let place = Place::new();
    let help = place.run(&["--help"]).succeeded().out;
    for part in [
        "Usage: fitunder",
        "--output",
        "Exit codes:",
        "fitunder 10MB clip.mov",
    ] {
        assert!(help.contains(part), "{part}");
    }
    let version = place.run(&["--version"]).succeeded().out;
    assert_eq!(version, format!("fitunder {}\n", env!("CARGO_PKG_VERSION")));
    assert!(
        place
            .run(&["--completions", "zsh"])
            .succeeded()
            .out
            .contains("#compdef fitunder")
    );
    assert!(
        place
            .run(&["--man"])
            .succeeded()
            .out
            .contains(".TH fitunder")
    );
}

#[test]
fn refuses_wrong_usage() {
    let place = Place::new();
    for (arguments, wrong) in [
        (&[][..], "<LIMIT>"),
        (&["10MB"], "<FILE>"),
        (&["10", "a.jpg"], "write a size such as 10MB"),
        (&["10MB", "-"], "standard input needs --output"),
        (
            &["10MB", "a", "b", "-o", "c"],
            "--output takes the result of one file",
        ),
        (&["10MB", "a", "-o", "-", "--json"], "--json and the result"),
        (&["10MB", "a", "--threads", "0"], "0 is not in 1..=256"),
        (&["10MB", "a", "--outputs", "b"], "--output"),
    ] {
        let run = place.run(arguments);
        assert_eq!((run.code, run.out.as_str()), (2, ""), "{arguments:?}");
        assert!(run.err.contains(wrong), "{}", run.err);
        assert!(run.err.contains("Usage: "), "{}", run.err);
    }
}

#[test]
fn says_what_is_wrong_with_a_file() {
    let place = Place::new();
    place.write("empty.jpg", "");
    place.write("list.mp4", "#EXTM3U\n/etc/passwd\n");
    std::fs::create_dir(place.path("folder")).unwrap();
    for (name, message) in [
        ("missing.jpg", "cannot read missing.jpg: "),
        ("empty.jpg", "empty.jpg is empty"),
        (
            "list.mp4",
            "list.mp4 is not a video, image, audio file or PDF",
        ),
        ("folder", "folder is not a file"),
    ] {
        let run = place.run(&["1MB", name]).failed_with(message);
        assert_eq!(run.out, "");
    }
    let run = place
        .run(&["1MB", "--json", "empty.jpg"])
        .failed_with("is empty");
    let expected =
        "{\"input\":\"empty.jpg\",\"error\":\"empty.jpg is empty\",\"impossible\":false}\n";
    assert_eq!(run.out, expected);
}
