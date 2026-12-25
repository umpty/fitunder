//! Rounds coefficients to the steps of a quality, spending bits where they show.

use super::huffman::Lengths;
use super::transform::{BLOCK, PRECISION, SIDE, ZIGZAG};

/// How much one bit has to improve a block, in squared steps, to be worth it.
const WORTH_OF_A_BIT: f32 = 0.06;
/// A coefficient of this many bits or more does not occur with eight bit pixels.
const MOST_BITS: u32 = 11;
/// The longest run of zeros that one symbol can hold.
const LONGEST_RUN: usize = 15;
pub(super) const RUN_OF_SIXTEEN: u8 = 0xf0;
pub(super) const END_OF_BLOCK: u8 = 0;

/// The step size of every coefficient, in the order of the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Steps(pub(super) [u8; BLOCK]);

impl Steps {
    /// Steps that grow with the frequency as the eye gets less sensitive to it.
    ///
    /// `scale` is 1 for a middling quality and close to 0 for the best.
    pub(super) fn new(scale: f32, is_colour: bool) -> Self {
        let (base, reach, growth) = if is_colour {
            (16.0, 2.9, 1.2)
        } else {
            (16.0, 2.7, 1.5)
        };
        Self(std::array::from_fn(|order| {
            let (x, y) = (ZIGZAG[order] % SIDE, ZIGZAG[order] / SIDE);
            let frequency = ((x * x + y * y) as f32).sqrt();
            let step = base * (1.0 + (frequency / reach).powf(growth));
            (step * scale).round().clamp(1.0, 255.0) as u8
        }))
    }

    pub(super) fn plain(&self, block: &[i16; BLOCK]) -> [i16; BLOCK] {
        std::array::from_fn(|order| {
            let exact = f32::from(block[order]) / (f32::from(self.0[order]) * PRECISION);
            exact.round() as i16
        })
    }

    /// Chooses the levels with the best balance of bits and error.
    ///
    /// Walks the block once and keeps, for each coefficient that may be kept,
    /// the cheapest way to get there. `lengths` tells what the symbols cost.
    pub(super) fn balanced(&self, block: &[i16; BLOCK], lengths: &Lengths) -> [i16; BLOCK] {
        let exact: [f32; BLOCK] = std::array::from_fn(|order| {
            f32::from(block[order]) / (f32::from(self.0[order]) * PRECISION)
        });
        let mut result = [0; BLOCK];
        result[0] = exact[0].round() as i16;

        // The error of leaving out everything before a position.
        let mut skipped = [0.0; BLOCK + 1];
        for order in 1..BLOCK {
            skipped[order + 1] = skipped[order] + exact[order] * exact[order];
        }
        let mut cost = [f32::INFINITY; BLOCK];
        let mut level = [0_i16; BLOCK];
        let mut before = [0_usize; BLOCK];
        cost[0] = 0.0;
        let mut kept = [0_usize; BLOCK];
        let mut count = 1;

        for order in 1..BLOCK {
            let size = exact[order].abs();
            let nearest = size.round();
            if nearest < 1.0 {
                continue;
            }
            let shorter = f32::from((1_u16 << (bits(nearest as i16) - 1)) - 1);
            for candidate in [nearest, nearest - 1.0, shorter] {
                if candidate < 1.0 {
                    continue;
                }
                let error = (size - candidate) * (size - candidate);
                let length = bits(candidate as i16);
                for &from in &kept[..count] {
                    let run = order - from - 1;
                    let symbol = ((run % (LONGEST_RUN + 1)) << 4) as u8 | length as u8;
                    let long_runs = (run / (LONGEST_RUN + 1)) as f32;
                    let spent =
                        long_runs * lengths.of(RUN_OF_SIXTEEN) + lengths.of(symbol) + length as f32;
                    let total = cost[from] + skipped[order] - skipped[from + 1]
                        + error
                        + WORTH_OF_A_BIT * spent;
                    if total < cost[order] {
                        cost[order] = total;
                        level[order] = candidate as i16;
                        before[order] = from;
                    }
                }
            }
            kept[count] = order;
            count += 1;
        }

        let end = |last: usize| {
            let rest = skipped[BLOCK] - skipped[last + 1];
            let marker = if last + 1 < BLOCK {
                lengths.of(END_OF_BLOCK)
            } else {
                0.0
            };
            cost[last] + rest + WORTH_OF_A_BIT * marker
        };
        let mut last = kept[..count]
            .iter()
            .copied()
            .min_by(|&left, &right| end(left).total_cmp(&end(right)))
            .unwrap_or_default();
        while last > 0 {
            result[last] = if exact[last] < 0.0 {
                -level[last]
            } else {
                level[last]
            };
            last = before[last];
        }
        result
    }
}

/// The number of bits that a level takes, without its sign.
pub(super) fn bits(level: i16) -> u32 {
    level.unsigned_abs().bit_width().min(MOST_BITS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_grow_with_frequency_and_shrink_with_quality() {
        let (coarse, fine) = (Steps::new(1.0, false), Steps::new(0.01, false));
        assert!(coarse.0[0] < coarse.0[63]);
        assert_eq!(fine.0[0], 1);
        assert_eq!(Steps::new(1000.0, true).0, [255; BLOCK]);
    }

    #[test]
    fn balancing_only_lowers_levels() {
        let steps = Steps::new(1.0, false);
        let mut block = [0; BLOCK];
        for (order, value) in block.iter_mut().enumerate() {
            *value = i16::try_from((order * 977) % 4001).unwrap() - 2000;
        }
        let (plain, balanced) = (
            steps.plain(&block),
            steps.balanced(&block, &Lengths::guess()),
        );
        assert_ne!(plain, balanced);
        for order in 0..BLOCK {
            assert!(balanced[order].abs() <= plain[order].abs());
            assert!(i32::from(balanced[order]) * i32::from(plain[order]) >= 0);
        }
    }
}
