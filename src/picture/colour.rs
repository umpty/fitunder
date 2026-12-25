//! Colour profiles: kept where they matter, resolved where they do not.

use moxcms::{ColorProfile, DataColorSpace, Layout, ProfileText, TransformOptions};

use super::Pixels;

/// A profile larger than this holds tables for a printer or a measured screen.
const LARGEST: usize = 4096;
/// Colour spaces that phones and cameras write and that viewers know.
const KNOWN_WIDE: [&str; 3] = ["Display P3", "Adobe RGB (1998)", "DCI-P3"];

/// A profile that goes into the result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Profile(pub(crate) Vec<u8>);

impl Profile {
    /// Keeps the profile of a well known wide colour space, and converts pixels
    /// of any other to sRGB, which needs no profile. The profile of a screen can
    /// tell who made it and when it was measured. The second value tells whether
    /// the pixels were converted.
    pub(super) fn settle(bytes: &[u8], pixels: &mut Pixels) -> (Option<Self>, bool) {
        let kept = Self::known(bytes);
        let is_converted = kept.is_none() && convert(bytes, pixels).is_some();
        (kept, is_converted)
    }

    fn known(bytes: &[u8]) -> Option<Self> {
        let profile = ColorProfile::new_from_slice(bytes).ok()?;
        let is_known = profile.color_space == DataColorSpace::Rgb
            && bytes.len() <= LARGEST
            && KNOWN_WIDE.contains(&name(profile.description.as_ref()));
        is_known.then(|| Self(bytes.to_vec()))
    }
}

/// Converts pixels to sRGB, or returns none when nothing had to be changed.
fn convert(bytes: &[u8], pixels: &mut Pixels) -> Option<()> {
    let profile = ColorProfile::new_from_slice(bytes).ok()?;
    if profile.color_space != DataColorSpace::Rgb
        || name(profile.description.as_ref()).starts_with("sRGB")
    {
        return None;
    }
    let (layout, values) = match pixels {
        Pixels::Grey(_) => return None,
        Pixels::Rgb(values) => (Layout::Rgb, values),
        Pixels::Rgba(values) => (Layout::Rgba, values),
    };
    let options = TransformOptions::default();
    let transform = profile
        .create_transform_8bit(layout, &ColorProfile::new_srgb(), layout, options)
        .ok()?;
    let mut converted = vec![0; values.len()];
    transform.transform(values, &mut converted).ok()?;
    let is_changed = *values != converted;
    *values = converted;
    is_changed.then_some(())
}

fn name(description: Option<&ProfileText>) -> &str {
    match description {
        Some(ProfileText::PlainString(text)) => text,
        Some(ProfileText::Localizable(texts)) => texts.first().map_or("", |text| &text.value),
        Some(ProfileText::Description(text)) => &text.ascii_string,
        None => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encoded(profile: &ColorProfile) -> Vec<u8> {
        profile.encode().unwrap()
    }

    #[test]
    fn keeps_wide_colours_and_drops_the_ordinary_profile() {
        let mut pixels = Pixels::Rgb(vec![200, 100, 50]);
        let wide = encoded(&ColorProfile::new_display_p3());
        assert!(Profile::settle(&wide, &mut pixels).0.is_some());
        let plain = encoded(&ColorProfile::new_srgb());
        assert_eq!(Profile::settle(&plain, &mut pixels), (None, false));
        assert_eq!(Profile::settle(b"no profile", &mut pixels), (None, false));
        assert_eq!(pixels, Pixels::Rgb(vec![200, 100, 50]));
    }

    #[test]
    fn converts_from_an_unknown_screen() {
        let mut screen = ColorProfile::new_display_p3();
        screen.description = Some(ProfileText::PlainString("Screen of somebody".to_owned()));
        let mut pixels = Pixels::Rgb(vec![200, 100, 50]);
        assert_eq!(
            Profile::settle(&encoded(&screen), &mut pixels),
            (None, true)
        );
        let Pixels::Rgb(values) = pixels else {
            panic!("the layout changed");
        };
        assert!(values[0] > 200 && values[2] < 50, "{values:?}");
    }
}
