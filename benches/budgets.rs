//! Measures the budgets of `docs/brief.md` and fails when one is exceeded.
#![forbid(unsafe_code)]
#![expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "the photo is made of small numbers"
)]

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

const BINARY: &str = env!("CARGO_BIN_EXE_fitunder");
const STARTS: usize = 200;
const PHOTOS: usize = 5;
const MOST_START: Duration = Duration::from_millis(50);
const MOST_PHOTO: Duration = Duration::from_secs(5);

fn main() -> ExitCode {
    let mut out = io::stdout().lock();
    let starts = measured(STARTS, || run(&["--version"], Path::new(".")));
    let start = percentile(starts, 99);
    let _ = writeln!(out, "start, 99th percentile of {STARTS}: {start:?}");

    let directory = std::env::temp_dir().join(format!("fitunder-bench-{}", std::process::id()));
    fs::create_dir(&directory).expect("the temporary directory is writable");
    photo()
        .save(directory.join("photo.jpg"))
        .expect("the photo can be written");
    let arguments = ["1MB", "photo.jpg", "--threads", "8", "--overwrite"];
    let photo = percentile(measured(PHOTOS, || run(&arguments, &directory)), 50);
    fs::remove_dir_all(&directory).expect("the directory is ours");
    let _ = writeln!(out, "photo of 12 megapixels, median of {PHOTOS}: {photo:?}");

    if start < MOST_START && photo < MOST_PHOTO {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn run(arguments: &[&str], directory: &Path) {
    let output = Command::new(BINARY)
        .args(arguments)
        .current_dir(directory)
        .output()
        .expect("the program starts");
    assert!(output.status.success(), "{output:?}");
}

fn measured(times: usize, work: impl Fn()) -> Vec<Duration> {
    let one = |_| {
        let start = Instant::now();
        work();
        start.elapsed()
    };
    (0..times).map(one).collect()
}

fn percentile(mut times: Vec<Duration>, percent: usize) -> Duration {
    times.sort_unstable();
    times[(times.len() - 1) * percent / 100]
}

/// Shapes of all sizes with some grain, which are as hard as a real photo.
fn photo() -> image::RgbImage {
    let mut state = 7_u32;
    image::RgbImage::from_fn(4000, 3000, |x, y| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let wave = |period: f32| (x as f32 / period).sin() * (y as f32 / period * 1.3).cos();
        let light = 128.0 + 50.0 * wave(400.0) + 30.0 * wave(37.0) + 15.0 * wave(5.0);
        let grain = (state >> 27) as f32 - 16.0;
        image::Rgb(
            [light + grain, light * 0.9 + grain, 230.0 - light + grain].map(|value| value as u8),
        )
    })
}
