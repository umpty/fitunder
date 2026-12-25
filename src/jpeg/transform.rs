//! From pixels to the cosine coefficients that a JPEG file stores.

use std::f32::consts::{FRAC_1_SQRT_2, PI};
use std::sync::LazyLock;

pub(super) const SIDE: usize = 8;
pub(super) const BLOCK: usize = SIDE * SIDE;

/// Coefficients are kept in sixteenths, which 16 bits hold without overflow.
pub(super) const PRECISION: f32 = 16.0;

/// The order in which a file stores the coefficients of a block, from coarse to fine.
pub(super) const ZIGZAG: [usize; BLOCK] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

type Block = [i16; BLOCK];

static COSINES: LazyLock<[[f32; SIDE]; SIDE]> = LazyLock::new(|| {
    std::array::from_fn(|frequency| {
        std::array::from_fn(|position| {
            let scale = if frequency == 0 { FRAC_1_SQRT_2 } else { 1.0 };
            let angle = (2 * position + 1) as f32 * frequency as f32 * PI / 16.0;
            scale * angle.cos() / 2.0
        })
    })
});

/// One colour channel with values around zero.
pub(super) struct Channel {
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) values: Vec<f32>,
}

impl Channel {
    /// Averages every two by two values into one.
    pub(super) fn halved(&self) -> Self {
        let (width, height) = (self.width.div_ceil(2), self.height.div_ceil(2));
        let mut values = Vec::with_capacity(width * height);
        for y in 0..height {
            let top = self.row(2 * y);
            let bottom = self.row(2 * y + 1);
            values.extend((0..width).map(|x| {
                let left = 2 * x;
                let right = (left + 1).min(self.width - 1);
                (top[left] + top[right] + bottom[left] + bottom[right]) / 4.0
            }));
        }
        Self {
            width,
            height,
            values,
        }
    }

    /// The coefficients of `wide` by `high` blocks, with the last row and column
    /// of values repeated where the blocks reach beyond them.
    pub(super) fn transformed(&self, wide: usize, high: usize, threads: usize) -> Vec<Block> {
        let mut blocks = vec![[0; BLOCK]; wide * high];
        let rows = high.div_ceil(threads.max(1)).max(1);
        std::thread::scope(|scope| {
            for (part, chunk) in blocks.chunks_mut(wide * rows).enumerate() {
                scope.spawn(move || {
                    for (index, block) in chunk.iter_mut().enumerate() {
                        let row = part * rows + index / wide;
                        *block = self.block(index % wide, row);
                    }
                });
            }
        });
        blocks
    }

    fn row(&self, y: usize) -> &[f32] {
        let start = y.min(self.height - 1) * self.width;
        &self.values[start..start + self.width]
    }

    fn block(&self, column: usize, row: usize) -> Block {
        let mut horizontal = [[0.0; SIDE]; SIDE];
        for (y, line) in horizontal.iter_mut().enumerate() {
            let source = self.row(row * SIDE + y);
            let start = column * SIDE;
            let values: [f32; SIDE] = match source.get(start..start + SIDE) {
                Some(whole) => std::array::from_fn(|x| whole[x]),
                None => std::array::from_fn(|x| source[(start + x).min(self.width - 1)]),
            };
            for (frequency, value) in line.iter_mut().enumerate() {
                *value = dot(&COSINES[frequency], &values);
            }
        }
        std::array::from_fn(|order| {
            let (frequency, x) = (ZIGZAG[order] / SIDE, ZIGZAG[order] % SIDE);
            let column = std::array::from_fn(|y| horizontal[y][x]);
            (dot(&COSINES[frequency], &column) * PRECISION).round() as i16
        })
    }
}

fn dot(left: &[f32; SIDE], right: &[f32; SIDE]) -> f32 {
    left.iter().zip(right).map(|(a, b)| a * b).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flat_block_has_one_coefficient() {
        let channel = Channel {
            width: 3,
            height: 5,
            values: vec![-128.0; 15],
        };
        let blocks = channel.transformed(1, 1, 4);
        assert_eq!(blocks[0][0], -1024 * 16);
        assert!(blocks[0][1..].iter().all(|&value| value == 0));
    }

    #[test]
    fn halving_repeats_the_last_odd_value() {
        let channel = Channel {
            width: 3,
            height: 1,
            values: vec![0.0, 4.0, 10.0],
        };
        assert_eq!(channel.halved().values, [2.0, 10.0]);
    }
}
