//! The commands that draw a page, and the photos between them.

use std::ops::Range;

use lopdf::{Dictionary, Document, Object, Stream};

use super::coding::{Chain, Coding};
use crate::jpeg::container::without_traces;
use crate::metadata::Traces;

/// Photos inside a page are unpacked up to this size.
const MOST_PHOTO: usize = 256 << 20;
/// How often the content may be read again for photos that have no end.
const MOST_READING: usize = 16;

/// What has to change so that a drawing tells nothing.
#[derive(Debug, Default)]
pub(super) struct Findings {
    pub(super) edits: Vec<Edit>,
    pub(super) traces: Traces,
    /// Images that were not understood, so that nobody knows what they tell.
    pub(super) unread: usize,
    /// Whether there is any image.
    pub(super) has_images: bool,
}

/// New bytes for a part of the content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Edit {
    pub(super) range: Range<usize>,
    pub(super) bytes: Vec<u8>,
}

/// The content after all edits, which are in order.
pub(super) fn edited(content: &[u8], edits: &[Edit]) -> Vec<u8> {
    let mut result = Vec::with_capacity(content.len());
    let mut done = 0;
    for edit in edits {
        result.extend(&content[done..edit.range.start]);
        result.extend(&edit.bytes);
        done = edit.range.end;
    }
    result.extend(&content[done..]);
    result
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token<'a> {
    /// As it is written, without the slash.
    Name(&'a [u8]),
    /// A command or a number.
    Word(&'a [u8]),
    /// The start or the end of a list or a dictionary.
    Open,
    Close,
    Text,
}

struct Lexer<'a> {
    content: &'a [u8],
    position: usize,
    /// Whether something was opened and never closed.
    is_cut_off: bool,
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b'\0' | b'\t' | b'\n' | b'\x0c' | b'\r' | b' ')
}

fn is_delimiter(byte: u8) -> bool {
    matches!(
        byte,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

impl<'a> Lexer<'a> {
    fn at(&self, offset: usize) -> Option<u8> {
        self.content.get(self.position + offset).copied()
    }

    fn skip_while(&mut self, is_part: impl Fn(u8) -> bool) -> &'a [u8] {
        let start = self.position;
        while self.at(0).is_some_and(&is_part) {
            self.position += 1;
        }
        &self.content[start..self.position]
    }

    /// The next token and where it starts.
    fn next(&mut self) -> Option<(usize, Token<'a>)> {
        loop {
            self.skip_while(is_space);
            if self.at(0) != Some(b'%') {
                break;
            }
            self.skip_while(|byte| byte != b'\n' && byte != b'\r');
        }
        let is_regular = |byte| !is_space(byte) && !is_delimiter(byte);
        let start = self.position;
        let first = self.at(0)?;
        if is_regular(first) {
            return Some((start, Token::Word(self.skip_while(is_regular))));
        }
        self.position += 1;
        let token = match first {
            b'/' => Token::Name(self.skip_while(is_regular)),
            b'(' => {
                self.skip_text();
                Token::Text
            }
            b'<' if self.at(0) != Some(b'<') => {
                self.skip_while(|byte| byte != b'>');
                self.is_cut_off |= self.at(0).is_none();
                self.position += 1;
                Token::Text
            }
            b'<' => {
                self.position += 1;
                Token::Open
            }
            b'>' => {
                self.position += usize::from(self.at(0) == Some(b'>'));
                Token::Close
            }
            b'[' | b'{' => Token::Open,
            _ => Token::Close,
        };
        self.position = self.position.min(self.content.len());
        Some((start, token))
    }

    fn skip_text(&mut self) {
        let mut depth = 1;
        while depth > 0 {
            match self.at(0) {
                None => {
                    self.is_cut_off = true;
                    return;
                }
                Some(b'\\') => self.position += 1,
                Some(b'(') => depth += 1,
                Some(b')') => depth -= 1,
                Some(_) => {}
            }
            self.position += 1;
        }
    }

    /// Reads the entries of an image after `BI`, up to its data.
    fn entries(&mut self) -> Option<Vec<Entry<'a>>> {
        let mut entries = Vec::new();
        loop {
            let before = self.position;
            let (start, token) = self.next()?;
            let name = match token {
                Token::Name(name) => plain(name),
                Token::Word(word) if word.starts_with(b"ID") => {
                    self.position = start + 2;
                    self.position += usize::from(self.at(0).is_some_and(is_space));
                    return Some(entries);
                }
                _ => {
                    self.position = before;
                    return None;
                }
            };
            let mut names = Vec::new();
            let mut depth = 0_usize;
            loop {
                let before = self.position;
                match self.next()?.1 {
                    Token::Name(name) => names.push(plain(name)),
                    Token::Open => depth += 1,
                    Token::Close if depth == 0 => return None,
                    Token::Close => depth -= 1,
                    // The value is missing, or this is no image.
                    Token::Word(b"ID" | b"BI" | b"EI") => {
                        self.position = before;
                        return None;
                    }
                    Token::Word(_) | Token::Text => {}
                }
                if depth == 0 {
                    break;
                }
            }
            entries.push(Entry {
                name,
                names,
                written: &self.content[start..self.position],
            });
        }
    }
}

