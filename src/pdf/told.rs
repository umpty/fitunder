//! Leaves out what the document and the images in it tell about their origin.

use lopdf::{Dictionary, Document, Object, ObjectId, Stream};

use super::coding::{Chain, Coding, visit_mut};
use crate::jpeg::container::without_traces;
use crate::metadata::{Trace, Traces};

/// Content with more than this is not searched for images.
const MOST_CONTENT: usize = 256 << 20;
/// The entries of an image inside a page take at most this many bytes.
const LONGEST_ENTRIES: usize = 2000;

/// What was found, and what is still there.
#[derive(Debug, Default)]
pub(super) struct Told {
    pub(super) removed: Traces,
    /// Images that may tell something and could not be read.
    pub(super) unread_images: usize,
    pub(super) attachments: usize,
    pub(super) has_names_in_comments: bool,
    /// Whether the document said that it is made for archives.
    pub(super) was_for_archives: bool,
}

/// Removes who made the document, when and with what, also from its images.
pub(super) fn remove(document: &mut Document) -> Told {
    let mut told = Told::default();
    remove_information(document, &mut told);
    let ids: Vec<ObjectId> = document.objects.keys().copied().collect();
    for id in ids {
        let Ok(stream) = document.get_object(id).and_then(Object::as_stream) else {
            continue;
        };
        match cleaned(document, stream) {
            Cleaned::Nothing => {}
            Cleaned::Unread => told.unread_images += 1,
            Cleaned::Changed(new, traces, unread) => {
                told.removed.extend(traces);
                told.unread_images += unread;
                document.objects.insert(id, (*new).into());
            }
        }
    }
    told
}

fn remove_information(document: &mut Document, told: &mut Told) {
    if let Some(information) = document.trailer.remove(b"Info")
        && let Ok((_, Object::Dictionary(information))) = document.dereference(&information)
    {
        for (name, value) in information {
            let is_empty = value.as_str().is_ok_and(<[u8]>::is_empty);
            if !is_empty && name != b"Trapped" {
                told.removed.add_named(&String::from_utf8_lossy(name));
            }
        }
    }
    document.trailer.remove(b"ID");

    let mut packets = Vec::new();
    let mut has_dates = false;
    for object in document.objects.values_mut() {
        visit_mut(object, &mut |dict| {
            packets.extend(dict.remove(b"Metadata"));
            packets.extend(dict.remove(b"PieceInfo"));
            dict.remove(b"LastModified");
            if is_comment(dict) {
                has_dates |= dict.remove(b"M").is_some();
                has_dates |= dict.remove(b"CreationDate").is_some();
                told.has_names_in_comments |= dict.has(b"T");
            }
            told.attachments += usize::from(dict.has(b"EF"));
        });
    }
    if has_dates {
        told.removed.add(Trace::Date);
    }
    for packet in packets {
        let stream = document.dereference(&packet).ok();
        let stream = stream.and_then(|(_, object)| object.as_stream().ok());
        let content = stream.and_then(|stream| {
            let chain = Chain::of(document, &stream.dict)?;
            chain.unpacked(stream, chain.outer(), MOST_CONTENT)
        });
        let Some(content) = content else {
            told.removed.add(Trace::Other);
            continue;
        };
        told.was_for_archives |= find(&content, b"pdfaid").is_some();
        told.removed.extend(Traces::in_xmp(&content));
    }
}

/// Whether this is a note on a page, and not a link or a field of a form.
fn is_comment(dict: &Dictionary) -> bool {
    let kind = dict.get(b"Subtype").and_then(Object::as_name);
    dict.has(b"Rect") && kind.is_ok_and(|kind| !matches!(kind, b"Widget" | b"Link"))
}

enum Cleaned {
    Nothing,
    /// It may tell something, and nobody can say what.
    Unread,
    /// A new stream, what the old one told, and images in it that stay.
    Changed(Box<Stream>, Traces, usize),
}

