//! What a file tells beside its content: where, when, with what and by whom.

use std::collections::BTreeSet;

/// Whether the result keeps what the original tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Metadata {
    Remove,
    Keep,
}

/// A kind of information, in the order in which it is named.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Trace {
    Location,
    Date,
    Device,
    Author,
    Text,
    Other,
}

/// The kinds of information that were found in a file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Traces(BTreeSet<Trace>);

impl Traces {
    pub(crate) fn add(&mut self, trace: Trace) {
        self.0.insert(trace);
    }

    pub(crate) fn extend(&mut self, other: Self) {
        self.0.extend(other.0);
    }

    /// The names for people and programs.
    pub(crate) fn names(&self) -> Vec<String> {
        let name = |trace: &Trace| match trace {
            Trace::Location => "location",
            Trace::Date => "date",
            Trace::Device => "device",
            Trace::Author => "author",
            Trace::Text => "descriptions",
            Trace::Other => "other metadata",
        };
        self.0.iter().map(|trace| name(trace).to_owned()).collect()
    }

    /// Sorts a named tag of a video, sound or document into its kind.
    pub(crate) fn add_named(&mut self, name: &str) {
        const KINDS: [(Trace, &[&str]); 5] = [
            (Trace::Location, &["location", "gps", "coordinate"]),
            (Trace::Date, &["date", "time", "year"]),
            (
                Trace::Device,
                &[
                    "make",
                    "model",
                    "device",
                    "software",
                    "encoder",
                    "creator",
                    "producer",
                    "encoded_by",
                    "handler",
                    "lens",
                    "camera",
                    "android",
                    "tool",
                ],
            ),
            (
                Trace::Author,
                &[
                    "author",
                    "artist",
                    "copyright",
                    "publisher",
                    "composer",
                    "owner",
                    "performer",
                ],
            ),
            (
                Trace::Text,
                &[
                    "title",
                    "comment",
                    "description",
                    "subject",
                    "keywords",
                    "album",
                    "synopsis",
                    "lyrics",
                    "genre",
                ],
            ),
        ];
        let name = name.to_ascii_lowercase();
        // Its name has a time in it, and what follows may have none.
        let name = name.trim_start_matches("com.apple.quicktime.");
        let kind = KINDS
            .iter()
            .find(|(_, words)| words.iter().any(|word| name.contains(word)));
        self.add(kind.map_or(Trace::Other, |&(trace, _)| trace));
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Looks for the usual names in an XMP packet, which is XML.
    pub(crate) fn in_xmp(packet: &[u8]) -> Self {
        const NAMES: [(Trace, &[&str]); 5] = [
            (
                Trace::Location,
                &[
                    "GPSLatitude",
                    "GPSLongitude",
                    "Iptc4xmpCore:Location",
                    "photoshop:City",
                    "photoshop:Country",
                ],
            ),
            (
                Trace::Date,
                &[
                    "CreateDate",
                    "ModifyDate",
                    "DateCreated",
                    "DateTimeOriginal",
                    "MetadataDate",
                ],
            ),
            (
                Trace::Device,
                &[
                    "tiff:Make",
                    "tiff:Model",
                    "CreatorTool",
                    "pdf:Producer",
                    "SerialNumber",
                ],
            ),
            (
                Trace::Author,
                &["dc:creator", "dc:rights", "photoshop:Credit", "tiff:Artist"],
            ),
            (
                Trace::Text,
                &[
                    "dc:title",
                    "dc:description",
                    "dc:subject",
                    "photoshop:Headline",
                    "pdf:Keywords",
                ],
            ),
        ];
        let packet = String::from_utf8_lossy(packet);
        let mut traces = Self::default();
        for (trace, names) in NAMES {
            if names.iter().any(|name| packet.contains(name)) {
                traces.add(trace);
            }
        }
        if traces.is_empty() {
            traces.add(Trace::Other);
        }
        traces
    }

    /// Reads the tags of an EXIF block, which has the structure of a TIFF file.
    pub(crate) fn in_exif(block: &[u8]) -> Self {
        let mut traces = Self::default();
        for tag in Exif::new(block).into_iter().flat_map(|exif| exif.tags()) {
            match tag {
                0x8825 => traces.add(Trace::Location),
                0x0132 | 0x9003 | 0x9004 => traces.add(Trace::Date),
                0x010f | 0x0110 | 0x0131 | 0x013c | 0xa431 | 0xa433..=0xa435 => {
                    traces.add(Trace::Device);
                }
                0x013b | 0x8298 | 0xa430 | 0x9c9d => traces.add(Trace::Author),
                0x010e | 0x9286 | 0x9c9b | 0x9c9c | 0x9c9e | 0x9c9f => traces.add(Trace::Text),
                0x927c => traces.add(Trace::Other),
                _ => {}
            }
        }
        traces
    }
}

const ORIENTATION: u16 = 0x0112;
const EXIF_DIRECTORY: u16 = 0x8769;
const ENTRY: usize = 12;

struct Exif<'a> {
    block: &'a [u8],
    is_little: bool,
}

