//! Finds what a HEIC or AVIF photo tells about itself in its structure of boxes.

/// No camera writes more than this about a photo.
const LONGEST: usize = 16 << 20;
/// A photo has a few hundred parts at most.
const MOST_ITEMS: u32 = 65_536;

/// The two blocks that tell about a photo.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Told {
    pub(super) exif: Option<Vec<u8>>,
    pub(super) xmp: Option<Vec<u8>>,
    /// Whether there is a block that could not be read.
    pub(super) is_unread: bool,
}

/// Reads numbers and never goes beyond the end.
#[derive(Clone, Copy)]
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }

    /// A number of 0 to 8 bytes, the most significant first.
    fn number(&mut self, bytes: usize) -> Option<u64> {
        let digits = self.take(bytes.min(8))?;
        Some(
            digits
                .iter()
                .fold(0, |sum, &digit| sum << 8 | u64::from(digit)),
        )
    }

    /// The type and the content of the next box.
    fn next_box(&mut self) -> Option<([u8; 4], &'a [u8])> {
        let whole = self.0;
        let length = self.number(4)?;
        let kind = *self.take(4)?.first_chunk()?;
        let (header, length) = match length {
            0 => (8, whole.len()),
            1 => (16, usize::try_from(self.number(8)?).ok()?),
            _ => (8, usize::try_from(length).ok()?),
        };
        let content = whole.get(header..length)?;
        self.0 = &whole[length..];
        Some((kind, content))
    }
}

fn child(content: &[u8], name: [u8; 4]) -> Option<&[u8]> {
    let mut reader = Reader(content);
    std::iter::from_fn(move || reader.next_box())
        .find(|(kind, _)| *kind == name)
        .map(|(_, content)| content)
}

/// Finds the blocks of a photo.
pub(super) fn told(file: &[u8]) -> Told {
    let mut told = Told::default();
    let Some(meta) = child(file, *b"meta").and_then(|meta| meta.get(4..)) else {
        return told;
    };
    for (id, kind) in items(meta).unwrap_or_default() {
        let content = item(file, meta, id);
        told.is_unread |= content.is_none();
        match kind {
            Kind::Exif => {
                // The number at the start tells where the block begins.
                let block = content.as_deref().and_then(|content| {
                    let mut reader = Reader(content);
                    let skipped = usize::try_from(reader.number(4)?).ok()?;
                    reader.take(skipped)?;
                    Some(reader.0.to_vec())
                });
                let block = block
                    .filter(|block| block.starts_with(b"II*\0") || block.starts_with(b"MM\0*"));
                told.is_unread |= block.is_none();
                told.exif = told.exif.or(block);
            }
            Kind::Xmp => told.xmp = told.xmp.or(content),
        }
    }
    told
}

enum Kind {
    Exif,
    Xmp,
}

/// The numbers of the items that tell something.
fn items(meta: &[u8]) -> Option<Vec<(u64, Kind)>> {
    let mut list = Reader(child(meta, *b"iinf")?);
    let version = list.number(4)? >> 24;
    list.number(if version == 0 { 2 } else { 4 })?;
    let mut items = Vec::new();
    while let Some((kind, content)) = list.next_box() {
        let mut entry = Reader(content);
        let version = entry.number(4)? >> 24;
        if &kind != b"infe" || version < 2 {
            continue;
        }
        let id = entry.number(if version == 2 { 2 } else { 4 })?;
        entry.number(2)?;
        match entry.take(4)? {
            b"Exif" => items.push((id, Kind::Exif)),
            // The name of the item comes first, and ends with a zero.
            b"mime" if entry.0.split(|&byte| byte == 0).nth(1) == Some(b"application/rdf+xml") => {
                items.push((id, Kind::Xmp));
            }
            _ => {}
        }
    }
    Some(items)
}