fn cleaned(document: &Document, stream: &Stream) -> Cleaned {
    let is_image = matches!(
        stream.dict.get(b"Subtype").and_then(Object::as_name),
        Ok(b"Image")
    );
    let Some(chain) = Chain::of(document, &stream.dict) else {
        return if is_image {
            Cleaned::Unread
        } else {
            Cleaned::Nothing
        };
    };
    match chain.coding() {
        coding @ (Coding::Jpeg | Coding::Jpeg2000) => {
            let Some(packed) = chain.unpacked(stream, chain.outer(), usize::MAX) else {
                return Cleaned::Unread;
            };
            let found = if coding == Coding::Jpeg {
                without_traces(&packed).map(|jpeg| (jpeg.traces(), jpeg.bytes))
            } else {
                without_boxes(&packed)
            };
            match found {
                None => Cleaned::Unread,
                Some((traces, _)) if traces.is_empty() => Cleaned::Nothing,
                Some((traces, bytes)) => {
                    let mut new = stream.clone();
                    chain.put_unpacked(&mut new, chain.outer(), bytes);
                    Cleaned::Changed(Box::new(new), traces, 0)
                }
            }
        }
        Coding::Plain if !is_image && may_draw(&stream.dict) => page(document, stream, &chain),
        // Fax and JBIG2 have no place for metadata. Any other filter is unknown.
        Coding::Other if is_image && !is_fax(document, &stream.dict) => Cleaned::Unread,
        Coding::Plain | Coding::Other => Cleaned::Nothing,
    }
}

fn is_fax(document: &Document, dict: &Dictionary) -> bool {
    let filter = dict.get_deref(b"Filter", document);
    let last = match filter {
        Ok(Object::Array(names)) => names.last(),
        Ok(name) => Some(name),
        Err(_) => None,
    };
    let last = last.and_then(|name| document.dereference(name).ok());
    let name = last.and_then(|(_, name)| name.as_name().ok());
    matches!(name, Some(b"CCITTFaxDecode" | b"CCF" | b"JBIG2Decode"))
}

/// Whether a stream can be a page, a form, a pattern or a letter of a font.
fn may_draw(dict: &Dictionary) -> bool {
    let is_file = [&b"EmbeddedFile"[..], b"XRef", b"ObjStm", b"Metadata"]
        .iter()
        .any(|kind| dict.has_type(kind));
    let is_font = dict.has(b"Length1")
        || matches!(
            dict.get(b"Subtype").and_then(Object::as_name),
            Ok(b"Type1C" | b"CIDFontType0C" | b"OpenType")
        );
    !is_file && !is_font
}

/// Cleans the images that stand in the middle of the drawing of a page.
fn page(document: &Document, stream: &Stream, chain: &Chain) -> Cleaned {
    let Some(content) = chain.unpacked(stream, chain.outer(), MOST_CONTENT) else {
        return Cleaned::Nothing;
    };
    let (mut new, mut traces, mut unread) = (Vec::new(), Traces::default(), 0);
    let mut done = 0;
    while let Some((entries, start)) = next_image(&content, done) {
        new.extend(&content[done..start]);
        done = start;
        if find(entries, b"/DCT").is_none() {
            continue;
        }
        match photo(document, entries, &content[start..]) {
            Some(photo) if photo.traces.is_empty() => {}
            // A length that would be wrong afterwards.
            Some(photo) if find(entries, b"/L").is_none() => {
                new.truncate(new.len() - entries.len() - AFTER_ENTRIES);
                new.extend(&photo.entries);
                new.extend(b" ID ");
                new.extend(&photo.bytes);
                traces.extend(photo.traces);
                done = start + photo.end;
            }
            _ => unread += 1,
        }
    }
    new.extend(&content[done..]);
    if traces.is_empty() && unread == 0 {
        return Cleaned::Nothing;
    }
    let mut result = stream.clone();
    if !traces.is_empty() {
        chain.put_unpacked(&mut result, chain.outer(), new);
    }
    Cleaned::Changed(Box::new(result), traces, unread)
}

/// A photo inside a page that tells nothing any more.
struct Photo {
    entries: Vec<u8>,
    bytes: Vec<u8>,
    traces: Traces,
    /// Where the old data ends.
    end: usize,
}

