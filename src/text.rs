//! Names and numbers as people read them.

use std::path::Path;

/// Writes a path so that no name can break a line or control a terminal.
///
/// Control characters, characters that reorder text and bytes that are not
/// UTF-8 are written as escapes, and a backslash is doubled on systems where it
/// is no separator, so that the result is unambiguous.
pub(crate) fn escape(path: impl AsRef<Path>) -> String {
    escape_bytes(path.as_ref().as_os_str().as_encoded_bytes())
}

/// The same for text from a program or a file.
pub(crate) fn escape_text(text: &str) -> String {
    escape_bytes(text.as_bytes())
}

fn escape_bytes(bytes: &[u8]) -> String {
    use std::fmt::Write;

    let mut text = String::new();
    for chunk in bytes.utf8_chunks() {
        for character in chunk.valid().chars() {
            let is_ambiguous = character == '\\' && !cfg!(windows);
            if is_ambiguous || character.is_control() || reorders_text(character) {
                text.extend(character.escape_default());
            } else {
                text.push(character);
            }
        }
        for byte in chunk.invalid() {
            let _ = write!(text, "\\x{byte:02x}");
        }
    }
    text
}

fn reorders_text(character: char) -> bool {
    matches!(character, '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Writes a size in the units of the limit, with three digits, rounded
/// down so that a file under a limit also looks like it.
pub(crate) fn size(bytes: u64) -> String {
    const UNITS: [(u64, &str); 3] = [(1_000_000_000, "GB"), (1_000_000, "MB"), (1000, "KB")];
    for (unit, name) in UNITS {
        if bytes < unit {
            continue;
        }
        let decimals = match bytes / unit {
            0..10 => 2,
            10..100 => 1,
            _ => 0,
        };
        let steps = 10_u128.pow(decimals);
        let rounded = u128::from(bytes) * steps / u128::from(unit);
        let (whole, part) = (rounded / steps, rounded % steps);
        return if decimals == 0 {
            format!("{whole} {name}")
        } else {
            format!("{whole}.{part:0width$} {name}", width = decimals as usize)
        };
    }
    format!("{bytes} B")
}

/// Joins words as in `a, b and c`.
pub(crate) fn list(words: &[String]) -> String {
    match words {
        [] => String::new(),
        [only] => only.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_what_a_terminal_would_obey() {
        assert_eq!(escape("plain name \u{e9}"), "plain name \u{e9}");
        assert_eq!(escape("a\nb\u{1b}[31m"), "a\\nb\\u{1b}[31m");
        assert_eq!(escape("\u{202e}gpj.exe"), "\\u{202e}gpj.exe");
        assert_eq!(escape_bytes(b"a\xffb"), "a\\xffb");
    }

    #[test]
    fn sizes_have_three_digits() {
        assert_eq!(size(999), "999 B");
        assert_eq!(size(1000), "1.00 KB");
        assert_eq!(size(9_876_543), "9.87 MB");
        assert_eq!(size(9_999_999), "9.99 MB");
        assert_eq!(size(10_000_000), "10.0 MB");
        assert_eq!(size(12_340_001), "12.3 MB");
        assert_eq!(size(123_400_001), "123 MB");
        assert_eq!(size(u64::MAX), "18446744073 GB");
    }

    #[test]
    fn lists_words() {
        let words = ["a", "b", "c"].map(str::to_owned);
        assert_eq!(list(&words[..0]), "");
        assert_eq!(list(&words[..1]), "a");
        assert_eq!(list(&words), "a, b and c");
    }
}
