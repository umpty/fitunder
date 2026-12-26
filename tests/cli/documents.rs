//! Documents made by the tests, read back with a library of another origin than
//! the pictures in them.

use lopdf::{Dictionary, Document, Object, Stream, dictionary};

use crate::Place;
use crate::images::{exif, jpeg, photo};

const TEXT: &[u8] = b"BT /F1 24 Tf 72 700 Td (All of this text has to stay) Tj ET q 360 0 0 240 72 300 cm /Photo Do Q";

/// Pages with text and a photo each, and with everything that tells who made them.
pub(crate) fn document(pages: u32) -> Document {
    let mut document = Document::with_version("1.5");
    let tree = document.new_object_id();
    let font = document.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let mut kids = Vec::new();
    for page in 0..pages {
        let photo = jpeg(&photo(720 + page, 480), 95, Some(exif()));
        let photo = document.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "Width" => 720 + page, "Height" => 480,
                "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8, "Filter" => "DCTDecode",
            },
            photo,
        ));
        let content = document.add_object(Stream::new(dictionary! {}, TEXT.to_vec()));
        let page = document.add_object(dictionary! {
            "Type" => "Page", "Parent" => tree, "Contents" => content,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => dictionary! {
                "Font" => dictionary! { "F1" => font },
                "XObject" => dictionary! { "Photo" => photo },
            },
        });
        kids.push(page.into());
    }
    let count = i64::from(pages);
    document.objects.insert(
        tree,
        dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => count }.into(),
    );
    let metadata = document.add_object(Stream::new(dictionary! {}, b"<x:xmpmeta/>".to_vec()));
    let catalog = document.add_object(dictionary! {
        "Type" => "Catalog", "Pages" => tree, "Metadata" => metadata, "Lang" => Object::string_literal("en"),
    });
    let information = document.add_object(dictionary! {
        "Author" => Object::string_literal("Somebody"),
        "CreationDate" => Object::string_literal("D:20260102"),
    });
    document.trailer.set("Root", catalog);
    document.trailer.set("Info", information);
    document
}

pub(crate) fn saved(document: &mut Document) -> Vec<u8> {
    let mut bytes = Vec::new();
    document.save_to(&mut bytes).unwrap();
    bytes
}

pub(crate) fn contains(bytes: &[u8], part: &[u8]) -> bool {
    bytes.windows(part.len()).any(|window| window == part)
}

#[test]
fn a_document_keeps_its_text_and_shrinks_its_images() {
    let place = Place::new();
    let original = saved(&mut document(3));
    place.write("report.pdf", &original);
    let mut fitted = 0;
    for limit in [12, 20, 35, 60, 110, 200, 400] {
        let run = place
            .run(&[&format!("{limit}KB"), "report.pdf"])
            .succeeded();
        let result = place.read(&format!("report-under-{limit}KB.pdf"));
        assert!(
            result.len() < limit * 1000 && result.len() > limit * 800,
            "{limit} {}",
            result.len()
        );
        let document = Document::load_mem(&result).unwrap();
        let pages: Vec<_> = document.page_iter().collect();
        assert_eq!(pages.len(), 3);
        for page in pages {
            assert_eq!(document.get_page_content(page).trim_ascii(), TEXT);
            let images = document.get_page_images(page).unwrap();
            let picture = image::load_from_memory(images[0].content).unwrap();
            assert_eq!(i64::from(picture.width()), images[0].width);
        }
        let removed = "removed   location, date, device, author and other metadata";
        assert!(run.out.contains(removed), "{}", run.out);
        for secret in [&b"Somebody"[..], b"xmpmeta", b"II*\0"] {
            assert!(!contains(&result, secret));
        }
        fitted += 1;
    }
    assert_eq!(fitted, 7);
    assert_eq!(place.read("report.pdf"), original);
    place
        .run(&["1KB", "report.pdf"])
        .failed_with("report.pdf cannot fit: the smallest version that is still of use takes ");
}

#[test]
fn a_document_that_fits_only_loses_its_metadata() {
    let place = Place::new();
    place.write("a.pdf", saved(&mut document(1)));
    let run = place.run(&["9MB", "a.pdf"]).succeeded();
    assert!(
        run.out.contains("1 page, content unchanged\n  removed "),
        "{}",
        run.out
    );
    let result = place.read("a-under-9MB.pdf");
    assert!(!contains(&result, b"Somebody") && !contains(&result, b"II*\0"));
    place
        .run(&["9MB", "--keep-metadata", "a.pdf", "-o", "kept.pdf"])
        .succeeded();
    let kept = Document::load_mem(&place.read("kept.pdf")).unwrap();
    assert!(kept.trailer.has(b"Info"));
}

#[test]
fn a_signature_is_never_broken() {
    let place = Place::new();
    let mut document = document(1);
    document.add_object(dictionary! {
        "Type" => "Sig", "Contents" => Object::string_literal("signature"),
        "ByteRange" => vec![0.into(), 1.into(), 2.into(), 3.into()],
    });
    let original = saved(&mut document);
    place.write("a.pdf", &original);
    place
        .run(&["30KB", "a.pdf"])
        .failed_with("a.pdf is a signed PDF, and any change would break that");
    let run = place.run(&["9MB", "a.pdf"]).succeeded();
    assert!(
        run.out
            .contains("unchanged with its metadata, because it is signed"),
        "{}",
        run.out
    );
    assert_eq!(place.read("a-under-9MB.pdf"), original);
}

