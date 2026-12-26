//! Writes JPEG files.
//!
//! The coefficients of a picture are worked out once and can then be written in
//! any quality, which makes the search for the best one that fits fast. The
//! file is progressive, has codes made for its content, and chooses between bits
//! and error for every coefficient.

pub(crate) mod container;
mod huffman;
mod quantize;
mod transform;

use huffman::{Bits, Code, Histogram, Lengths};
use quantize::{END_OF_BLOCK, RUN_OF_SIXTEEN, Steps, bits};
use transform::{BLOCK, Channel, SIDE};

const START_OF_IMAGE: u16 = 0xffd8;
const END_OF_IMAGE: u16 = 0xffd9;
const APPLICATION_0: u16 = 0xffe0;
const QUANTIZATION: u16 = 0xffdb;
const PROGRESSIVE_FRAME: u16 = 0xffc2;
const HUFFMAN_TABLE: u16 = 0xffc4;
const START_OF_SCAN: u16 = 0xffda;

/// The last of the coarse coefficients, which the first scans of a file hold.
const COARSE: usize = 5;
/// The most blocks in a row that one symbol can call empty.
const LONGEST_EMPTY_RUN: u32 = 0x7fff;

/// The largest width and height that the format has.
pub(crate) const LARGEST_SIDE: u32 = 65_535;

/// The best and the worst quality that make sense, as a factor on the steps.
pub(crate) const FINEST: f32 = 0.02;
pub(crate) const COARSEST: f32 = 25.0;

/// How the pixels are laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layout {
    Grey,
    Rgb,
}

/// How much of the colour is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Colour {
    /// For every pixel, which keeps coloured text and lines sharp.
    Full,
    /// For every two by two pixels, which is enough for photos.
    Halved,
}

/// A picture as coefficients, ready to be written in any quality.
pub(crate) struct Coefficients {
    width: u32,
    height: u32,
    planes: Vec<Plane>,
    threads: usize,
}

struct Plane {
    /// Blocks per unit of the scan that holds all planes.
    sampling: usize,
    /// The blocks that hold pixels.
    own: (usize, usize),
    /// The blocks that are stored, which fill whole units.
    stored: (usize, usize),
    blocks: Vec<[i16; BLOCK]>,
}

impl Coefficients {
    /// Transforms `pixels`, which hold `width * height` pixels in `layout`.
    pub(crate) fn new(
        pixels: &[u8],
        (width, height): (u32, u32),
        layout: Layout,
        colour: Colour,
        threads: usize,
    ) -> Self {
        let (wide, high) = (width as usize, height as usize);
        let channels = match layout {
            Layout::Grey => vec![channel(pixels, 1, (wide, high), |pixel| {
                f32::from(pixel[0]) - 128.0
            })],
            Layout::Rgb => colour_channels(pixels, (wide, high), colour),
        };
        let unit = match (layout, colour) {
            (Layout::Rgb, Colour::Halved) => 2,
            _ => 1,
        };
        let units = (wide.div_ceil(SIDE * unit), high.div_ceil(SIDE * unit));
        let planes = channels
            .iter()
            .enumerate()
            .map(|(index, channel)| {
                let sampling = if index == 0 { unit } else { 1 };
                let stored = (units.0 * sampling, units.1 * sampling);
                Plane {
                    sampling,
                    own: (channel.width.div_ceil(SIDE), channel.height.div_ceil(SIDE)),
                    stored,
                    blocks: channel.transformed(stored.0, stored.1, threads),
                }
            })
            .collect();
        Self {
            width,
            height,
            planes,
            threads,
        }
    }

    /// Writes the file with steps of `scale`, from [`FINEST`] to [`COARSEST`].
    ///
    /// `segments` are whole application segments, such as a colour profile.
    pub(crate) fn encode(&self, scale: f32, segments: &[u8]) -> Vec<u8> {
        let steps = [Steps::new(scale, false), Steps::new(scale, true)];
        let planes: Vec<Quantized> = self
            .planes
            .iter()
            .enumerate()
            .map(|(index, plane)| plane.quantized(&steps[index.min(1)], self.threads))
            .collect();

        let mut file = Vec::new();
        file.extend(START_OF_IMAGE.to_be_bytes());
        segment(
            &mut file,
            APPLICATION_0,
            b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0",
        );
        file.extend(segments);
        for (index, steps) in steps.iter().enumerate().take(planes.len()) {
            segment(
                &mut file,
                QUANTIZATION,
                &[&[index as u8][..], &steps.0].concat(),
            );
        }
        self.write_frame(&mut file);
        write_first_scan(&mut file, &planes);
        for (index, range) in scans(planes.len()) {
            write_scan(&mut file, index, &planes[index], range);
        }
        file.extend(END_OF_IMAGE.to_be_bytes());
        file
    }

