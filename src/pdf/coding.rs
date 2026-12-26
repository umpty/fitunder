//! How a stream is packed: a chain of filters, in any of the ways to write it.

use lopdf::{Dictionary, Document, Object, Stream};

/// More than any page or image of a real document takes when it is unpacked.
const MOST_UNPACKED: usize = 1 << 30;

/// What the last filter of a chain leaves to somebody else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Coding {
    /// Nothing: the values are plain after unpacking.
    Plain,
    Jpeg,
    Jpeg2000,
    /// Something that is not decoded here, such as fax and JBIG2.
    Other,
}

/// The filters of a stream with the parameters of each.
#[derive(Debug, Clone)]
pub(super) struct Chain(Vec<(Vec<u8>, Object)>);

impl Chain {
    /// Reads the filters, which may be names, lists or references to them.
    pub(super) fn of(document: &Document, dict: &Dictionary) -> Option<Self> {
        let resolved = |object| Some(document.dereference(object).ok()?.1);
        let filters = match dict.get(b"Filter").ok().map(resolved) {
            None | Some(Some(Object::Null)) => Vec::new(),
            Some(Some(Object::Name(name))) => vec![name.clone()],
            Some(Some(Object::Array(names))) => names
                .iter()
                .map(|name| Some(resolved(name)?.as_name().ok()?.to_vec()))
                .collect::<Option<_>>()?,
            Some(_) => return None,
        };
        let parameters = dict.get(b"DecodeParms").ok().and_then(resolved);
        let of_filter = |index: usize| {
            let object = match parameters {
                Some(Object::Array(list)) => list.get(index).and_then(resolved),
                other => other,
            };
            let Some(Object::Dictionary(dict)) = object else {
                return Object::Null;
            };
            let mut flat = Dictionary::new();
            for (name, value) in dict {
                if let Some(value) = resolved(value) {
                    flat.set(name.clone(), value.clone());
                }
            }
            flat.into()
        };
        let with_parameters = |(index, name)| (name, of_filter(index));
        Some(Self(
            filters
                .into_iter()
                .enumerate()
                .map(with_parameters)
                .collect(),
        ))
    }

    /// Whether the last filter is for one kind of image.
    pub(super) fn coding(&self) -> Coding {
        let is_known = |name: &[u8]| {
            matches!(
                name,
                b"FlateDecode"
                    | b"Fl"
                    | b"LZWDecode"
                    | b"LZW"
                    | b"ASCII85Decode"
                    | b"A85"
                    | b"ASCIIHexDecode"
                    | b"AHx"
                    | b"RunLengthDecode"
                    | b"RL"
                    | b"BrotliDecode"
            )
        };
        let Some(((last, _), outer)) = self.0.split_last() else {
            return Coding::Plain;
        };
        if !outer.iter().all(|(name, _)| is_known(name)) {
            return Coding::Other;
        }
        match &last[..] {
            b"DCTDecode" | b"DCT" => Coding::Jpeg,
            b"JPXDecode" => Coding::Jpeg2000,
            name if is_known(name) => Coding::Plain,
            _ => Coding::Other,
        }
    }

    /// How many filters at the start only turn bytes into text.
    pub(super) fn text_filters(&self) -> usize {
        let is_text = |(name, _): &&(Vec<u8>, Object)| {
            matches!(
                &name[..],
                b"ASCII85Decode" | b"A85" | b"ASCIIHexDecode" | b"AHx"
            )
        };
        self.0.iter().take_while(is_text).count()
    }

    /// The filters that surround an image format, or all of them.
    pub(super) fn outer(&self) -> usize {
        match self.coding() {
            Coding::Plain => self.0.len(),
            Coding::Jpeg | Coding::Jpeg2000 | Coding::Other => self.0.len().saturating_sub(1),
        }
    }

    /// The content after the first `count` filters, if it has at most `most` bytes.
    pub(super) fn unpacked(&self, stream: &Stream, count: usize, most: usize) -> Option<Vec<u8>> {
        let most = most.min(MOST_UNPACKED);
        if count == 0 {
            return (stream.content.len() <= most).then(|| stream.content.clone());
        }
        let mut dict = Dictionary::new();
        self.write(&mut dict, 0..count);
        let mut packed = Stream::new(dict, Vec::new());
        packed.content.clone_from(&stream.content);
        packed.decompressed_content_with_limit(most).ok()
    }

    /// Replaces the content of a stream by what is left after `count` filters.
    pub(super) fn put_unpacked(&self, stream: &mut Stream, count: usize, content: Vec<u8>) {
        stream.dict.remove(b"Filter");
        stream.dict.remove(b"DecodeParms");
        self.write(&mut stream.dict, count..self.0.len());
        stream.set_content(content);
    }

    fn write(&self, dict: &mut Dictionary, range: std::ops::Range<usize>) {
        let filters = &self.0[range];
        if filters.is_empty() {
            return;
        }
        let names = filters.iter().map(|(name, _)| Object::Name(name.clone()));
        let parameters = filters.iter().map(|(_, parameters)| parameters.clone());
        dict.set("Filter", Object::Array(names.collect()));
        dict.set("DecodeParms", Object::Array(parameters.collect()));
    }
}

/// Leaves out the filters that turn bytes into text, which only cost space.
pub(super) fn drop_text_filters(document: &mut Document) {
    let ids: Vec<_> = document.objects.keys().copied().collect();
    for id in ids {
        let Ok(stream) = document.get_object(id).and_then(Object::as_stream) else {
            continue;
        };
        let Some(chain) = Chain::of(document, &stream.dict) else {
            continue;
        };
        let count = chain.text_filters();
        let content = (count > 0).then(|| chain.unpacked(stream, count, MOST_UNPACKED));
        if let Some(Some(content)) = content
            && !content.is_empty()
            && let Ok(stream) = document.get_object_mut(id).and_then(Object::as_stream_mut)
        {
            chain.put_unpacked(stream, count, content);
        }
    }
}

/// Shows every dictionary inside an object, at any depth.
pub(super) fn visit(object: &Object, look: &mut impl FnMut(&Dictionary)) {
    match object {
        Object::Dictionary(dict) => visit_values(dict, look),
        Object::Stream(stream) => visit_values(&stream.dict, look),
        Object::Array(objects) => objects.iter().for_each(|object| visit(object, look)),
        _ => {}
    }
}

fn visit_values(dict: &Dictionary, look: &mut impl FnMut(&Dictionary)) {
    look(dict);
    dict.iter().for_each(|(_, value)| visit(value, look));
}

/// Lets every dictionary inside an object be changed, at any depth.
pub(super) fn visit_mut(object: &mut Object, change: &mut impl FnMut(&mut Dictionary)) {
    let dict = match object {
        Object::Dictionary(dict) => dict,
        Object::Stream(stream) => &mut stream.dict,
        Object::Array(objects) => {
            for object in objects {
                visit_mut(object, change);
            }
            return;
        }
        _ => return,
    };
    change(dict);
    dict.iter_mut()
        .for_each(|(_, value)| visit_mut(value, change));
}