/// One entry of an image, and the names in its value.
struct Entry<'a> {
    name: Vec<u8>,
    names: Vec<Vec<u8>>,
    written: &'a [u8],
}

impl Entry<'_> {
    fn is(&self, short: &[u8], long: &[u8]) -> bool {
        self.name == short || self.name == long
    }
}

/// A name without its escapes, such as `/D#43T`.
fn plain(name: &[u8]) -> Vec<u8> {
    let digit = |byte: Option<&u8>| char::from(*byte?).to_digit(16);
    let mut result = Vec::with_capacity(name.len());
    let mut rest = name;
    while let Some((&first, after)) = rest.split_first() {
        let escaped = digit(after.first()).zip(digit(after.get(1)));
        if let (b'#', Some((high, low))) = (first, escaped) {
            result.push((high * 16 + low) as u8);
            rest = &after[2..];
        } else {
            result.push(first);
            rest = after;
        }
    }
    result
}

/// Finds the next place of something, and never reads the same bytes twice.
struct Finder<'a> {
    content: &'a [u8],
    part: &'a [u8],
    /// The first place at or after the last question.
    known: Option<usize>,
}

impl<'a> Finder<'a> {
    fn new(content: &'a [u8], part: &'a [u8]) -> Self {
        Self {
            content,
            part,
            known: Some(0),
        }
    }

    /// Questions have to be in the order of the content.
    fn end_from(&mut self, from: usize) -> Option<usize> {
        let known = self.known?;
        let is_there = known >= from && self.content[known..].starts_with(self.part);
        if !is_there {
            let start = known.max(from).min(self.content.len());
            self.known = find(&self.content[start..], self.part).map(|place| start + place);
        }
        self.known.map(|place| place + self.part.len())
    }
}

pub(super) fn find(content: &[u8], part: &[u8]) -> Option<usize> {
    content
        .windows(part.len())
        .position(|window| window == part)
}