    fn write_frame(&self, file: &mut Vec<u8>) {
        let mut frame = vec![8];
        frame.extend((self.height as u16).to_be_bytes());
        frame.extend((self.width as u16).to_be_bytes());
        frame.push(self.planes.len() as u8);
        for (index, plane) in self.planes.iter().enumerate() {
            let sampling = plane.sampling as u8;
            frame.extend([
                index as u8 + 1,
                sampling << 4 | sampling,
                index.min(1) as u8,
            ]);
        }
        segment(file, PROGRESSIVE_FRAME, &frame);
    }
}

fn channel(
    pixels: &[u8],
    depth: usize,
    (width, height): (usize, usize),
    value: impl Fn(&[u8]) -> f32,
) -> Channel {
    Channel {
        width,
        height,
        values: pixels.chunks_exact(depth).map(value).collect(),
    }
}

fn colour_channels(pixels: &[u8], size: (usize, usize), colour: Colour) -> Vec<Channel> {
    let weighted = |red: f32, green: f32, blue: f32, zero: f32| {
        channel(pixels, 3, size, move |pixel| {
            let [r, g, b] = [pixel[0], pixel[1], pixel[2]].map(f32::from);
            red * r + green * g + blue * b - zero
        })
    };
    let brightness = weighted(0.299, 0.587, 0.114, 128.0);
    let blue = weighted(-0.168_736, -0.331_264, 0.5, 0.0);
    let red = weighted(0.5, -0.418_688, -0.081_312, 0.0);
    match colour {
        Colour::Full => vec![brightness, blue, red],
        Colour::Halved => vec![brightness, blue.halved(), red.halved()],
    }
}

/// The planes and the coefficients that the scans after the first one hold,
/// ordered so that a file that is still loading looks right early.
fn scans(planes: usize) -> Vec<(usize, (usize, usize))> {
    let last = BLOCK - 1;
    let mut scans = vec![(0, (1, COARSE))];
    scans.extend((1..planes).rev().map(|plane| (plane, (1, last))));
    scans.push((0, (COARSE + 1, last)));
    scans
}

struct Quantized {
    sampling: usize,
    own: (usize, usize),
    stored: (usize, usize),
    levels: Vec<[i16; BLOCK]>,
}

impl Plane {
    fn quantized(&self, steps: &Steps, threads: usize) -> Quantized {
        // Whole samples in each part, so that the number of threads never shows.
        let part = self.blocks.len().div_ceil(threads.max(1)).max(1);
        let part = part.next_multiple_of(ONE_IN);
        let histogram = std::thread::scope(|scope| {
            let parts: Vec<_> = self
                .blocks
                .chunks(part)
                .map(|chunk| scope.spawn(move || typical_symbols(chunk, steps)))
                .collect();
            let mut total = Histogram::default();
            for part in parts {
                let part = part.join().expect("counting symbols cannot fail");
                for (sum, count) in total.0.iter_mut().zip(part.0) {
                    *sum += count;
                }
            }
            total
        });
        let lengths = &Lengths::from_histogram(&histogram);
        let mut levels = vec![[0; BLOCK]; self.blocks.len()];
        std::thread::scope(|scope| {
            for (source, target) in self.blocks.chunks(part).zip(levels.chunks_mut(part)) {
                scope.spawn(move || {
                    for (block, levels) in source.iter().zip(target) {
                        *levels = steps.balanced(block, lengths);
                    }
                });
            }
        });
        Quantized {
            sampling: self.sampling,
            own: self.own,
            stored: self.stored,
            levels,
        }
    }
}

/// One block in so many tells which symbols are common.
const ONE_IN: usize = 4;

/// Counts the symbols of some blocks with plain rounding.
fn typical_symbols(blocks: &[[i16; BLOCK]], steps: &Steps) -> Histogram {
    let mut histogram = Histogram::default();
    for block in blocks.iter().step_by(ONE_IN) {
        let levels = steps.plain(block);
        let mut last = 0;
        for order in (1..BLOCK).filter(|&order| levels[order] != 0) {
            let run = order - last - 1;
            histogram.0[usize::from(RUN_OF_SIXTEEN)] += (run / 16) as u32;
            histogram.0[(run % 16) << 4 | bits(levels[order]) as usize] += 1;
            last = order;
        }
        if last < BLOCK - 1 {
            histogram.0[usize::from(END_OF_BLOCK)] += 1;
        }
    }
    histogram
}

/// One symbol and the bits that follow it.
struct Token {
    symbol: u8,
    extra: u16,
    count: u8,
}

/// Which bits stand for a level, given how many it takes.
fn level_bits(level: i16, count: u32) -> u16 {
    let value = if level < 0 { level - 1 } else { level };
    value as u16 & ((1_u32 << count) - 1) as u16
}

fn level_token(run: usize, level: i16) -> Token {
    let count = bits(level);
    Token {
        symbol: (run << 4) as u8 | count as u8,
        extra: level_bits(level, count),
        count: count as u8,
    }
}