/// The content of one item, from all places where a part of it is.
fn item(file: &[u8], meta: &[u8], wanted: u64) -> Option<Vec<u8>> {
    let mut places = Reader(child(meta, *b"iloc")?);
    let version = places.number(4)? >> 24;
    let sizes = places.number(2)?;
    let size = |shift: u32| (sizes >> shift & 0xf) as usize;
    let (offset_size, length_size, base_size) = (size(12), size(8), size(4));
    let index_size = if version == 0 { 0 } else { size(0) };
    let id_size = if version < 2 { 2 } else { 4 };
    let count = places.number(id_size)?.min(MOST_ITEMS.into());
    for _ in 0..count {
        let id = places.number(id_size)?;
        let method = if version == 0 {
            0
        } else {
            places.number(2)? & 0xf
        };
        places.number(2)?;
        let base = places.number(base_size)?;
        let parts = places.number(2)?;
        let source = match method {
            0 => Some(file),
            1 => child(meta, *b"idat"),
            _ => None,
        };
        let mut content = Vec::new();
        for _ in 0..parts {
            places.number(index_size)?;
            let start = base.checked_add(places.number(offset_size)?)?;
            let length = usize::try_from(places.number(length_size)?).ok()?;
            if id != wanted {
                continue;
            }
            if length == 0 || content.len().checked_add(length)? > LONGEST {
                return None;
            }
            let start = usize::try_from(start).ok()?;
            content.extend(source?.get(start..start.checked_add(length)?)?);
        }
        if id == wanted {
            return Some(content);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_box(kind: [u8; 4], content: &[u8]) -> Vec<u8> {
        let length = u32::try_from(content.len() + 8).unwrap();
        [&length.to_be_bytes()[..], &kind, content].concat()
    }

    /// The structure of a photo with these two items at the end.
    fn photo(exif: &[u8], xmp: &[u8]) -> Vec<u8> {
        let names = [
            &[0, 0, 0, 0, 0, 2][..],
            &make_box(*b"infe", b"\x02\0\0\x01\0\x07\0\0Exif\0"),
            &make_box(
                *b"infe",
                b"\x02\0\0\x01\0\x08\0\0mime\0application/rdf+xml\0",
            ),
        ];
        let names = make_box(*b"iinf", &names.concat());
        let place = |start: usize| {
            let mut places = vec![0, 0, 0, 0, 0x44, 0, 0, 2];
            for (id, start, length) in [(7, start, exif.len()), (8, start + exif.len(), xmp.len())]
            {
                places.extend([0, id, 0, 0, 0, 1]);
                places.extend(u32::try_from(start).unwrap().to_be_bytes());
                places.extend(u32::try_from(length).unwrap().to_be_bytes());
            }
            let meta = [&[0; 4][..], &names, &make_box(*b"iloc", &places)].concat();
            let start = make_box(*b"ftyp", b"heic\0\0\0\0mif1heic");
            [start, make_box(*b"meta", &meta)].concat()
        };
        let start = place(0).len() + 8;
        [place(start), make_box(*b"mdat", &[exif, xmp].concat())].concat()
    }

    #[test]
    fn finds_the_blocks_of_both_common_encoders() {
        for start in [&b"\0\0\0\x06Exif\0\0"[..], b"\0\0\0\0"] {
            let file = photo(&[start, b"MM\0*block"].concat(), b"<x/>");
            let told = told(&file);
            assert_eq!(told.exif.as_deref(), Some(&b"MM\0*block"[..]));
            assert_eq!(told.xmp.as_deref(), Some(&b"<x/>"[..]));
            assert!(!told.is_unread);
        }
    }

    #[test]
    fn says_when_a_block_cannot_be_read() {
        assert!(told(&photo(b"\0\0\0\x99MM\0*", b"<x/>")).is_unread);
        assert_eq!(told(b""), Told::default());
        let file = photo(b"\0\0\0\0MM\0*block", b"<x/>");
        for end in 0..file.len() {
            let _ = told(&file[..end]);
        }
        for position in 0..file.len() {
            let mut damaged = file.clone();
            damaged[position] = 0xff;
            let _ = told(&damaged);
        }
    }
}
