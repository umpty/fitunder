//! Pictures made by the tests, and what becomes of them.

use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::metadata::Orientation;
use image::{
    DynamicImage, ImageDecoder, ImageEncoder, ImageFormat, ImageReader, Rgb, RgbImage, Rgba,
    RgbaImage,
};

use crate::Place;

/// Soft shapes with some grain, as a camera sees them.
pub(crate) fn photo(width: u32, height: u32) -> RgbImage {
    let mut state = 7_u32;
    RgbImage::from_fn(width, height, |x, y| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let grain = f64::from(state >> 28);
        let (x, y) = (f64::from(x), f64::from(y));
        let light = 90.0 + 60.0 * (x / 47.0).sin() + 50.0 * (y / 31.0).cos();
        Rgb([
            light + grain,
            light * 0.8 + 20.0 + grain,
            200.0 - light * 0.7 + grain,
        ]
        .map(|value| value.clamp(0.0, 255.0) as u8))
    })
}

/// Flat areas with sharp edges, as on a screen.
fn screenshot(width: u32, height: u32) -> RgbImage {
    RgbImage::from_fn(width, height, |x, y| {
        let is_letter = y % 14 < 9 && (x * 7 + y / 14 * 13) % 11 < 4 && x % 200 > 30;
        match (is_letter, x < 120) {
            (true, _) => Rgb([30, 30, 34]),
            (false, true) => Rgb([225, 230, 240]),
            (false, false) => Rgb([252, 252, 250]),
        }
    })
}

/// A camera, a place and a picture that lies on its side.
pub(crate) fn exif() -> Vec<u8> {
    let mut block = b"II*\0\x08\0\0\0\x03\0".to_vec();
    for (tag, value) in [(0x010f_u16, 0_u32), (0x0112, 6), (0x8825, 0)] {
        block.extend(tag.to_le_bytes());
        block.extend([3, 0, 1, 0, 0, 0]);
        block.extend(value.to_le_bytes());
    }
    block.extend([0; 4]);
    block
}

pub(crate) fn jpeg(picture: &RgbImage, quality: u8, exif: Option<Vec<u8>>) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut bytes, quality);
    if let Some(exif) = exif {
        encoder.set_exif_metadata(exif).unwrap();
    }
    encoder.encode_image(picture).unwrap();
    bytes
}

fn encoded(picture: impl Into<DynamicImage>, format: ImageFormat) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    picture.into().write_to(&mut bytes, format).unwrap();
    bytes.into_inner()
}

fn decoded(bytes: &[u8]) -> DynamicImage {
    image::load_from_memory(bytes).unwrap()
}

fn orientation(bytes: &[u8]) -> Orientation {
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format();
    let mut decoder = reader.unwrap().into_decoder().unwrap();
    decoder.orientation().unwrap()
}

fn contains(bytes: &[u8], part: &[u8]) -> bool {
    bytes.windows(part.len()).any(|window| window == part)
}

/// How far two pictures of the same size are apart on average, per value.
fn distance(left: &DynamicImage, right: &DynamicImage) -> f64 {
    let (left, right) = (left.to_rgb8(), right.to_rgb8());
    assert_eq!(left.dimensions(), right.dimensions());
    let sum: f64 = left
        .iter()
        .zip(right.iter())
        .map(|(&a, &b)| f64::from(a.abs_diff(b)))
        .sum();
    sum / left.len() as f64
}

#[test]
fn a_photo_gets_smaller_and_stays_the_same_picture() {
    let place = Place::new();
    let original = photo(900, 600);
    let bytes = jpeg(&original, 95, None);
    place.write("hill.jpg", &bytes);
    let run = place.run(&["60KB", "hill.jpg"]).succeeded();

    let result = place.read("hill-under-60KB.jpg");
    assert!(
        result.len() < 60_000 && result.len() > 50_000,
        "{}",
        result.len()
    );
    let size = original.dimensions();
    let seen = decoded(&result).resize_exact(size.0, size.1, image::imageops::FilterType::Triangle);
    assert!(distance(&seen, &original.into()) < 8.0);
    assert!(run.out.starts_with("hill-under-60KB.jpg  "), "{}", run.out);
    assert!(run.out.contains("  quality   SSIM 0."), "{}", run.out);
    assert_eq!(place.read("hill.jpg"), bytes);
    assert_eq!(place.names(), ["hill-under-60KB.jpg", "hill.jpg"]);
}