/// Reads the drawing of a page and finds the photos in it that tell something.
pub(super) fn read(document: &Document, content: &[u8]) -> Findings {
    let mut findings = Findings::default();
    let mut lexer = Lexer {
        content,
        position: 0,
        is_cut_off: false,
    };
    let mut ends = (Finder::new(content, b"~>"), Finder::new(content, b">"));
    let mut has_no_end = false;
    let mut reading = 0;
    while let Some((begin, token)) = lexer.next() {
        if token != Token::Word(b"BI") {
            continue;
        }
        findings.has_images = true;
        let Some(entries) = lexer.entries() else {
            findings.unread += 1;
            continue;
        };
        let start = lexer.position;
        let filter = entries.iter().find(|entry| entry.is(b"F", b"Filter"));
        let filters = filter.map_or(&[][..], |entry| &entry.names);
        let first = filters.first().map_or(&b""[..], |name| name);
        let known_end = match first {
            b"A85" | b"ASCII85Decode" => ends.0.end_from(start),
            b"AHx" | b"ASCIIHexDecode" => ends.1.end_from(start),
            b"DCT" | b"DCTDecode" => None,
            _ if has_no_end => None,
            _ => {
                let end = end_of_data(content, start);
                has_no_end = end.is_none();
                end
            }
        };
        let mut dict = Dictionary::new();
        let names = filters.iter().cloned().map(Object::Name).collect();
        dict.set("Filter", Object::Array(names));
        let coding = Chain::of(document, &dict).map(|chain| chain.coding());
        let is_fax = matches!(
            filters.last().map(Vec::as_slice),
            Some(b"CCF" | b"CCITTFaxDecode")
        );
        if coding == Some(Coding::Plain) || is_fax {
            if let Some(end) = known_end {
                lexer.position = end;
            } else {
                findings.unread += 1;
            }
            continue;
        }

        let is_direct = filters.len() == 1;
        let end = known_end.unwrap_or(content.len());
        if is_direct {
            reading += end - start;
        }
        if reading / MOST_READING > content.len() {
            findings.unread += 1;
            return findings;
        }
        let photo = if coding != Some(Coding::Jpeg) {
            None
        } else if is_direct {
            photo_at(&content[start..])
        } else {
            known_end.and_then(|_| packed_photo(document, dict, &content[start..end]))
        };
        let has_parameters = entries.iter().any(|entry| entry.is(b"DP", b"DecodeParms"));
        match photo {
            // Parameters would belong to filters that are gone afterwards.
            Some((bytes, traces, length)) if is_direct || traces.is_empty() || !has_parameters => {
                let end = start + length;
                if is_direct {
                    reading -= content.len() - start;
                }
                lexer.position = end;
                if !traces.is_empty() {
                    findings.traces.extend(traces);
                    findings.edits.push(Edit {
                        range: begin..end,
                        bytes: written(&entries, &bytes),
                    });
                }
            }
            _ => {
                findings.unread += 1;
                lexer.position = known_end.unwrap_or(start);
            }
        }
    }
    if findings.unread == 0 {
        // Nothing should be left, whatever was misunderstood.
        let has_more = lexer.is_cut_off || tells(&edited(content, &findings.edits));
        findings.unread += usize::from(has_more);
    }
    findings
}

/// Whether there is a block of metadata as cameras and programs write it.
pub(super) fn tells(content: &[u8]) -> bool {
    [&b"Exif\0\0"[..], b"ns.adobe.com/xap", b"Photoshop 3.0"]
        .iter()
        .any(|name| find(content, name).is_some())
}

type Photo = (Vec<u8>, Traces, usize);

/// Cleans the photo at the start of the data, and tells where it ends.
fn photo_at(data: &[u8]) -> Option<Photo> {
    let spaces = data.iter().take_while(|&&byte| is_space(byte)).count();
    let photo = without_traces(&data[spaces..])?;
    let traces = photo.traces();
    Some((photo.bytes, traces, spaces + photo.end?))
}

fn packed_photo(document: &Document, dict: Dictionary, data: &[u8]) -> Option<Photo> {
    let chain = Chain::of(document, &dict)?;
    let packed = Stream::new(dict, data.to_vec());
    let photo = without_traces(&chain.unpacked(&packed, chain.outer(), MOST_PHOTO)?)?;
    photo.end?;
    let traces = photo.traces();
    Some((photo.bytes, traces, data.len()))
}

/// The image with a photo that is not packed.
fn written(entries: &[Entry], photo: &[u8]) -> Vec<u8> {
    let mut image = b"BI".to_vec();
    for entry in entries {
        if !entry.is(b"F", b"Filter") && !entry.is(b"L", b"Length") {
            image.push(b' ');
            image.extend(entry.written);
        }
    }
    image.extend(b" /F /DCT ID ");
    image.extend(photo);
    image
}