/// Reads the photo at the start of `data`, which may be written as text.
fn photo(document: &Document, entries: &[u8], data: &[u8]) -> Option<Photo> {
    let list = find(entries, b"[").zip(find(entries, b"]"));
    let Some((open, close)) = list.filter(|(open, close)| open < close) else {
        let photo = without_traces(data)?;
        return Some(Photo {
            entries: entries.to_vec(),
            traces: photo.traces(),
            end: photo.end?,
            bytes: photo.bytes,
        });
    };
    let names: Vec<Object> = entries[open + 1..close]
        .split(|byte| *byte == b'/' || byte.is_ascii_whitespace())
        .filter(|name| !name.is_empty())
        .map(|name| Object::Name(name.to_vec()))
        .collect();
    // Only text has an end that can be found.
    let end = match names.first()?.as_name().ok()? {
        b"A85" | b"ASCII85Decode" => find(data, b"~>")? + 2,
        b"AHx" | b"ASCIIHexDecode" => find(data, b">")? + 1,
        _ => return None,
    };
    // Parameters would belong to filters that are gone afterwards.
    if find(entries, b"/DP").is_some() || find(entries, b"/DecodeP").is_some() {
        return None;
    }
    let mut dict = Dictionary::new();
    dict.set("Filter", names);
    let chain = Chain::of(document, &dict)?;
    let packed = Stream::new(dict, data[..end].to_vec());
    let photo = without_traces(&chain.unpacked(&packed, chain.outer(), MOST_CONTENT)?)?;
    Some(Photo {
        entries: [&entries[..open], b"/DCT", &entries[close + 1..]].concat(),
        traces: photo.traces(),
        bytes: photo.bytes,
        end,
    })
}

/// Whether a page or form holds an image between its drawing commands.
pub(super) fn has_image_inside(document: &Document, stream: &Stream) -> bool {
    let chain = Chain::of(document, &stream.dict);
    let content = chain
        .filter(|chain| chain.coding() == Coding::Plain && may_draw(&stream.dict))
        .and_then(|chain| chain.unpacked(stream, chain.outer(), MOST_CONTENT));
    content.is_some_and(|content| next_image(&content, 0).is_some())
}

/// What stands between the entries of an image inside a page and its data.
const AFTER_ENTRIES: usize = b" ID ".len();

/// The entries of the next image inside a page, and where its data starts.
fn next_image(content: &[u8], from: usize) -> Option<(&[u8], usize)> {
    let is_space = |byte: Option<&u8>| byte.is_none_or(u8::is_ascii_whitespace);
    let mut position = from;
    loop {
        let begin = position + find(content.get(position..)?, b"BI")?;
        position = begin + 2;
        let is_word = begin == 0 || is_space(content.get(begin - 1));
        let follows = content.get(position);
        if !is_word || !(is_space(follows) || follows == Some(&b'/')) {
            continue;
        }
        let end = content.len().min(position + LONGEST_ENTRIES);
        let entries = &content[position..end];
        let data = entries.windows(AFTER_ENTRIES).position(|part| {
            is_space(part.first()) && &part[1..3] == b"ID" && is_space(part.last())
        });
        if let Some(data) = data {
            return Some((&entries[..data], position + data + AFTER_ENTRIES));
        }
    }
}

fn find(content: &[u8], part: &[u8]) -> Option<usize> {
    content
        .windows(part.len())
        .position(|window| window == part)
}