impl<'a> Exif<'a> {
    fn new(block: &'a [u8]) -> Option<Self> {
        let is_little = match block.get(..4)? {
            b"II*\0" => true,
            b"MM\0*" => false,
            _ => return None,
        };
        Some(Self { block, is_little })
    }

    fn short(&self, offset: usize) -> Option<u16> {
        let bytes = *self.block.get(offset..)?.first_chunk()?;
        Some(if self.is_little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    }

    fn long(&self, offset: usize) -> Option<usize> {
        let bytes = *self.block.get(offset..)?.first_chunk()?;
        let value = if self.is_little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        };
        usize::try_from(value).ok()
    }

    /// The tags and positions of the entries of one directory.
    fn entries(&self, directory: usize) -> Vec<(u16, usize)> {
        let count = usize::from(self.short(directory).unwrap_or(0));
        (0..count)
            .map_while(|index| {
                let entry = directory.checked_add(2 + index * ENTRY)?;
                Some((self.short(entry)?, entry))
            })
            .collect()
    }

    fn first_directory(&self) -> Vec<(u16, usize)> {
        self.long(4).map_or(Vec::new(), |first| self.entries(first))
    }

    /// The tags of the first directory and of the one for the camera settings.
    fn tags(&self) -> Vec<u16> {
        let first = self.first_directory();
        let settings = first
            .iter()
            .find(|&&(tag, _)| tag == EXIF_DIRECTORY)
            .and_then(|&(_, entry)| self.long(entry + 8))
            .map_or(Vec::new(), |directory| self.entries(directory));
        first.iter().chain(&settings).map(|&(tag, _)| tag).collect()
    }
}

/// How many pages a TIFF file has, without the small previews of them.
pub(crate) fn pages(file: &[u8]) -> usize {
    const SUBFILE: u16 = 0x00fe;
    /// More than any scan has, and an end for a chain that goes in circles.
    const MOST: usize = 10_000;
    let Some(tiff) = Exif::new(file) else {
        return 0;
    };
    let mut count = 0;
    let mut next = tiff.long(4);
    for _ in 0..MOST {
        let Some(directory) = next.filter(|&directory| directory != 0) else {
            break;
        };
        let entries = tiff.entries(directory);
        let is_preview = entries.iter().any(|&(tag, entry)| {
            tag == SUBFILE && tiff.long(entry + 8).is_some_and(|value| value & 1 == 1)
        });
        count += usize::from(!is_preview);
        next = directory
            .checked_add(2 + entries.len() * ENTRY)
            .and_then(|end| tiff.long(end));
    }
    count
}

/// The same EXIF block for pixels that are upright already.
pub(crate) fn upright(block: &[u8]) -> Vec<u8> {
    let mut result = block.to_vec();
    let Some(exif) = Exif::new(block) else {
        return result;
    };
    for (tag, entry) in exif.first_directory() {
        if tag == ORIENTATION
            && let Some(value) = result.get_mut(entry + 8..entry + 10)
        {
            value.copy_from_slice(if exif.is_little { &[1, 0] } else { &[0, 1] });
        }
    }
    result
}

