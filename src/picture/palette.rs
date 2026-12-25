//! Fewer colours: an image as a palette and one number per pixel.

use std::collections::HashMap;

type Colour = [f32; 4];

/// More different colours than this are first rounded together.
const MOST_DISTINCT: usize = 1 << 16;
/// How often the palette is moved towards the colours that it stands for.
const ROUNDS: usize = 4;

/// At most 256 colours and which of them every pixel has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Indexed {
    pub(super) palette: Vec<[u8; 4]>,
    pub(super) indices: Vec<u8>,
}

struct Entry {
    colour: Colour,
    count: f32,
}

/// Reduces pixels of red, green, blue and alpha to `most` colours.
pub(super) fn reduce(pixels: &[u8], most: usize) -> Indexed {
    let (mut histogram, mask) = histogram(pixels);
    let mut palette = split(&mut histogram, most);
    for _ in 0..ROUNDS {
        palette = moved(&histogram, &palette);
    }
    let rounded: Vec<[u8; 4]> = palette
        .iter()
        .map(|colour| colour.map(|value| value.round().clamp(0.0, 255.0) as u8))
        .collect();
    let exact: Vec<Colour> = rounded.iter().map(|colour| colour.map(f32::from)).collect();
    let mut known = HashMap::new();
    let indices = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| {
            let key = key(pixel, mask);
            *known
                .entry(key)
                .or_insert_with(|| nearest(&exact, &key.to_be_bytes().map(f32::from)) as u8)
        })
        .collect();
    Indexed {
        palette: rounded,
        indices,
    }
}

/// A pixel as one number, where all that cannot be seen are the same.
fn key(pixel: &[u8], mask: u32) -> u32 {
    let value = pixel
        .first_chunk()
        .map_or(0, |&pixel| u32::from_be_bytes(pixel));
    if pixel[3] == 0 { 0 } else { value & mask }
}

fn histogram(pixels: &[u8]) -> (Vec<Entry>, u32) {
    let mut mask = u32::MAX;
    loop {
        let mut counts: HashMap<u32, u32> = HashMap::new();
        let fits = pixels.as_chunks::<4>().0.iter().all(|pixel| {
            *counts.entry(key(pixel, mask)).or_default() += 1;
            counts.len() <= MOST_DISTINCT
        });
        if fits {
            let mut keys: Vec<(u32, u32)> = counts.into_iter().collect();
            keys.sort_unstable();
            let entry = |(key, count): (u32, u32)| Entry {
                colour: key.to_be_bytes().map(f32::from),
                count: count as f32,
            };
            return (keys.into_iter().map(entry).collect(), mask);
        }
        // One bit less for every value, except that opaque stays opaque.
        mask = (mask << 1 & 0xfefe_fefe) | 0xff;
    }
}

/// Splits the colours again and again where they differ the most.
fn split(entries: &mut [Entry], most: usize) -> Vec<Colour> {
    let mut boxes = vec![entries];
    let mut spreads = vec![spread(boxes[0])];
    while boxes.len() < most {
        let widest =
            (0..boxes.len()).max_by(|&left, &right| spreads[left].1.total_cmp(&spreads[right].1));
        let Some(widest) = widest.filter(|&index| spreads[index].1 > 0.0) else {
            break;
        };
        let entries = boxes.swap_remove(widest);
        let (axis, _) = spreads.swap_remove(widest);
        entries.sort_by(|left, right| left.colour[axis].total_cmp(&right.colour[axis]));
        let mean = mean(entries)[axis];
        let middle = entries
            .partition_point(|entry| entry.colour[axis] <= mean)
            .clamp(1, entries.len() - 1);
        let (low, high) = entries.split_at_mut(middle);
        spreads.extend([spread(low), spread(high)]);
        boxes.extend([low, high]);
    }
    boxes.iter().map(|entries| mean(entries)).collect()
}

/// The channel in which the colours differ the most, and how much they do.
fn spread(entries: &[Entry]) -> (usize, f32) {
    let mean = mean(entries);
    let mut sums = [0.0; 4];
    for entry in entries {
        for channel in 0..4 {
            let distance = entry.colour[channel] - mean[channel];
            sums[channel] += entry.count * distance * distance;
        }
    }
    let axis = (0..4)
        .max_by(|&left, &right| sums[left].total_cmp(&sums[right]))
        .unwrap_or_default();
    let is_single = entries.len() < 2;
    (axis, if is_single { 0.0 } else { sums[axis] })
}

fn mean(entries: &[Entry]) -> Colour {
    let total: f32 = entries.iter().map(|entry| entry.count).sum();
    std::array::from_fn(|channel| {
        let sum: f32 = entries
            .iter()
            .map(|entry| entry.colour[channel] * entry.count)
            .sum();
        sum / total.max(1.0)
    })
}

fn moved(entries: &[Entry], palette: &[Colour]) -> Vec<Colour> {
    let mut sums = vec![([0.0; 4], 0.0); palette.len()];
    for entry in entries {
        let (sum, total) = &mut sums[nearest(palette, &entry.colour)];
        for (sum, value) in sum.iter_mut().zip(entry.colour) {
            *sum += value * entry.count;
        }
        *total += entry.count;
    }
    sums.iter()
        .zip(palette)
        .map(|(&(sum, total), &old)| {
            if total > 0.0 {
                sum.map(|sum| sum / total)
            } else {
                old
            }
        })
        .collect()
}

fn nearest(palette: &[Colour], colour: &Colour) -> usize {
    let distance = |other: &Colour| -> f32 {
        let pairs = other.iter().zip(colour);
        pairs.map(|(a, b)| (a - b) * (a - b)).sum()
    };
    let (mut best, mut least) = (0, f32::INFINITY);
    for (index, other) in palette.iter().enumerate() {
        let distance = distance(other);
        if distance < least {
            (best, least) = (index, distance);
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn few_colours_stay_exact() {
        let pixels = [
            [255, 0, 0, 255],
            [0, 255, 0, 255],
            [255, 0, 0, 255],
            [9, 9, 9, 0],
            [7, 7, 7, 0],
        ];
        let result = reduce(&pixels.concat(), 8);
        let colour = |index: usize| result.palette[usize::from(result.indices[index])];
        assert_eq!(colour(0), pixels[0]);
        assert_eq!(colour(1), pixels[1]);
        assert_eq!(colour(2), pixels[2]);
        assert_eq!(colour(3), [0; 4]);
        assert_eq!(result.palette.len(), 3);
    }

    #[test]
    fn many_colours_become_close_ones() {
        let mut state = 1_u32;
        let pixels: Vec<u8> = (0..100_000)
            .flat_map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let [red, green, blue, _] = state.to_be_bytes();
                [red, green, blue, 255]
            })
            .collect();
        let result = reduce(&pixels, 256);
        assert_eq!(result.palette.len(), 256);
        assert!(result.palette.iter().all(|colour| colour[3] == 255));
        let error: f64 = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .zip(&result.indices)
            .map(|(pixel, &index)| {
                let colour = result.palette[usize::from(index)];
                let pairs = pixel.iter().zip(colour);
                pairs
                    .map(|(&a, b)| f64::from(a.abs_diff(b)).powi(2))
                    .sum::<f64>()
            })
            .sum::<f64>()
            / 100_000.0;
        assert!(error.sqrt() < 30.0, "{error}");
    }
}