/// A JPEG 2000 image without the boxes and comments that tell about it.
fn without_boxes(image: &[u8]) -> Option<(Traces, Vec<u8>)> {
    const EXIF: &[u8] = b"JpgTiffExif->JP2";
    const XMP: &[u8] = b"\xbe\x7a\xcf\xcb\x97\xa9\x42\xe8\x9c\x71\x99\x94\x91\xe3\xaf\xac";
    let mut traces = Traces::default();
    if image.starts_with(b"\xff\x4f\xff\x51") {
        let result = without_comments(image, &mut traces)?;
        return Some((traces, result));
    }
    let mut result = Vec::new();
    let mut rest = image;
    while !rest.is_empty() {
        let short = u32::from_be_bytes(*rest.first_chunk()?);
        let kind = rest.get(4..8)?;
        let (header, length) = match short {
            0 => (8, rest.len()),
            1 => {
                let long = u64::from_be_bytes(*rest.get(8..)?.first_chunk()?);
                (16, usize::try_from(long).ok()?)
            }
            _ => (8, short as usize),
        };
        let content = rest.get(header..length)?;
        match kind {
            b"uuid" if content.starts_with(EXIF) => {
                let block = &content[EXIF.len()..];
                // Some writers put the name of the block before it.
                let block = block.strip_prefix(b"Exif\0\0").unwrap_or(block);
                traces.extend(Traces::in_exif(block));
                traces.add(Trace::Other);
            }
            b"uuid" if content.starts_with(XMP) => traces.extend(Traces::in_xmp(content)),
            b"xml " | b"uuid" | b"uinf" => traces.add(Trace::Other),
            // Its parts are found by their place in the file.
            b"ftbl" => return None,
            b"jp2c" => {
                let pixels = without_comments(content, &mut traces)?;
                result.extend(u32::try_from(pixels.len() + 8).ok()?.to_be_bytes());
                result.extend(kind);
                result.extend(pixels);
            }
            _ => result.extend(&rest[..length]),
        }
        rest = &rest[length..];
    }
    Some((traces, result))
}

/// The coded pixels without the comments before them.
fn without_comments(pixels: &[u8], traces: &mut Traces) -> Option<Vec<u8>> {
    const COMMENT: [u8; 2] = [0xff, 0x64];
    const FIRST_TILE: [u8; 2] = [0xff, 0x90];
    let (start, mut rest) = pixels.split_at_checked(2)?;
    let mut result = start.to_vec();
    while !rest.starts_with(&FIRST_TILE) {
        let length = 2 + usize::from(u16::from_be_bytes(*rest.get(2..)?.first_chunk()?));
        let segment = rest.get(..length)?;
        if segment.starts_with(&COMMENT) {
            traces.add(Trace::Text);
        } else {
            result.extend(segment);
        }
        rest = &rest[length..];
    }
    result.extend(rest);
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_photos_inside_a_page() {
        let content = b"BIG q BI /W 9 /F /DCT ID \xff\xd8 EI Q";
        let (entries, start) = next_image(content, 0).unwrap();
        assert_eq!(entries, b" /W 9 /F /DCT");
        assert_eq!(&content[start..start + 2], b"\xff\xd8");
        for other in [&b"BI"[..], b"", b"(BI /DCT)", b"BI /DCT"] {
            assert_eq!(next_image(other, 0), None);
        }
    }

    #[test]
    fn cleans_a_jpeg_2000_image() {
        let comment = [0xff, 0x64, 0, 6, 0, 1, b'm', b'e'];
        let tiles = [0xff, 0x90, 1, 2, 3];
        let pixels = [&[0xff, 0x4f][..], &[0xff, 0x51, 0, 3, 9], &comment, &tiles].concat();
        let clean = [&[0xff, 0x4f][..], &[0xff, 0x51, 0, 3, 9], &tiles].concat();
        let as_box = |kind: &[u8], content: &[u8]| {
            let length = u32::try_from(content.len() + 8).unwrap();
            [&length.to_be_bytes()[..], kind, content].concat()
        };
        let telling = [
            as_box(b"jP  ", b"\r\n\x87\n"),
            as_box(b"uuid", b"JpgTiffExif->JP2II*\0\x08\0\0\0\0\0"),
            as_box(b"jp2c", &pixels),
            as_box(b"xml ", b"<me/>"),
        ];
        let expected = [as_box(b"jP  ", b"\r\n\x87\n"), as_box(b"jp2c", &clean)];
        let (traces, result) = without_boxes(&telling.concat()).unwrap();
        assert_eq!(result, expected.concat());
        assert_eq!(traces.names(), ["descriptions", "other metadata"]);
        assert!(without_boxes(&expected.concat()).unwrap().0.is_empty());
        let telling = telling.concat();
        for end in 1..telling.len() {
            let _ = without_boxes(&telling[..end]);
        }
    }
}