#[test]
fn hostile_documents_end_with_a_message() {
    let place = Place::new();
    let whole = saved(&mut document(1));
    place.write("half.pdf", &whole[..whole.len() / 3]);
    place.write("empty.pdf", "%PDF-1.7\n");
    // A form that draws itself, and an image that claims to be huge.
    let mut strange = document(1);
    let form = strange.new_object_id();
    let photo = strange.objects.iter().find(|(_, object)| {
        object
            .as_stream()
            .is_ok_and(|stream| stream.dict.has(b"Subtype"))
    });
    let photo = *photo.unwrap().0;
    let mut stream = Stream::new(
        dictionary! {
            "Subtype" => "Form",
            "Resources" => dictionary! { "XObject" => dictionary! { "Photo" => form } },
        },
        TEXT.to_vec(),
    );
    std::mem::swap(
        &mut stream,
        strange
            .get_object_mut(photo)
            .unwrap()
            .as_stream_mut()
            .unwrap(),
    );
    stream.dict.set("Width", 65_000);
    stream.dict.set("Height", 65_000);
    strange.objects.insert(form, stream.into());
    place.write("strange.pdf", saved(&mut strange));
    for name in ["half.pdf", "empty.pdf", "strange.pdf"] {
        let run = place.run(&["5KB", name]);
        assert_eq!((run.code, run.out.as_str()), (1, ""), "{name}");
        assert!(
            run.err.starts_with(&format!("fitunder: {name} ")),
            "{}",
            run.err
        );
    }
}

#[test]
fn a_signature_inside_its_field_is_seen() {
    let place = Place::new();
    let inline = || dictionary! { "Type" => "Sig", "Contents" => Object::string_literal("x") };
    for (is_signed, value) in [
        (true, Object::from(inline())),
        (true, Object::string_literal("signed somehow")),
        (false, Object::Null),
    ] {
        let mut document = document(1);
        let field = dictionary! {
            "FT" => "Sig", "T" => Object::string_literal("Signature"), "V" => value,
        };
        let catalog = document
            .trailer
            .get(b"Root")
            .unwrap()
            .as_reference()
            .unwrap();
        let catalog = document.get_dictionary_mut(catalog).unwrap();
        catalog.set("AcroForm", dictionary! { "Fields" => vec![field.into()] });
        let original = saved(&mut document);
        place.write("a.pdf", &original);
        let run = place.run(&["30KB", "a.pdf", "-o", "b.pdf", "--overwrite"]);
        if is_signed {
            run.failed_with("a.pdf is a signed PDF, and any change would break that");
            place
                .run(&["9MB", "a.pdf", "-o", "b.pdf", "--overwrite"])
                .succeeded();
            assert_eq!(place.read("b.pdf"), original);
        } else {
            run.succeeded();
        }
    }
}

/// A document whose page shows one image with these entries and this content.
fn scan(entries: &Dictionary, content: Vec<u8>) -> Vec<u8> {
    let mut document = document(1);
    for object in document.objects.values_mut() {
        if let Ok(stream) = object.as_stream_mut()
            && stream.dict.has(b"Subtype")
        {
            stream.dict = entries.clone();
            stream.dict.set("Subtype", "Image");
            stream.set_content(content.clone());
        }
    }
    saved(&mut document)
}

#[test]
fn a_scan_behind_two_filters_is_made_smaller() {
    let place = Place::new();
    let pixels = photo(400, 300).into_raw();
    let digits: String = pixels.iter().map(|byte| format!("{byte:02x}")).collect();
    let entries = dictionary! {
        "Width" => 400, "Height" => 300, "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8,
        "Filter" => vec![Object::Name(b"ASCIIHexDecode".to_vec())],
    };
    place.write("a.pdf", scan(&entries, (digits + ">").into_bytes()));
    let run = place.run(&["20KB", "a.pdf"]).succeeded();
    assert!(run.out.contains("SSIM 0."), "{}", run.out);
    let result = Document::load_mem(&place.read("a-under-20KB.pdf")).unwrap();
    let page = result.page_iter().next().unwrap();
    let images = result.get_page_images(page).unwrap();
    assert!(image::load_from_memory(images[0].content).is_ok());

    let run = place.run(&["900KB", "a.pdf"]).succeeded();
    assert!(run.out.contains("content unchanged"), "{}", run.out);
}

#[test]
fn says_which_images_stand_in_the_way() {
    let place = Place::new();
    let mut state = 1_u32;
    let noise: Vec<u8> = (0..90_000)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        })
        .collect();
    let entries = dictionary! {
        "Width" => 1000, "Height" => 1000, "ColorSpace" => "DeviceGray", "BitsPerComponent" => 1,
        "Filter" => "CCITTFaxDecode",
    };
    place.write("a.pdf", scan(&entries, noise));
    let run = place
        .run(&["50KB", "a.pdf"])
        .failed_with("a.pdf cannot fit: ");
    let reason = "because it has 1 image in a format that fitunder cannot make smaller";
    assert!(run.err.contains(reason), "{}", run.err);
}

#[test]
fn a_document_for_archives_is_none_afterwards() {
    let place = Place::new();
    let mut document = document(1);
    for object in document.objects.values_mut() {
        if let Ok(stream) = object.as_stream_mut()
            && stream.content == b"<x:xmpmeta/>"
        {
            stream.set_content(b"<x pdfaid:part='2' dc:creator='me'/>".to_vec());
        }
    }
    place.write("a.pdf", saved(&mut document));
    let run = place.run(&["9MB", "a.pdf"]).succeeded();
    assert!(
        run.out.contains("left out  the marker of PDF/A"),
        "{}",
        run.out
    );
}
