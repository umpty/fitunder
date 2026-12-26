//! The images inside a document, as far as they can be made smaller safely.

use lopdf::{Dictionary, Document, Object, ObjectId, Stream};

use super::coding::{Chain, Coding};
use super::told::has_image_inside;
use crate::jpeg::{Coefficients, Colour};
use crate::memory;
use crate::picture::{Picture, Pixels, Scaling, plain_jpeg};

const MOST_PIXELS: u64 = 300_000_000;
/// Smaller images are not worth the loss.
const FEWEST_PIXELS: u64 = 32 * 32;

/// An image that may be stored with less quality.
#[derive(Debug, Clone)]
pub(super) struct Slot {
    pub(super) id: ObjectId,
    pub(super) size: (u32, u32),
    /// Bytes in the document now.
    pub(super) bytes: usize,
    /// Pixels per inch where it is shown the largest.
    pub(super) density: f64,
}

impl Slot {
    pub(super) fn pixels(&self) -> f64 {
        f64::from(self.size.0) * f64::from(self.size.1)
    }

    /// The size for at most this many pixels per inch.
    pub(super) fn reduced(&self, density: f64) -> (u32, u32) {
        let factor = (density / self.density).min(1.0);
        let side = |side: u32| ((f64::from(side) * factor).round() as u32).max(1);
        (side(self.size.0), side(self.size.1))
    }
}

enum Space {
    Grey,
    Rgb,
    Palette(Vec<[u8; 3]>),
}

/// Width and height of an image that can be decoded here, or none.
pub(super) fn candidate(document: &Document, stream: &Stream) -> Option<(u32, u32)> {
    let dict = &stream.dict;
    let side = |key: &[u8]| {
        let side = dict.get_deref(key, document).ok()?.as_i64().ok()?;
        u32::try_from(side)
            .ok()
            .filter(|&side| side > 0 && side <= 65_535)
    };
    let (width, height) = (side(b"Width")?, side(b"Height")?);
    let pixels = u64::from(width) * u64::from(height);
    let is_image = matches!(dict.get(b"Subtype").and_then(Object::as_name), Ok(b"Image"));
    let is_mask = dict
        .get(b"ImageMask")
        .and_then(Object::as_bool)
        .unwrap_or(false);
    let depth = dict
        .get_deref(b"BitsPerComponent", document)
        .and_then(Object::as_i64);
    // A colour that stands for nothing, unusual ranges and colours that are
    // mixed with a background would not survive a change of values.
    let is_delicate = matches!(dict.get(b"Mask"), Ok(Object::Array(_)))
        || dict.has(b"Decode")
        || dict.has(b"Matte")
        || dict.has(b"Alternates");
    let is_known = match Chain::of(document, dict)?.coding() {
        Coding::Jpeg => true,
        Coding::Plain => depth.is_ok_and(|depth| depth == 8),
        Coding::Jpeg2000 | Coding::Other => false,
    };
    let is_candidate = is_image
        && !is_mask
        && !is_delicate
        && is_known
        && (FEWEST_PIXELS..MOST_PIXELS).contains(&pixels)
        && space(document, dict).is_some()
        && memory::check(width.into(), height.into(), false).is_ok();
    is_candidate.then_some((width, height))
}

/// Whether this is an image that takes space and cannot be made smaller here.
pub(super) fn is_stuck(document: &Document, stream: &Stream) -> bool {
    let is_image = matches!(
        stream.dict.get(b"Subtype").and_then(Object::as_name),
        Ok(b"Image")
    );
    if is_image {
        candidate(document, stream).is_none()
    } else {
        has_image_inside(document, stream)
    }
}

fn space(document: &Document, dict: &Dictionary) -> Option<Space> {
    space_of(
        document,
        dict.get_deref(b"ColorSpace", document).ok()?,
        true,
    )
}