/// Where `EI` ends the data of an image. The data may hold these letters too, so
/// that what follows has to look like commands.
fn end_of_data(content: &[u8], start: usize) -> Option<usize> {
    const LOOK: usize = 12;
    let mut position = start;
    loop {
        position += find(content.get(position..)?, b"EI")?;
        let after = &content[position + 2..];
        let is_alone = (position == start || is_space(content[position - 1]))
            && after.first().is_none_or(|&byte| is_space(byte));
        let is_text = |&byte: &u8| is_space(byte) || (b' '..0x7f).contains(&byte);
        if is_alone && after.iter().take(LOOK).all(is_text) {
            return Some(position);
        }
        position += 2;
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    const START: &[u8] = b"\xff\xd8";
    const END: &[u8] = b"\xff\xda\0\x02pixels\xff\xd9";
    const COMMENT: &[u8] = b"\xff\xfe\0\x04me";

    fn photo() -> Vec<u8> {
        [START, COMMENT, END].concat()
    }

    fn found(content: &[u8]) -> (Vec<u8>, Findings) {
        let findings = read(&Document::new(), content);
        (edited(content, &findings.edits), findings)
    }

    #[test]
    fn knows_every_spelling_of_a_photo() {
        let clean = [START, END].concat();
        for start in [
            &b"BI /W 9 /F /DCT ID "[..],
            b"BI /W 9 /F[/DCT]ID ",
            b"BI/W 9/F/D#43T ID ",
            b"BI /W 9 /#46 [ /DCTDecode ] ID\n",
            b"BI % ID \n /W 9 /F /DCT\0ID\0",
            b"BI /W 9 /F /DCT ID\r\n",
            b"BI /W 9 /D [(]) <</a[1]>>] /F /DCT /L 99 ID ",
            b"(BI \\) /DCT ID) Tj [(BI)] TJ BI /W 9 /F /DCT ID",
        ] {
            let content = [b"q ", start, &photo(), b" EI Q (x) Tj"].concat();
            let (result, findings) = found(&content);
            let name = String::from_utf8_lossy(start);
            assert_eq!(findings.unread, 0, "{name}");
            assert_eq!(findings.traces.names(), ["descriptions"], "{name}");
            assert!(find(&result, COMMENT).is_none(), "{name}");
            let expected = [b" /F /DCT ID ", &clean[..], b" EI Q (x) Tj"].concat();
            assert!(result.ends_with(&expected), "{name}");
            assert!(find(&result, b"/W 9 ").is_some(), "{name}");
        }
    }

    #[test]
    fn goes_on_behind_other_images() {
        let content = [
            b"BI /W 9 ID \x01\x02 EI \xff BI ( \xff EI Q BI /F /DCT ID ",
            &photo()[..],
            b" EI",
        ]
        .concat();
        let (result, findings) = found(&content);
        assert_eq!((findings.edits.len(), findings.unread), (1, 0));
        assert!(result.starts_with(b"BI /W 9 ID \x01\x02 EI \xff BI ( \xff EI Q BI"));
    }

    #[test]
    fn says_when_an_image_is_not_understood() {
        let cut = [b"BI /F /DCT ID ", &photo()[..9]].concat();
        for content in [
            &cut[..],
            b"BI /W 9",
            b"BI Q",
            b"BI /W ID x EI",
            b"BI /F /Secret ID x EI Q",
            b"BI /F /JPX ID x EI Q",
            b"BI /F [/A85 /DCT] ID x~> EI Q",
            b"BI /F [/A85 /DCT] ID x",
            b"BI /W 9 ID x",
            b"(never closed BI",
        ] {
            let findings = found(content).1;
            assert!(findings.unread > 0, "{}", String::from_utf8_lossy(content));
            assert_eq!(findings.edits.len(), 0);
        }
        for content in [&b""[..], b"q Q", b"(BI /F /DCT ID) Tj", b"/BI gs", b"BIG q"] {
            let findings = found(content).1;
            assert!(findings.unread == 0 && !findings.has_images);
        }
    }

    #[test]
    fn takes_a_time_that_grows_with_the_length_only() {
        let start = Instant::now();
        let endless = [START, b"\xff\xda\0\x02"].concat();
        for (part, end) in [
            (&b" BI /F [/A85 /DCT] ID "[..], &b""[..]),
            (b" BI /F [/A85 /DCT] ID ", b"~>"),
            (b" BI /F [/AHx /DCT] ID ", b""),
            (b" BI /F [/Fl /DCT] ID ", b""),
            (b" BI /W 9 ID ", b""),
            (b" BI /F /DCT ID ", &endless),
            (&[b" BI /F /DCT ID ", &endless[..]].concat(), b""),
            (b" BI /a", b""),
            (b"(", b""),
            (b" BI [", b""),
        ] {
            let content = [&part.repeat(100_000), end].concat();
            assert!(found(&content).1.unread > 0);
        }
        // Reading them again for every image would take hours.
        assert!(start.elapsed() < Duration::from_secs(60));
    }

    #[test]
    fn damage_is_harmless() {
        let content = [b"BI /W 9 /F[/DCT]ID ", &photo()[..], b" EI (a\\) <</B[1]>>"].concat();
        for end in 0..content.len() {
            let _ = found(&content[..end]);
        }
        for position in 0..content.len() {
            for byte in *b"(<[/%# \xff" {
                let mut damaged = content.clone();
                damaged[position] = byte;
                let _ = found(&damaged);
            }
        }
    }
}
