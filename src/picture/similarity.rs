//! How close a picture is to the original, by the structural similarity index.

use super::{Picture, Pixels};

const WINDOW: usize = 8;
const STEP: usize = 4;
/// The constants of the index for eight bit values.
const STEADY_MEAN: f32 = 6.5025;
const STEADY_CONTRAST: f32 = 58.5225;
/// How much the brightness counts, and each of the two colour channels.
const BRIGHTNESS: f64 = 0.8;
const COLOUR: f64 = 0.1;

/// The channels of a picture, prepared to be compared with many others.
pub(crate) struct Reference {
    planes: Vec<Plane>,
}

struct Plane {
    width: usize,
    height: usize,
    values: Vec<f32>,
}

impl Reference {
    pub(crate) fn new(picture: &Picture) -> Self {
        let size = (picture.width as usize, picture.height as usize);
        Self {
            planes: planes(&picture.pixels, size),
        }
    }

    /// The similarity from 0 to 1 of a picture with the same size and layout.
    pub(crate) fn similarity(&self, other: &Self, threads: usize) -> f64 {
        let score = |index: usize| {
            self.planes
                .iter()
                .skip(index)
                .step_by(3)
                .zip(other.planes.iter().skip(index).step_by(3))
                .map(|(left, right)| left.similarity(right, threads))
                .fold(1.0, f64::min)
        };
        let brightness = score(0);
        if self.planes.len() == 1 {
            return brightness;
        }
        BRIGHTNESS * brightness + COLOUR * (score(1) + score(2))
    }
}

/// Brightness and colour, twice for a picture with transparency: once as it
/// looks on white and once on black.
fn planes(pixels: &Pixels, size: (usize, usize)) -> Vec<Plane> {
    let on = |background: f32| {
        move |pixel: &[u8]| {
            let alpha = f32::from(pixel[3]) / 255.0;
            [pixel[0], pixel[1], pixel[2]]
                .map(|value| f32::from(value) * alpha + background * (1.0 - alpha))
        }
    };
    match pixels {
        Pixels::Grey(values) => vec![Plane::new(size, values.iter().map(|&value| value.into()))],
        Pixels::Rgb(values) => colours(values, 3, size, |pixel| {
            [pixel[0], pixel[1], pixel[2]].map(f32::from)
        }),
        Pixels::Rgba(values) => {
            let mut planes = colours(values, 4, size, on(255.0));
            planes.extend(colours(values, 4, size, on(0.0)));
            planes
        }
    }
}

fn colours(
    values: &[u8],
    depth: usize,
    size: (usize, usize),
    colour: impl Fn(&[u8]) -> [f32; 3],
) -> Vec<Plane> {
    let plane = |weights: [f32; 3]| {
        Plane::new(
            size,
            values.chunks_exact(depth).map(|pixel| {
                let colour = colour(pixel);
                weights[0] * colour[0] + weights[1] * colour[1] + weights[2] * colour[2]
            }),
        )
    };
    vec![
        plane([0.299, 0.587, 0.114]),
        plane([-0.169, -0.331, 0.5]).halved(),
        plane([0.5, -0.419, -0.081]).halved(),
    ]
}

impl Plane {
    fn new((width, height): (usize, usize), values: impl Iterator<Item = f32>) -> Self {
        Self {
            width,
            height,
            values: values.collect(),
        }
    }

    fn halved(&self) -> Self {
        let size = (self.width.div_ceil(2), self.height.div_ceil(2));
        let at = |x: usize, y: usize| {
            self.values[y.min(self.height - 1) * self.width + x.min(self.width - 1)]
        };
        let values = (0..size.0 * size.1).map(|index| {
            let (x, y) = (index % size.0 * 2, index / size.0 * 2);
            (at(x, y) + at(x + 1, y) + at(x, y + 1) + at(x + 1, y + 1)) / 4.0
        });
        Self::new(size, values)
    }

    fn similarity(&self, other: &Self, threads: usize) -> f64 {
        let starts = |length: usize| (length.saturating_sub(WINDOW)) / STEP + 1;
        let (columns, rows) = (starts(self.width), starts(self.height));
        let part = rows.div_ceil(threads.max(1));
        let total: f64 = std::thread::scope(|scope| {
            let parts: Vec<_> = (0..rows)
                .step_by(part)
                .map(|first| {
                    scope.spawn(move || {
                        (first..(first + part).min(rows))
                            .flat_map(|row| (0..columns).map(move |column| (column, row)))
                            .map(|(column, row)| {
                                f64::from(self.window(other, column * STEP, row * STEP))
                            })
                            .sum::<f64>()
                    })
                })
                .collect();
            let sum = |part: std::thread::ScopedJoinHandle<'_, f64>| {
                part.join().expect("comparing numbers cannot fail")
            };
            parts.into_iter().map(sum).sum()
        });
        total / (columns * rows) as f64
    }

    fn window(&self, other: &Self, left: usize, top: usize) -> f32 {
        let right = (left + WINDOW).min(self.width);
        let bottom = (top + WINDOW).min(self.height);
        let [
            mut sum,
            mut other_sum,
            mut square,
            mut other_square,
            mut product,
        ] = [0.0_f32; 5];
        for y in top..bottom {
            let row = y * self.width;
            let line = &self.values[row + left..row + right];
            let other_line = &other.values[row + left..row + right];
            for (&a, &b) in line.iter().zip(other_line) {
                sum += a;
                other_sum += b;
                square += a * a;
                other_square += b * b;
                product += a * b;
            }
        }
        let count = ((right - left) * (bottom - top)) as f32;
        let (mean, other_mean) = (sum / count, other_sum / count);
        let variance = square / count - mean * mean;
        let other_variance = other_square / count - other_mean * other_mean;
        let covariance = product / count - mean * other_mean;
        let alike = (2.0 * mean * other_mean + STEADY_MEAN)
            / (mean * mean + other_mean * other_mean + STEADY_MEAN);
        alike * (2.0 * covariance + STEADY_CONTRAST) / (variance + other_variance + STEADY_CONTRAST)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(pixels: Pixels, width: u32, height: u32) -> Reference {
        Reference::new(&Picture {
            width,
            height,
            pixels,
            profile: None,
        })
    }

    #[test]
    fn equal_pictures_are_alike_and_noise_is_not() {
        let noise: Vec<u8> = (0..30_u32 * 20 * 3)
            .map(|index| (index * 7919 % 251) as u8)
            .collect();
        let original = picture(Pixels::Rgb(noise.clone()), 30, 20);
        assert!((original.similarity(&original, 4) - 1.0).abs() < 1e-6);
        let flat = picture(Pixels::Rgb(vec![125; noise.len()]), 30, 20);
        assert!(original.similarity(&flat, 4) < 0.5);
    }

    #[test]
    fn a_picture_smaller_than_a_window_is_compared() {
        let dot = |value| picture(Pixels::Grey(vec![value]), 1, 1);
        assert!(dot(0).similarity(&dot(255), 4) < 0.1);
        assert!(dot(9).similarity(&dot(9), 4) > 0.99);
    }

    #[test]
    fn transparency_shows_against_one_of_the_backgrounds() {
        let white = |alpha| picture(Pixels::Rgba([255, 255, 255, alpha].repeat(64)), 8, 8);
        assert!(white(255).similarity(&white(0), 1) < 0.5);
    }
}
