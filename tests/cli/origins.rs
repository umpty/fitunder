//! Every way in which a PDF can hold a photo that tells about its origin.

use lopdf::{Document, Object, Stream, dictionary};

use crate::Place;
use crate::documents::{contains, document, saved};
use crate::images::{jpeg, photo};

const SECRETS: [&[u8]; 3] = [b"SecretCam", b"SecretMe", b"SecretPlace"];

/// A camera, an artist, a place and a packet that names them again.
pub(crate) fn block() -> Vec<u8> {
    let texts = b"SecretCam\0SecretMe\0";
    let first: u32 = 8 + 2 + 3 * 12 + 4;
    let mut block = b"II*\0\x08\0\0\0\x03\0".to_vec();
    for (tag, kind, count, value) in [
        (0x010f_u16, 2_u16, 10_u32, first),
        (0x013b, 2, 9, first + 10),
        (0x8825, 4, 1, 0),
    ] {
        block.extend(tag.to_le_bytes());
        block.extend(kind.to_le_bytes());
        block.extend(count.to_le_bytes());
        block.extend(value.to_le_bytes());
    }
    block.extend([0; 4]);
    block.extend(texts);
    block
}

pub(crate) fn telling() -> Vec<u8> {
    let mut file = jpeg(&photo(200, 120), 90, Some(block()));
    let packet = b"http://ns.adobe.com/xap/1.0/\0<x photoshop:City='SecretPlace'/>";
    let length = u16::try_from(packet.len() + 2).unwrap().to_be_bytes();
    let segment = [&[0xff, 0xe1][..], &length, packet].concat();
    file.splice(2..2, segment);
    file
}

/// Packs without making anything smaller, as the format allows.
fn deflate(content: &[u8]) -> Vec<u8> {
    let mut packed = vec![0x78, 1];
    let mut blocks = content.chunks(65_535).peekable();
    while let Some(block) = blocks.next() {
        packed.push(u8::from(blocks.peek().is_none()));
        let length = u16::try_from(block.len()).unwrap();
        packed.extend(length.to_le_bytes());
        packed.extend((!length).to_le_bytes());
        packed.extend(block);
    }
    let (low, high) = content.iter().fold((1_u32, 0_u32), |(low, high), &byte| {
        let low = (low + u32::from(byte)) % 65_521;
        (low, (high + low) % 65_521)
    });
    packed.extend((high << 16 | low).to_be_bytes());
    packed
}

pub(crate) fn hexadecimal(content: &[u8]) -> Vec<u8> {
    let digit = |value: u8| b"0123456789ABCDEF"[usize::from(value)];
    let mut text: Vec<u8> = content
        .iter()
        .flat_map(|byte| [digit(byte >> 4), digit(byte & 15)])
        .collect();
    text.push(b'>');
    text
}

fn base_85(content: &[u8]) -> Vec<u8> {
    let mut text = Vec::new();
    for group in content.chunks(4) {
        let mut bytes = [0; 4];
        bytes[..group.len()].copy_from_slice(group);
        let value = u32::from_be_bytes(bytes);
        let digits = [4, 3, 2, 1, 0].map(|power| (value / 85_u32.pow(power) % 85) as u8 + b'!');
        text.extend(&digits[..=group.len()]);
    }
    text.extend(b"~>");
    text
}

fn runs(content: &[u8]) -> Vec<u8> {
    let mut packed = Vec::new();
    for run in content.chunks(128) {
        packed.push(run.len() as u8 - 1);
        packed.extend(run);
    }
    packed.push(128);
    packed
}

fn names(names: &[&str]) -> Object {
    let names = names
        .iter()
        .map(|name| Object::Name(name.as_bytes().to_vec()));
    Object::Array(names.collect())
}

/// A photo as a stream with these filters.
fn stream(filter: impl Into<Object>, content: Vec<u8>) -> Stream {
    Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => 200, "Height" => 120,
            "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8, "Filter" => filter,
        },
        content,
    )
}

/// Everything in a document, as it is and unpacked.
fn everything(file: &[u8]) -> Vec<u8> {
    let document = Document::load_mem(file).unwrap();
    let mut all = file.to_vec();
    for object in document.objects.values() {
        if let Ok(stream) = object.as_stream() {
            all.extend(&stream.content);
            all.extend(
                stream
                    .decompressed_content_with_limit(1 << 24)
                    .unwrap_or_default(),
            );
        }
    }
    all
}

/// Puts a stream where the page draws it, and returns the file.
fn with(stream: Stream) -> Vec<u8> {
    let mut document = document(1);
    let photo = document
        .objects
        .iter()
        .find(|(_, object)| {
            let stream = object.as_stream();
            stream.is_ok_and(|stream| stream.dict.has(b"Subtype"))
        })
        .map(|(&id, _)| id);
    document.objects.insert(photo.unwrap(), stream.into());
    saved(&mut document)
}

