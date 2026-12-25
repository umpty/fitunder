//! Huffman codes made for the symbols that a scan really has.

const SYMBOLS: usize = 256;
const LONGEST_CODE: usize = 16;

/// How often every symbol occurs.
#[derive(Clone)]
pub(super) struct Histogram(pub(super) [u32; SYMBOLS]);

impl Default for Histogram {
    fn default() -> Self {
        Self([0; SYMBOLS])
    }
}

/// The number of bits that each symbol takes.
pub(super) struct Lengths([f32; SYMBOLS]);

impl Lengths {
    pub(super) fn of(&self, symbol: u8) -> f32 {
        self.0[usize::from(symbol)]
    }

    /// Lengths from how often the symbols occur.
    pub(super) fn from_histogram(histogram: &Histogram) -> Self {
        let total: f32 = histogram.0.iter().map(|&count| count as f32 + 0.5).sum();
        Self(std::array::from_fn(|symbol| {
            let share = (histogram.0[symbol] as f32 + 0.5) / total;
            (-share.log2()).clamp(1.0, LONGEST_CODE as f32)
        }))
    }

    #[cfg(test)]
    pub(super) fn guess() -> Self {
        Self::from_histogram(&Histogram::default())
    }
}

/// A canonical code, as the file describes it.
pub(super) struct Code {
    /// The number of codes of each length from 1 to 16.
    pub(super) counts: [u8; LONGEST_CODE],
    /// The symbols, those with the shortest codes first.
    pub(super) symbols: Vec<u8>,
    codes: [(u16, u8); SYMBOLS],
}

impl Code {
    /// The best code of at most 16 bits. The code of only ones stays unused,
    /// as the format asks.
    pub(super) fn new(histogram: &Histogram) -> Self {
        let mut used: Vec<(u64, usize)> = histogram
            .0
            .iter()
            .enumerate()
            .filter(|&(_, &count)| count > 0)
            .map(|(symbol, &count)| (u64::from(count), symbol))
            .collect();
        if used.is_empty() {
            used.push((1, 0));
        }
        used.sort_by(|left, right| right.cmp(left));
        // The reserved code belongs to a symbol that is rarer than all others.
        let mut weights: Vec<u64> = used.iter().map(|&(count, _)| count).collect();
        weights.push(0);
        let mut counts = [0_u8; LONGEST_CODE];
        for length in limited_lengths(&weights) {
            counts[length - 1] += 1;
        }
        if let Some(longest) = counts.iter_mut().rev().find(|count| **count > 0) {
            *longest -= 1;
        }

        let symbols: Vec<u8> = used.iter().map(|&(_, symbol)| symbol as u8).collect();
        let mut codes = [(0, 0); SYMBOLS];
        let (mut code, mut next) = (0_u32, 0);
        for (index, &count) in counts.iter().enumerate() {
            for &symbol in &symbols[next..next + usize::from(count)] {
                codes[usize::from(symbol)] = (code as u16, index as u8 + 1);
                code += 1;
            }
            next += usize::from(count);
            code <<= 1;
        }
        Self {
            counts,
            symbols,
            codes,
        }
    }

    pub(super) fn of(&self, symbol: u8) -> (u16, u8) {
        self.codes[usize::from(symbol)]
    }
}

/// Code lengths of at most 16 for weights in falling order, by package and merge.
fn limited_lengths(weights: &[u64]) -> Vec<usize> {
    #[derive(Clone)]
    struct Package {
        weight: u64,
        members: Vec<u16>,
    }
    let single: Vec<Package> = weights
        .iter()
        .enumerate()
        .rev()
        .map(|(index, &weight)| Package {
            weight,
            members: vec![index as u16],
        })
        .collect();
    let mut packages = single.clone();
    for _ in 1..LONGEST_CODE {
        let mut merged: Vec<Package> = packages
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| Package {
                weight: pair[0].weight + pair[1].weight,
                members: [&pair[0].members[..], &pair[1].members[..]].concat(),
            })
            .collect();
        merged.extend(single.iter().cloned());
        merged.sort_by_key(|package| package.weight);
        packages = merged;
    }
    let mut lengths = vec![0; weights.len()];
    for package in &packages[..2 * (weights.len() - 1)] {
        for &member in &package.members {
            lengths[usize::from(member)] += 1;
        }
    }
    lengths
}

/// Writes bits into the entropy coded part of a file.
#[derive(Default)]
pub(super) struct Bits {
    bytes: Vec<u8>,
    held: u64,
    count: u32,
}

impl Bits {
    pub(super) fn put(&mut self, value: u32, count: u32) {
        self.held = self.held << count | u64::from(value) & ((1 << count) - 1);
        self.count += count;
        while self.count >= 8 {
            self.count -= 8;
            let byte = (self.held >> self.count) as u8;
            self.bytes.push(byte);
            if byte == 0xff {
                self.bytes.push(0);
            }
        }
    }

    /// Fills the last byte with ones and returns everything.
    pub(super) fn finish(mut self) -> Vec<u8> {
        self.put(0x7f, 7);
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn space_used(code: &Code) -> f64 {
        code.counts
            .iter()
            .enumerate()
            .map(|(index, &count)| f64::from(count) / f64::from(1_u32 << (index + 1)))
            .sum()
    }

    #[test]
    fn codes_stay_within_sixteen_bits_and_leave_one_free() {
        let mut histogram = Histogram::default();
        let mut weight = 1_u32;
        for count in histogram.0.iter_mut().take(40) {
            *count = weight;
            weight = (weight * 2).min(1 << 30);
        }
        let code = Code::new(&histogram);
        assert_eq!(code.symbols.len(), 40);
        assert_eq!(
            code.counts
                .iter()
                .map(|&count| usize::from(count))
                .sum::<usize>(),
            40
        );
        assert!(space_used(&code) < 1.0);
        assert!(code.of(39).1 < code.of(0).1);
    }

    #[test]
    fn a_single_symbol_and_none_at_all_get_a_code() {
        let mut histogram = Histogram::default();
        assert_eq!(Code::new(&histogram).symbols, [0]);
        histogram.0[7] = 3;
        let code = Code::new(&histogram);
        assert_eq!((code.of(7), code.counts[0]), ((0, 1), 1));
    }

    #[test]
    fn a_byte_of_ones_is_followed_by_a_zero() {
        let mut bits = Bits::default();
        bits.put(0xff, 8);
        bits.put(1, 1);
        assert_eq!(bits.finish(), [0xff, 0, 0xff, 0]);
    }
}