#[test]
fn every_result_is_under_its_limit() {
    let place = Place::new();
    let picture = screenshot(300, 200);
    let mut round = photo(200, 200);
    round.put_pixel(0, 0, Rgb([0; 3]));
    let logo = RgbaImage::from_fn(180, 120, |x, y| {
        Rgba([
            (x * 2) as u8,
            (y * 2) as u8,
            90,
            if (x + y) % 90 < 45 { 255 } else { x as u8 },
        ])
    });
    let files = [
        ("photo.jpg", jpeg(&photo(320, 240), 95, Some(exif()))),
        ("grey.jpg", {
            let mut bytes = Vec::new();
            let grey = DynamicImage::from(photo(250, 131)).into_luma8();
            JpegEncoder::new_with_quality(&mut bytes, 95)
                .encode_image(&grey)
                .unwrap();
            bytes
        }),
        ("screen.png", encoded(picture, ImageFormat::Png)),
        ("logo.png", encoded(logo, ImageFormat::Png)),
        ("photo.png", encoded(round.clone(), ImageFormat::Png)),
        ("photo.bmp", encoded(round.clone(), ImageFormat::Bmp)),
        ("photo.tif", encoded(round.clone(), ImageFormat::Tiff)),
        ("photo.webp", encoded(round, ImageFormat::WebP)),
    ];
    let mut fitted = 0;
    for (name, bytes) in &files {
        place.write(name, bytes);
        let mut limit = 900_u32;
        while limit < bytes.len() as u32 * 2 {
            let output = format!(
                "{limit}-{name}.{}",
                if name.ends_with("jpg") { "jpg" } else { "png" }
            );
            let arguments = [&format!("{limit}B"), *name, "--output", &output];
            let run = place.run(&arguments);
            if run.code == 0 {
                let result = place.read(&output);
                assert!(
                    result.len() < limit as usize,
                    "{name} {limit} {}",
                    result.len()
                );
                assert_eq!(decoded(&result).color().has_alpha(), *name == "logo.png");
                fitted += 1;
            } else {
                run.failed_with(" cannot fit: ");
                assert!(!place.path(&output).exists());
                assert!(limit < 2000, "{name} {limit}");
            }
            limit = limit * 13 / 9 + 1;
        }
    }
    assert!(fitted > 60, "{fitted}");
}

#[test]
fn a_photo_that_only_tells_too_much_keeps_its_pixels() {
    let place = Place::new();
    let plain = jpeg(&photo(200, 100), 90, None);
    let told = jpeg(&photo(200, 100), 90, Some(exif()));
    place.write("a.jpg", &told);
    let limit = format!("{}B", plain.len() + 100);
    let run = place.run(&[&limit, "a.jpg"]).succeeded();
    assert!(
        run.out
            .contains("pixels unchanged\n  removed   location and device\n"),
        "{}",
        run.out
    );

    let result = place.read(&format!("a-under-{limit}.jpg"));
    assert_eq!(orientation(&result), Orientation::Rotate90);
    assert_eq!(decoded(&result), decoded(&told));
    assert!(!contains(&result, &0x8825_u16.to_le_bytes()));
}

#[test]
fn a_photo_on_its_side_is_turned_upright() {
    let place = Place::new();
    place.write("a.jpg", jpeg(&photo(400, 200), 95, Some(exif())));
    place.run(&["9KB", "a.jpg"]).succeeded();
    let result = place.read("a-under-9KB.jpg");
    assert_eq!(orientation(&result), Orientation::NoTransforms);
    let upright = decoded(&result);
    assert_eq!(upright.width() * 2, upright.height());
    let expected = DynamicImage::from(photo(400, 200)).rotate90();
    let size = (expected.width(), expected.height());
    let seen = upright.resize_exact(size.0, size.1, image::imageops::FilterType::Triangle);
    assert!(distance(&seen, &expected) < 8.0);
}

#[test]
fn metadata_stays_when_asked() {
    let place = Place::new();
    place.write("a.jpg", jpeg(&photo(400, 200), 95, Some(exif())));
    for limit in ["9KB", "9MB"] {
        let run = place.run(&["--keep-metadata", limit, "a.jpg"]).succeeded();
        assert!(!run.out.contains("removed"), "{}", run.out);
        let result = place.read(&format!("a-under-{limit}.jpg"));
        assert!(contains(&result, &0x8825_u16.to_le_bytes()));
        let is_untouched = limit == "9MB";
        assert_eq!(orientation(&result) == Orientation::Rotate90, is_untouched);
    }
}