#[test]
fn a_photo_tells_nothing_behind_any_filters() {
    let place = Place::new();
    let photo = telling();
    let ways = [
        ("plain", stream("DCTDecode", photo.clone())),
        ("short", stream("DCT", photo.clone())),
        ("list", stream(names(&["DCTDecode"]), photo.clone())),
        (
            "flate",
            stream(names(&["FlateDecode", "DCTDecode"]), deflate(&photo)),
        ),
        (
            "base85",
            stream(names(&["ASCII85Decode", "DCTDecode"]), base_85(&photo)),
        ),
        (
            "hex",
            stream(names(&["ASCIIHexDecode", "DCTDecode"]), hexadecimal(&photo)),
        ),
        (
            "runs",
            stream(names(&["RunLengthDecode", "DCTDecode"]), runs(&photo)),
        ),
        (
            "three",
            stream(
                names(&["ASCII85Decode", "FlateDecode", "DCTDecode"]),
                base_85(&deflate(&photo)),
            ),
        ),
    ];
    for (name, stream) in ways {
        let file = with(stream);
        place.write("a.pdf", &file);
        let run = place
            .run(&["9MB", "a.pdf", "-o", "b.pdf", "--overwrite"])
            .succeeded();
        let all = everything(&place.read("b.pdf"));
        for secret in SECRETS {
            assert!(!contains(&all, secret), "{name}");
        }
        assert!(
            run.out.contains("removed   location, date, device, author"),
            "{}",
            run.out
        );
        assert!(!run.out.contains("kept "), "{}", run.out);

        let result = Document::load_mem(&place.read("b.pdf")).unwrap();
        let page = result.page_iter().next().unwrap();
        let images = result.get_page_images(page).unwrap();
        let seen = image::load_from_memory(images[0].content).expect(name);
        assert_eq!(seen, image::load_from_memory(&photo).unwrap(), "{name}");
    }
}

#[test]
fn a_filter_may_be_a_reference() {
    let place = Place::new();
    let mut document = document(1);
    let filter = document.add_object(names(&["FlateDecode", "DCTDecode"]));
    let thumbnail = document.add_object(Stream::new(
        dictionary! { "Width" => 200, "Height" => 120, "Filter" => filter },
        deflate(&telling()),
    ));
    let page = document.page_iter().next().unwrap();
    let page = document.get_dictionary_mut(page).unwrap();
    page.set("Thumb", thumbnail);
    place.write("a.pdf", saved(&mut document));
    place.run(&["9MB", "a.pdf"]).succeeded();
    let all = everything(&place.read("a-under-9MB.pdf"));
    assert!(!contains(&all, b"SecretMe"));
}

#[test]
fn a_photo_inside_a_page_tells_nothing() {
    let place = Place::new();
    let photo = telling();
    let drawing = |filter: &[u8], photo: &[u8]| {
        let start = b"q 200 0 0 120 0 0 cm BI /W 200 /H 120 /CS /RGB /BPC 8 /F ";
        let end = b" EI Q BT (After it) Tj ET";
        [&start[..], filter, b" ID ", photo, end].concat()
    };
    let ways = [
        drawing(b"/DCT", &photo),
        drawing(b"[/A85 /DCT]", &base_85(&photo)),
        drawing(b"[ /AHx /DCT ]", &hexadecimal(&photo)),
        drawing(b"[/A85/Fl/DCT]", &base_85(&deflate(&photo))),
    ];
    for (drawing, packed) in ways.iter().flat_map(|way| [(way, false), (way, true)]) {
        let mut document = document(1);
        let page = document.page_iter().next().unwrap();
        let content = if packed {
            Stream::new(dictionary! { "Filter" => "FlateDecode" }, deflate(drawing))
        } else {
            Stream::new(dictionary! {}, drawing.clone())
        };
        let content = document.add_object(content);
        document
            .get_dictionary_mut(page)
            .unwrap()
            .set("Contents", content);
        place.write("a.pdf", saved(&mut document));
        let run = place
            .run(&["9MB", "a.pdf", "-o", "b.pdf", "--overwrite"])
            .succeeded();
        assert!(!run.out.contains("kept "), "{}", run.out);
        let all = everything(&place.read("b.pdf"));
        for secret in SECRETS {
            assert!(!contains(&all, secret), "{packed}");
        }
        assert!(contains(&all, b" EI Q BT (After it) Tj ET"));
        let start = all.windows(8).position(|part| part == b"/DCT ID ");
        let seen = image::load_from_memory(&all[start.unwrap() + 8..]).unwrap();
        assert_eq!(seen, image::load_from_memory(&photo).unwrap());
    }
}

#[test]
fn says_what_still_tells_something() {
    let place = Place::new();
    let mut document = document(1);
    let unknown = stream(names(&["SecretDecode", "DCTDecode"]), telling());
    document.add_object(unknown);
    let hidden = document.objects.keys().next_back().copied().unwrap();
    let page = document.page_iter().next().unwrap();
    let note = document.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Text", "Rect" => vec![0.into(), 0.into(), 9.into(), 9.into()],
        "T" => Object::string_literal("Jane"), "M" => Object::string_literal("D:20260203"),
        "Contents" => Object::string_literal("Look"),
    });
    let page = document.get_dictionary_mut(page).unwrap();
    page.set("Annots", vec![note.into()]);
    page.set("Thumb", hidden);
    let file = document.add_object(Stream::new(dictionary! {}, b"a file".to_vec()));
    let catalog = document
        .trailer
        .get(b"Root")
        .unwrap()
        .as_reference()
        .unwrap();
    let catalog = document.get_dictionary_mut(catalog).unwrap();
    catalog.set(
        "AF",
        vec![dictionary! { "Type" => "Filespec", "EF" => dictionary! { "F" => file } }.into()],
    );
    place.write("a.pdf", saved(&mut document));
    let run = place.run(&["9MB", "a.pdf"]).succeeded();
    let kept = "  kept      the metadata of 1 image that cannot be read, \
                the metadata of 1 attachment and the names in the comments\n";
    assert!(run.out.contains(kept), "{}", run.out);
    assert!(!contains(
        &everything(&place.read("a-under-9MB.pdf")),
        b"20260203"
    ));
}
