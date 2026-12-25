//! From high dynamic range to the range of every screen.
//!
//! ffmpeg has several filters for this, but each only in some builds. All of
//! them can look colours up in a table, so the table is made here.

use std::fmt::Write;

use super::probe::Light;

/// Entries of the table in each direction.
const SIDE: usize = 33;
/// The brightness that both curves are made for, in candela per square metre.
const PEAK: f64 = 1000.0;
/// The brightness of white paper in high dynamic range, which becomes the white
/// of an ordinary screen (ITU-R BT.2408).
const WHITE: f64 = 203.0;
/// What screens do to the numbers of an ordinary video.
const GAMMA: f64 = 2.2;
/// The part that each colour of BT.2020 has in the brightness.
const BRIGHTNESS: [f64; 3] = [0.2627, 0.6780, 0.0593];
/// From the colours of BT.2020 to those of BT.709 (ITU-R BT.2087).
const TO_STANDARD: [[f64; 3]; 3] = [
    [1.6605, -0.5876, -0.0728],
    [-0.1246, 1.1329, -0.0083],
    [-0.0182, -0.1006, 1.1187],
];

/// Writes the table in the format of a `.cube` file.
pub(super) fn table(light: Light) -> String {
    let mut text = format!("LUT_3D_SIZE {SIDE}\n");
    let value = |step: usize| step as f64 / (SIDE - 1) as f64;
    for blue in 0..SIDE {
        for green in 0..SIDE {
            for red in 0..SIDE {
                let [r, g, b] = standard(light, [red, green, blue].map(value));
                let _ = writeln!(text, "{r:.5} {g:.5} {b:.5}");
            }
        }
    }
    text
}

/// The numbers of an ordinary video for those of one with a high range.
fn standard(light: Light, numbers: [f64; 3]) -> [f64; 3] {
    let shown = match light {
        Light::Standard => return numbers,
        Light::Pq => numbers.map(|number| from_pq(number).min(PEAK)),
        Light::Hlg => {
            let scene = numbers.map(from_hlg);
            let brightness = dot(BRIGHTNESS, scene);
            scene.map(|value| value * brightness.powf(0.2) * PEAK)
        }
    };
    // The strongest colour decides, so that the hue stays the same.
    let strongest = shown.into_iter().fold(0.0, f64::max);
    let factor = if strongest > 0.0 {
        compressed(strongest) / strongest
    } else {
        0.0
    };
    let mixed = TO_STANDARD.map(|row| dot(row, shown) * factor / WHITE);
    within_range(mixed).map(|value| value.powf(1.0 / GAMMA))
}

fn dot(left: [f64; 3], right: [f64; 3]) -> f64 {
    left.iter().zip(right).map(|(a, b)| a * b).sum()
}

/// Takes colour away until nothing is below zero or above one.
fn within_range(colour: [f64; 3]) -> [f64; 3] {
    let grey = dot([0.2126, 0.7152, 0.0722], colour).clamp(0.0, 1.0);
    let lowest = colour.into_iter().fold(f64::INFINITY, f64::min);
    let highest = colour.into_iter().fold(0.0, f64::max);
    let mut share: f64 = 1.0;
    if lowest < 0.0 {
        share = share.min(grey / (grey - lowest));
    }
    if highest > 1.0 {
        share = share.min((1.0 - grey) / (highest - grey));
    }
    colour.map(|value| (grey + (value - grey) * share).clamp(0.0, 1.0))
}

/// Brings the range down to that of white paper. Everything up to the middle
/// tones stays, and highlights bend smoothly (the curve of ITU-R BT.2390).
fn compressed(brightness: f64) -> f64 {
    let (top, white) = (to_pq(PEAK), to_pq(WHITE));
    let level = (to_pq(brightness) / top).min(1.0);
    let highest = white / top;
    let knee = 1.5 * highest - 0.5;
    if level < knee {
        return brightness;
    }
    let part = (level - knee) / (1.0 - knee);
    let (square, cube) = (part * part, part * part * part);
    let bent = (2.0 * cube - 3.0 * square + 1.0) * knee
        + (cube - 2.0 * square + part) * (1.0 - knee)
        + (3.0 * square - 2.0 * cube) * highest;
    from_pq(bent * top)
}

const PQ_M1: f64 = 0.159_301_757_812_5;
const PQ_M2: f64 = 78.843_75;
const PQ_C1: f64 = 0.835_937_5;
const PQ_C2: f64 = 18.851_562_5;
const PQ_C3: f64 = 18.6875;
const PQ_PEAK: f64 = 10_000.0;

/// From a number to candela per square metre (SMPTE ST 2084).
fn from_pq(number: f64) -> f64 {
    let power = number.max(0.0).powf(1.0 / PQ_M2);
    let ratio = (power - PQ_C1).max(0.0) / (PQ_C2 - PQ_C3 * power);
    PQ_PEAK * ratio.powf(1.0 / PQ_M1)
}

fn to_pq(brightness: f64) -> f64 {
    let power = (brightness / PQ_PEAK).powf(PQ_M1);
    ((PQ_C1 + PQ_C2 * power) / (1.0 + PQ_C3 * power)).powf(PQ_M2)
}

/// From a number to the light of the scene, 1 for the brightest (ITU-R BT.2100).
fn from_hlg(number: f64) -> f64 {
    const A: f64 = 0.178_832_77;
    const B: f64 = 0.284_668_92;
    const C: f64 = 0.559_910_73;
    if number <= 0.5 {
        number * number / 3.0
    } else {
        (((number - C) / A).exp() + B) / 12.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grey(light: Light, number: f64) -> f64 {
        let [red, green, blue] = standard(light, [number; 3]);
        assert!((red - green).abs() < 0.002 && (green - blue).abs() < 0.002);
        green
    }

    #[test]
    fn the_curves_hit_their_known_points() {
        assert!((from_pq(1.0) - 10_000.0).abs() < 0.1);
        assert!((from_pq(0.5081) - 100.0).abs() < 0.5);
        assert!((to_pq(from_pq(0.3)) - 0.3).abs() < 1e-9);
        assert!((from_hlg(1.0) - 1.0).abs() < 1e-4);
        assert!((from_hlg(0.5) - 1.0 / 12.0).abs() < 1e-9);
    }

    #[test]
    fn black_stays_black_and_the_brightest_becomes_white() {
        for light in [Light::Pq, Light::Hlg] {
            assert!(grey(light, 0.0) < 0.001);
            assert!(grey(light, 1.0) > 0.995);
            let steps: Vec<f64> = (0..=100)
                .map(|step| grey(light, f64::from(step) / 100.0))
                .collect();
            assert!(steps.windows(2).all(|pair| pair[1] >= pair[0] - 1e-9));
        }
        // White paper is 75 percent in HLG and 58 percent in PQ.
        assert!((grey(Light::Hlg, 0.75) - grey(Light::Pq, 0.58)).abs() < 0.02);
        assert!((0.8..0.95).contains(&grey(Light::Hlg, 0.75)));
    }

    #[test]
    fn strong_colours_keep_their_hue() {
        let [red, green, blue] = standard(Light::Hlg, [0.7, 0.1, 0.1]);
        assert!(
            red > 0.6 && green < 0.3 && blue < 0.3,
            "{red} {green} {blue}"
        );
        for value in standard(Light::Pq, [0.0, 1.0, 0.0]) {
            assert!((0.0..=1.0).contains(&value));
        }
    }

    #[test]
    fn writes_every_entry() {
        assert_eq!(table(Light::Pq).lines().count(), 1 + SIDE * SIDE * SIDE);
    }
}