#[test]
fn a_screenshot_stays_exact_when_it_can() {
    let place = Place::new();
    let picture = screenshot(800, 500);
    let raw = encoded(picture.clone(), ImageFormat::Bmp);
    place.write("screen.bmp", raw);
    let run = place.run(&["60KB", "screen.bmp"]).succeeded();
    assert!(
        run.out
            .contains("PNG 800x500, pixels unchanged, was BMP 800x500"),
        "{}",
        run.out
    );
    let result = decoded(&place.read("screen-under-60KB.png"));
    assert_eq!(result.to_rgb8(), picture);
}

#[test]
fn the_ending_of_the_output_decides_the_format() {
    let place = Place::new();
    let logo = RgbaImage::from_pixel(64, 64, Rgba([200, 0, 0, 128]));
    place.write("logo.png", encoded(logo, ImageFormat::Png));
    let run = place
        .run(&["5KB", "logo.png", "-o", "flat.jpg"])
        .succeeded();
    assert!(run.out.contains("left out  transparency"), "{}", run.out);
    let pixel = decoded(&place.read("flat.jpg")).to_rgb8()[(30, 30)];
    assert!(pixel[0] > 200 && pixel[1].abs_diff(127) < 6, "{pixel:?}");

    place.write("a.jpg", jpeg(&photo(64, 64), 90, None));
    place.run(&["50KB", "a.jpg", "-o", "a.png"]).succeeded();
    assert!(place.read("a.png").starts_with(b"\x89PNG"));
    place.run(&["50KB", "a.jpg", "-o", "a.gif"]).failed_with(
        "the result for a.jpg is a .jpg file, so --output needs a name with this ending",
    );
}

#[test]
fn damaged_and_animated_images_are_refused() {
    let place = Place::new();
    let whole = jpeg(&photo(300, 300), 95, None);
    place.write("half.jpg", &whole[..300]);
    place
        .run(&["2KB", "half.jpg"])
        .failed_with("half.jpg is damaged or not supported: ");

    // The header of a picture with more pixels than any memory holds.
    let mut bomb = encoded(RgbImage::new(1, 1), ImageFormat::Png);
    bomb[16..24].copy_from_slice(&[0, 0, 255, 255, 0, 0, 255, 255]);
    place.write("bomb.png", &bomb);
    place
        .run(&["2KB", "bomb.png"])
        .failed_with("bomb.png is damaged or not supported: ");
    assert_eq!(place.names(), ["bomb.png", "half.jpg"]);
}

#[cfg(target_os = "macos")]
#[test]
fn a_photo_of_an_iphone_becomes_a_jpeg() {
    let place = Place::new();
    place.write("a.jpg", jpeg(&photo(640, 400), 95, Some(exif())));
    let made = std::process::Command::new("sips")
        .current_dir(&place)
        .args(["-s", "format", "heic", "a.jpg", "--out", "a.heic"])
        .output();
    assert!(made.unwrap().status.success());
    let run = place.run(&["30KB", "a.heic"]).succeeded();
    assert!(run.out.contains(", was HEIF 400x640"), "{}", run.out);
    let result = place.read("a-under-30KB.jpg");
    assert!(result.len() < 30_000);
    let upright = decoded(&result);
    let expected = DynamicImage::from(photo(640, 400)).rotate90();
    let size = (expected.width(), expected.height());
    let seen = upright.resize_exact(size.0, size.1, image::imageops::FilterType::Triangle);
    assert!(distance(&seen, &expected) < 8.0);
}

#[test]
fn names_what_decodes_a_photo() {
    let place = Place::new();
    place.write("a.heic", b"\0\0\0\x18ftypheic\0\0\0\0mif1heic".repeat(9));
    let run = place.command(&["30KB", "a.heic"]).env("PATH", "").output();
    crate::Run::from(run.unwrap())
        .failed_with("HEIC and AVIF images need heif-dec, which is not installed");
    assert_eq!(place.names(), ["a.heic"]);
}

#[test]
fn says_when_an_exact_copy_has_fewer_bits() {
    let place = Place::new();
    let deep = image::ImageBuffer::from_fn(90, 40, |x, y| image::Luma([(x * y * 17) as u16]));
    place.write(
        "deep.png",
        encoded(DynamicImage::ImageLuma16(deep), ImageFormat::Png),
    );
    let run = place.run(&["90KB", "deep.png"]).succeeded();
    assert!(
        run.out.contains("PNG 90x40, 8 bits per colour\n"),
        "{}",
        run.out
    );
}
