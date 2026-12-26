//! Leaves out what the document and the images in it tell about their origin.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId, Stream};

use super::coding::{Chain, Coding, visit, visit_mut};
use super::drawing::{self, Edit, find};
use crate::jpeg::container::without_traces;
use crate::metadata::{Trace, Traces};

/// Content with more than this is not searched for images.
const MOST_CONTENT: usize = 256 << 20;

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
    let pages = clean_pages(document, &mut told);
    let drawn = drawn(document);
    let ids: Vec<ObjectId> = document.objects.keys().copied().collect();
    for id in ids.into_iter().filter(|id| !pages.contains(id)) {
        let Ok(stream) = document.get_object(id).and_then(Object::as_stream) else {
            continue;
        };
        match cleaned(document, stream, drawn.contains(&id)) {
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

fn cleaned(document: &Document, stream: &Stream, is_drawn: bool) -> Cleaned {
    let is_image = matches!(
        stream.dict.get(b"Subtype").and_then(Object::as_name),
        Ok(b"Image")
    );
    let Some(chain) = Chain::of(document, &stream.dict) else {
        return if is_image || is_drawn {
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
        Coding::Plain if !is_image && (is_drawn || may_draw(&stream.dict)) => {
            form(document, stream, &chain, is_drawn)
        }
        // Fax and JBIG2 have no place for metadata. Any other filter is unknown.
        Coding::Other if is_drawn => Cleaned::Unread,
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

/// Cleans the images in the drawing of a form, a pattern or a letter.
fn form(document: &Document, stream: &Stream, chain: &Chain, is_certain: bool) -> Cleaned {
    let Some(content) = chain.unpacked(stream, chain.outer(), MOST_CONTENT) else {
        return if is_certain {
            Cleaned::Unread
        } else {
            Cleaned::Nothing
        };
    };
    let findings = drawing::read(document, &content);
    // Other streams can have these letters by chance.
    let unread = if is_certain || drawing::tells(&content) {
        findings.unread
    } else {
        0
    };
    if findings.edits.is_empty() && unread == 0 {
        return Cleaned::Nothing;
    }
    let mut result = stream.clone();
    if !findings.edits.is_empty() {
        let content = drawing::edited(&content, &findings.edits);
        chain.put_unpacked(&mut result, chain.outer(), content);
    }
    Cleaned::Changed(Box::new(result), findings.traces, unread)
}

/// The streams that are drawn for sure, except those of pages.
fn drawn(document: &Document) -> HashSet<ObjectId> {
    let mut drawn = HashSet::new();
    let mut add = |object: &Object| {
        // The looks of a button are one dictionary deeper.
        visit(object, &mut |dict| {
            drawn.extend(
                dict.iter()
                    .filter_map(|(_, value)| value.as_reference().ok()),
            );
        });
        drawn.extend(object.as_reference().ok());
    };
    for (&id, object) in &document.objects {
        visit(object, &mut |dict| {
            for key in [&b"CharProcs"[..], b"AP"] {
                if let Ok(value) = dict.get(key) {
                    add(value);
                    if let Ok((_, value)) = document.dereference(value) {
                        add(value);
                    }
                }
            }
        });
        let is_form = object.as_stream().is_ok_and(|stream| {
            let kind = stream.dict.get_deref(b"Subtype", document);
            stream.dict.has(b"PatternType")
                || kind
                    .and_then(Object::as_name)
                    .is_ok_and(|kind| kind == b"Form")
        });
        if is_form {
            add(&Object::Reference(id));
        }
    }
    drawn
}

/// Cleans the images in the drawings of all pages, and returns the streams that
/// were looked at. A page may be cut into several streams at any place.
fn clean_pages(document: &mut Document, told: &mut Told) -> HashSet<ObjectId> {
    let mut seen = HashSet::new();
    let mut whole: HashMap<Vec<ObjectId>, Option<ObjectId>> = HashMap::new();
    let mut parts: HashMap<ObjectId, Vec<Edit>> = HashMap::new();
    let mut left = MOST_CONTENT * 4;
    let pages: Vec<ObjectId> = document.page_iter().collect();
    for page in pages {
        let ids = contents(document, page);
        if let Some(new) = whole.get(&ids) {
            if let Some(new) = *new {
                set_contents(document, page, new);
            }
            continue;
        }
        whole.insert(ids.clone(), None);
        let Some((content, starts)) = joined(document, &ids, left.min(MOST_CONTENT)) else {
            told.unread_images += 1;
            continue;
        };
        left -= content.len();
        seen.extend(&ids);
        let findings = drawing::read(document, &content);
        told.unread_images += findings.unread;
        told.removed.extend(findings.traces);
        if findings.edits.is_empty() {
            continue;
        }
        let mut own: HashMap<ObjectId, Vec<Edit>> = HashMap::new();
        let is_apart = findings.edits.iter().all(|edit| {
            let index = starts.partition_point(|&start| start <= edit.range.start) - 1;
            let start = starts[index];
            let end = starts.get(index + 1).map_or(content.len(), |next| next - 1);
            own.entry(ids[index]).or_default().push(Edit {
                range: edit.range.start - start..edit.range.end - start,
                bytes: edit.bytes.clone(),
            });
            edit.range.end <= end
        });
        // A stream can be part of several pages, and has to fit into all.
        let is_alike = |(id, edits): (&ObjectId, &Vec<Edit>)| {
            ids.iter().filter(|other| *other == id).count() == 1
                && parts.get(id).is_none_or(|other| other == edits)
        };
        if is_apart && own.iter().all(is_alike) {
            parts.extend(own);
        } else {
            let content = drawing::edited(&content, &findings.edits);
            let new = document.add_object(Stream::new(Dictionary::new(), content));
            set_contents(document, page, new);
            whole.insert(ids, Some(new));
            seen.insert(new);
        }
    }
    for (id, edits) in parts {
        let Ok(stream) = document.get_object(id).and_then(Object::as_stream) else {
            continue;
        };
        let mut new = stream.clone();
        if let Some(chain) = Chain::of(document, &stream.dict)
            && let Some(content) = chain.unpacked(stream, chain.outer(), MOST_CONTENT)
        {
            chain.put_unpacked(&mut new, chain.outer(), drawing::edited(&content, &edits));
            document.objects.insert(id, new.into());
        }
    }
    seen
}

fn set_contents(document: &mut Document, page: ObjectId, stream: ObjectId) {
    if let Ok(page) = document.get_dictionary_mut(page) {
        page.set("Contents", stream);
    }
}

/// The streams with the drawing of a page.
fn contents(document: &Document, page: ObjectId) -> Vec<ObjectId> {
    let page = document.get_dictionary(page).ok();
    let Some(contents) = page.and_then(|page| page.get(b"Contents").ok()) else {
        return Vec::new();
    };
    let last_id = |object: &Object| -> Option<ObjectId> {
        let first = object.as_reference().ok()?;
        Some(document.dereference(object).ok()?.0.unwrap_or(first))
    };
    match document.dereference(contents) {
        Ok((_, Object::Array(parts))) => parts.iter().filter_map(last_id).collect(),
        Ok((id, Object::Stream(_))) => id.into_iter().collect(),
        _ => Vec::new(),
    }
}

/// All content of a page, with where each stream starts in it. A line break
/// stands between them.
fn joined(document: &Document, ids: &[ObjectId], most: usize) -> Option<(Vec<u8>, Vec<usize>)> {
    let (mut content, mut starts) = (Vec::new(), Vec::new());
    for &id in ids {
        if !starts.is_empty() {
            content.push(b'\n');
        }
        starts.push(content.len());
        let Ok(stream) = document.get_object(id).and_then(Object::as_stream) else {
            continue;
        };
        let chain = Chain::of(document, &stream.dict)?;
        if chain.coding() != Coding::Plain {
            return None;
        }
        let room = most.checked_sub(content.len())?;
        content.extend(chain.unpacked(stream, chain.outer(), room)?);
    }
    Some((content, starts))
}

/// Whether a page or form holds an image between its drawing commands.
pub(super) fn has_image_inside(document: &Document, stream: &Stream) -> bool {
    let chain = Chain::of(document, &stream.dict);
    let content = chain
        .filter(|chain| chain.coding() == Coding::Plain && may_draw(&stream.dict))
        .and_then(|chain| chain.unpacked(stream, chain.outer(), MOST_CONTENT));
    content.is_some_and(|content| drawing::read(document, &content).has_images)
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