fn space_of(document: &Document, object: &Object, may_be_palette: bool) -> Option<Space> {
    let resolved = |object| Some(document.dereference(object).ok()?.1);
    if let Ok(name) = object.as_name() {
        return match name {
            b"DeviceGray" => Some(Space::Grey),
            b"DeviceRGB" => Some(Space::Rgb),
            _ => None,
        };
    }
    let parts = object.as_array().ok()?;
    match resolved(parts.first()?)?.as_name().ok()? {
        b"CalGray" => Some(Space::Grey),
        b"CalRGB" => Some(Space::Rgb),
        b"ICCBased" => {
            let profile = resolved(parts.get(1)?)?.as_stream().ok()?;
            match profile.dict.get_deref(b"N", document).ok()?.as_i64().ok()? {
                1 => Some(Space::Grey),
                3 => Some(Space::Rgb),
                _ => None,
            }
        }
        b"Indexed" if may_be_palette => {
            let base = space_of(document, resolved(parts.get(1)?)?, false)?;
            let table = match resolved(parts.get(3)?)? {
                Object::String(bytes, _) => bytes.clone(),
                Object::Stream(stream) => stream.get_plain_content_with_limit(1 << 16).ok()?,
                _ => return None,
            };
            Some(Space::Palette(match base {
                Space::Grey => table.iter().map(|&value| [value; 3]).collect(),
                Space::Rgb => table.as_chunks::<3>().0.to_vec(),
                Space::Palette(_) => return None,
            }))
        }
        _ => None,
    }
}

/// The pixels of an image with the size that the document says.
pub(super) fn decoded(document: &Document, stream: &Stream) -> Option<Picture> {
    let (width, height) = candidate(document, stream)?;
    let space = space(document, &stream.dict)?;
    let count = width as usize * height as usize;
    let chain = Chain::of(document, &stream.dict)?;
    let pixels = if chain.coding() == Coding::Jpeg {
        let file = chain.unpacked(stream, chain.outer(), usize::MAX)?;
        let picture = plain_jpeg(&file).ok()?;
        if (picture.width, picture.height) != (width, height) {
            return None;
        }
        match (&picture.pixels, &space) {
            (Pixels::Grey(_), Space::Grey) | (Pixels::Rgb(_), Space::Rgb) => picture.pixels,
            _ => return None,
        }
    } else {
        // Predictors add a byte per row, and some writers add a line break.
        let most = count * 3 + height as usize + 1024;
        let mut values = chain.unpacked(stream, chain.outer(), most)?;
        let depth = if matches!(space, Space::Rgb) { 3 } else { 1 };
        if values.len() < count * depth {
            return None;
        }
        values.truncate(count * depth);
        match space {
            Space::Grey => Pixels::Grey(values),
            Space::Rgb => Pixels::Rgb(values),
            Space::Palette(table) => Pixels::Rgb(
                values
                    .iter()
                    .flat_map(|&index| table.get(usize::from(index)).copied().unwrap_or_default())
                    .collect(),
            ),
        }
    };
    Some(Picture {
        width,
        height,
        pixels,
        profile: None,
    })
}

/// Writes an image anew with steps of `scale`.
pub(super) fn encoded(picture: &Picture, size: (u32, u32), scale: f32) -> Option<Vec<u8>> {
    let picture = picture.resized(size, Scaling::Reduce);
    let layout = picture.pixels.layout()?;
    // The images of a document are encoded side by side, each in one thread.
    let coefficients = Coefficients::new(picture.pixels.values(), size, layout, Colour::Halved, 1);
    Some(coefficients.encode(scale, &[]))
}

/// Puts the new bytes in the place of the old ones.
pub(super) fn replace(document: &mut Document, id: ObjectId, bytes: Vec<u8>, size: (u32, u32)) {
    let base = document.get_object(id).ok().and_then(|object| {
        let stream = object.as_stream().ok()?;
        let space = stream.dict.get_deref(b"ColorSpace", document).ok()?;
        let parts = space.as_array().ok()?;
        let kind = document
            .dereference(parts.first()?)
            .ok()?
            .1
            .as_name()
            .ok()?;
        (kind == b"Indexed")
            .then(|| parts.get(1).cloned())
            .flatten()
    });
    let Ok(stream) = document.get_object_mut(id).and_then(Object::as_stream_mut) else {
        return;
    };
    if let Some(base) = base {
        stream.dict.set("ColorSpace", base);
    }
    stream.dict.set("Width", i64::from(size.0));
    stream.dict.set("Height", i64::from(size.1));
    stream.dict.set("BitsPerComponent", 8);
    stream
        .dict
        .set("Filter", Object::Name(b"DCTDecode".to_vec()));
    stream.dict.remove(b"DecodeParms");
    stream.set_content(bytes);
}
