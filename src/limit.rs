//! The limit, as written by people.

use std::fmt;
use std::str::FromStr;

/// What the encoding for mail adds: four characters for three bytes, and a line
/// break after every 76 of them.
const MAIL_LINE: u64 = 57;
const MAIL_LINE_ENCODED: u64 = 78;
/// Space for the text of the message and its headers.
const MAIL_MESSAGE: u64 = 20_000;

/// The size that a file has to stay under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Limit {
    bytes: u64,
    text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("write a size such as 10MB, 500KB, 1.5GB or 8MiB")]
pub(crate) struct InvalidLimit;

impl Limit {
    /// A limit of so many bytes.
    pub(crate) fn of(bytes: u64) -> Self {
        Self {
            bytes,
            text: format!("{bytes}B"),
        }
    }

    /// The size that the file has to stay under.
    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Whether a file of `size` bytes is really smaller.
    pub(crate) fn admits(&self, size: u64) -> bool {
        size < self.bytes
    }

    /// The limit for a file, when this one counts the whole message that the
    /// file is attached to.
    #[must_use]
    pub(crate) fn within_mail(&self) -> Self {
        let encoded = self.bytes.saturating_sub(MAIL_MESSAGE);
        let whole_lines =
            u128::from(encoded) * u128::from(MAIL_LINE) / u128::from(MAIL_LINE_ENCODED);
        Self {
            bytes: u64::try_from(whole_lines).unwrap_or(u64::MAX),
            text: self.text.clone(),
        }
    }
}

impl fmt::Display for Limit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.text)
    }
}

impl FromStr for Limit {
    type Err = InvalidLimit;

    /// Reads `10MB` as ten million bytes and `10MiB` as 1024 times 1024 times ten.
    fn from_str(text: &str) -> Result<Self, InvalidLimit> {
        let digits = text.trim_end_matches(|character: char| character.is_ascii_alphabetic());
        let unit = &text[digits.len()..];
        let factor: u64 = match unit.to_ascii_uppercase().as_str() {
            "B" => 1,
            "K" | "KB" => 1000,
            "M" | "MB" => 1_000_000,
            "G" | "GB" => 1_000_000_000,
            "KIB" => 1 << 10,
            "MIB" => 1 << 20,
            "GIB" => 1 << 30,
            _ => return Err(InvalidLimit),
        };
        let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
        let is_number = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
        let has_point = digits.contains('.');
        if whole.is_empty()
            || !is_number(whole)
            || !is_number(fraction)
            || has_point == fraction.is_empty()
            || fraction.len() > 9
        {
            return Err(InvalidLimit);
        }
        let whole: u64 = whole.parse().map_err(|_| InvalidLimit)?;
        let mut bytes = whole.checked_mul(factor).ok_or(InvalidLimit)?;
        if has_point {
            let parts: u64 = fraction.parse().map_err(|_| InvalidLimit)?;
            let scale = fraction.bytes().fold(1, |scale, _| scale * 10);
            let part = u128::from(parts) * u128::from(factor) / scale;
            bytes = u64::try_from(part)
                .ok()
                .and_then(|part| bytes.checked_add(part))
                .ok_or(InvalidLimit)?;
        }
        if bytes == 0 {
            return Err(InvalidLimit);
        }
        Ok(Self {
            bytes,
            text: text.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(text: &str) -> Option<u64> {
        text.parse().ok().map(|limit: Limit| limit.bytes())
    }

    #[test]
    fn reads_sizes() {
        assert_eq!(bytes("1B"), Some(1));
        assert_eq!(bytes("10MB"), Some(10_000_000));
        assert_eq!(bytes("10m"), Some(10_000_000));
        assert_eq!(bytes("10MiB"), Some(10_485_760));
        assert_eq!(bytes("1.5GB"), Some(1_500_000_000));
        assert_eq!(bytes("0.5KiB"), Some(512));
    }

    #[test]
    fn refuses_what_is_not_a_size() {
        for text in [
            "",
            "MB",
            "10",
            "-1MB",
            "+1MB",
            "1,5MB",
            "1.MB",
            ".5MB",
            "1.2.3MB",
            "0MB",
            "0.1B",
            "1e3MB",
            "10 MB",
            "10TB",
            "99999999999999999999GB",
            "19000000000GB",
            "1.0000000001MB",
            "\u{661}MB",
        ] {
            assert_eq!(bytes(text), None, "{text}");
        }
    }

    #[test]
    fn a_limit_is_not_reached() {
        let limit: Limit = "100B".parse().unwrap();
        assert!(limit.admits(99));
        assert!(!limit.admits(100));
    }

    #[test]
    fn a_mail_with_the_file_stays_under_the_limit() {
        for text in ["30KB", "1MB", "10MB", "25MB", "25MiB"] {
            let limit: Limit = text.parse().unwrap();
            let file = limit.within_mail().bytes() - 1;
            let characters = file.div_ceil(3) * 4;
            let encoded = characters + characters.div_ceil(76) * 2;
            assert!(encoded + MAIL_MESSAGE <= limit.bytes() + 4, "{text}");
            assert!(encoded + MAIL_MESSAGE + 1000 > limit.bytes(), "{text}");
        }
        let tiny: Limit = "1KB".parse().unwrap();
        assert_eq!(tiny.within_mail().bytes(), 0);
    }
}