/// How a block says that the pixels have to be turned, from 1 to 8.
pub(crate) fn orientation(block: &[u8]) -> Option<u8> {
    let exif = Exif::new(block)?;
    let (_, entry) = exif
        .first_directory()
        .into_iter()
        .find(|&(tag, _)| tag == ORIENTATION)?;
    let value = u8::try_from(exif.short(entry + 8)?).ok()?;
    (1..=8).contains(&value).then_some(value)
}

/// An EXIF block that says nothing but how the pixels have to be turned.
pub(crate) fn only_orientation(value: u8) -> Vec<u8> {
    let mut block = b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".to_vec();
    block.extend([value, 0, 0, 0, 0, 0, 0]);
    block
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A block with an orientation, a camera, a date in the settings and a place.
    fn sample() -> Vec<u8> {
        let mut block = b"II*\0\x08\0\0\0\x04\0".to_vec();
        let mut entry = |tag: u16, value: u32| {
            block.extend(tag.to_le_bytes());
            block.extend([3, 0, 1, 0, 0, 0]);
            block.extend(value.to_le_bytes());
        };
        entry(0x010f, 0);
        entry(ORIENTATION, 6);
        entry(EXIF_DIRECTORY, 62);
        entry(0x8825, 0);
        block.extend([0; 4]);
        block.extend([1, 0]);
        block.extend(0x9003_u16.to_le_bytes());
        block.extend([0; 10]);
        block
    }

    #[test]
    fn finds_what_a_photo_tells() {
        let names = Traces::in_exif(&sample()).names();
        assert_eq!(names, ["location", "date", "device"]);
        assert_eq!(Traces::in_exif(b"").names(), [""; 0]);
    }

    #[test]
    fn counts_pages_and_no_previews() {
        let mut file = b"MM\0*\0\0\0\x08".to_vec();
        let page = |kind: u8, next: u8| {
            [
                0, 1, 0, 0xfe, 0, 4, 0, 0, 0, 1, 0, 0, 0, kind, 0, 0, 0, next,
            ]
        };
        file.extend(page(0, 26));
        file.extend(page(1, 44));
        file.extend(page(2, 0));
        assert_eq!(pages(&file), 2);
        file[25] = 8;
        assert_eq!(pages(&file), 10_000);
        assert_eq!(pages(b"MM\0*"), 0);
    }

    #[test]
    fn turns_the_orientation_upright_and_nothing_else() {
        let block = sample();
        assert_eq!(orientation(&block), Some(6));
        let turned = upright(&block);
        assert_eq!(orientation(&turned), Some(1));
        assert_eq!(block.iter().zip(&turned).filter(|(a, b)| a != b).count(), 1);
    }

    #[test]
    fn writes_a_block_with_only_the_orientation() {
        let block = only_orientation(8);
        assert_eq!(orientation(&block), Some(8));
        assert_eq!(Traces::in_exif(&block), Traces::default());
    }

    #[test]
    fn a_damaged_block_is_harmless() {
        let block = sample();
        for end in 0..block.len() {
            let _ = Traces::in_exif(&block[..end]);
            let _ = upright(&block[..end]);
        }
        for position in 0..block.len() {
            let mut damaged = block.clone();
            damaged[position] = 0xff;
            let _ = Traces::in_exif(&damaged);
            let _ = upright(&damaged);
        }
    }

    #[test]
    fn names_what_an_xmp_packet_tells() {
        let packet = b"<rdf:Description xmp:CreatorTool='x'><dc:creator>me</dc:creator>";
        assert_eq!(Traces::in_xmp(packet).names(), ["device", "author"]);
        assert_eq!(Traces::in_xmp(b"<x/>").names(), ["other metadata"]);
    }

    #[test]
    fn sorts_named_tags() {
        let mut traces = Traces::default();
        traces.add_named("com.apple.quicktime.location.ISO6709");
        traces.add_named("creation_time");
        traces.add_named("com.apple.quicktime.model");
        traces.add_named("ARTIST");
        traces.add_named("nonsense");
        assert_eq!(
            traces.names(),
            ["location", "date", "device", "author", "other metadata"]
        );
    }
}