/// The scan with the average of every block, for all planes together.
fn write_first_scan(file: &mut Vec<u8>, planes: &[Quantized]) {
    let mut tokens: [Vec<Token>; 2] = [Vec::new(), Vec::new()];
    let mut order = Vec::new();
    let mut previous = vec![0; planes.len()];
    let units = planes[0].stored;
    let (wide, high) = (units.0 / planes[0].sampling, units.1 / planes[0].sampling);
    for unit in 0..wide * high {
        let (column, row) = (unit % wide, unit / wide);
        for (index, plane) in planes.iter().enumerate() {
            for part in 0..plane.sampling * plane.sampling {
                let x = column * plane.sampling + part % plane.sampling;
                let y = row * plane.sampling + part / plane.sampling;
                let level = plane.levels[y * plane.stored.0 + x][0];
                let table = index.min(1);
                tokens[table].push(level_token(0, level - previous[index]));
                order.push(table);
                previous[index] = level;
            }
        }
    }

    let codes = tokens.each_ref().map(|tokens| code_for(tokens));
    for (table, code) in codes.iter().enumerate().take(planes.len()) {
        write_code(file, table as u8, code);
    }
    let mut header = vec![planes.len() as u8];
    for index in 0..planes.len() {
        header.extend([index as u8 + 1, (index.min(1) as u8) << 4]);
    }
    header.extend([0, 0, 0]);
    segment(file, START_OF_SCAN, &header);
    let mut bits = Bits::default();
    let mut next = tokens.each_ref().map(|tokens| tokens.iter());
    for table in order {
        if let Some(token) = next[table].next() {
            put(&mut bits, &codes[table], token);
        }
    }
    file.extend(bits.finish());
}

/// A scan with some of the other coefficients of one plane.
fn write_scan(file: &mut Vec<u8>, index: usize, plane: &Quantized, range: (usize, usize)) {
    let tokens = tokens(plane, range);
    let code = code_for(&tokens);
    write_code(file, 0x10, &code);
    let (first, last) = (range.0 as u8, range.1 as u8);
    segment(
        file,
        START_OF_SCAN,
        &[1, index as u8 + 1, 0, first, last, 0],
    );
    let mut bits = Bits::default();
    for token in &tokens {
        put(&mut bits, &code, token);
    }
    file.extend(bits.finish());
}

fn tokens(plane: &Quantized, (first, last): (usize, usize)) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut empty = 0;
    for row in 0..plane.own.1 {
        let start = row * plane.stored.0;
        for levels in &plane.levels[start..start + plane.own.0] {
            let mut run = 0;
            for &level in &levels[first..=last] {
                if level == 0 {
                    run += 1;
                    continue;
                }
                finish_empty(&mut tokens, &mut empty);
                while run > 15 {
                    tokens.push(Token {
                        symbol: RUN_OF_SIXTEEN,
                        extra: 0,
                        count: 0,
                    });
                    run -= 16;
                }
                tokens.push(level_token(run, level));
                run = 0;
            }
            if run > 0 {
                empty += 1;
                if empty == LONGEST_EMPTY_RUN {
                    finish_empty(&mut tokens, &mut empty);
                }
            }
        }
    }
    finish_empty(&mut tokens, &mut empty);
    tokens
}

/// Writes how many blocks in a row have nothing more.
fn finish_empty(tokens: &mut Vec<Token>, empty: &mut u32) {
    if *empty == 0 {
        return;
    }
    let count = empty.ilog2();
    tokens.push(Token {
        symbol: (count << 4) as u8,
        extra: (*empty - (1 << count)) as u16,
        count: count as u8,
    });
    *empty = 0;
}

fn code_for(tokens: &[Token]) -> Code {
    let mut histogram = Histogram::default();
    for token in tokens {
        histogram.0[usize::from(token.symbol)] += 1;
    }
    Code::new(&histogram)
}

fn put(bits: &mut Bits, code: &Code, token: &Token) {
    let (value, length) = code.of(token.symbol);
    bits.put(value.into(), length.into());
    bits.put(token.extra.into(), token.count.into());
}

fn write_code(file: &mut Vec<u8>, table: u8, code: &Code) {
    segment(
        file,
        HUFFMAN_TABLE,
        &[&[table][..], &code.counts, &code.symbols].concat(),
    );
}

/// What a segment can hold.
pub(crate) const LONGEST_SEGMENT: usize = 65_533;

/// Writes a marker, the length and the content of a segment, which has at most
/// [`LONGEST_SEGMENT`] bytes.
pub(crate) fn segment(file: &mut Vec<u8>, marker: u16, content: &[u8]) {
    let length = u16::try_from(content.len() + 2)
        .expect("tables are small, profiles are split, and other content is measured before");
    file.extend(marker.to_be_bytes());
    file.extend(length.to_be_bytes());
    file.extend(content);
}
