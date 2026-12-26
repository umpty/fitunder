//! Whether there is enough memory for a picture, asked before it is decoded.
//! Without this a system or a container ends the program without a word.

use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use crate::text::size;

/// What a pixel takes at most in all copies of a picture together, measured with
/// photos and drawings of 29 million pixels.
const PER_COLOUR_PIXEL: u64 = 45;
const PER_GREY_PIXEL: u64 = 20;
/// Every machine has this much, so that nothing has to be asked.
const LITTLE: u64 = 500_000_000;

/// Says why a picture of this size cannot be decoded here.
pub(crate) fn check(width: u64, height: u64, is_grey: bool) -> Result<(), String> {
    static AVAILABLE: OnceLock<Option<u64>> = OnceLock::new();
    let needed = needed(width * height, is_grey);
    if needed <= LITTLE {
        return Ok(());
    }
    match *AVAILABLE.get_or_init(available) {
        Some(available) if available < needed => Err(format!(
            "{width}x{height} pixels need about {} of memory, and there are {}",
            size(needed),
            size(available)
        )),
        _ => Ok(()),
    }
}

fn needed(pixels: u64, is_grey: bool) -> u64 {
    pixels.saturating_mul(if is_grey {
        PER_GREY_PIXEL
    } else {
        PER_COLOUR_PIXEL
    })
}

/// What this program can get, where the system tells it.
fn available() -> Option<u64> {
    if cfg!(target_os = "macos") {
        // It moves memory to the disk before it ends a program.
        let mut total = None;
        let arguments = ["-n".into(), "hw.memsize".into()];
        let said = crate::program::run("/usr/sbin/sysctl", &arguments, Path::new("/"), |line| {
            total = total.or_else(|| std::str::from_utf8(line).ok()?.trim().parse().ok());
        });
        return said.ok().and(total);
    }
    let read = |path: &str| fs::read_to_string(path).unwrap_or_default();
    let groups = read("/proc/self/cgroup");
    let limits = of_groups(&groups, read)
        .into_iter()
        .chain(of_machine(&read("/proc/meminfo")))
        .chain(of_process(&read("/proc/self/limits")));
    limits.min()
}

/// The limits of the groups that a program is in, as containers set them.
fn of_groups(groups: &str, read: impl Fn(&str) -> String) -> Vec<u64> {
    const ROOT: &str = "/sys/fs/cgroup";
    let mut files = vec![format!("{ROOT}/memory/memory.limit_in_bytes")];
    let own = groups.lines().find_map(|line| line.strip_prefix("0::"));
    for group in Path::new(own.unwrap_or("/")).ancestors() {
        let group = group.to_string_lossy();
        files.push(format!("{ROOT}{}/memory.max", group.trim_end_matches('/')));
    }
    let limits = files.iter().map(|file| read(file));
    limits.filter_map(|text| text.trim().parse().ok()).collect()
}

/// What is free or can be freed, with the space on disk that stands in for it.
fn of_machine(text: &str) -> Option<u64> {
    let entry = |name: &str| {
        let line = text.lines().find_map(|line| line.strip_prefix(name))?;
        let kilobytes: u64 = line.split_whitespace().next()?.parse().ok()?;
        Some(kilobytes * 1024)
    };
    Some(entry("MemAvailable:")? + entry("SwapFree:").unwrap_or(0))
}

/// The limit that a shell can set with `ulimit -v`.
fn of_process(text: &str) -> Option<u64> {
    let line = text
        .lines()
        .find_map(|line| line.strip_prefix("Max address space"))?;
    line.split_whitespace().next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_of_a_camera_is_never_refused_for_nothing() {
        assert_eq!(check(3000, 3000, false), Ok(()));
        assert!(needed(200_000_000, false) > needed(200_000_000, true));
        assert_eq!(needed(u64::MAX, true), u64::MAX);
    }

    #[test]
    fn reads_the_limits_of_a_container() {
        let read = |path: &str| {
            match path {
                "/sys/fs/cgroup/a/b/memory.max" => "max\n",
                "/sys/fs/cgroup/a/memory.max" => "2147483648\n",
                "/sys/fs/cgroup/memory.max" => "9147483648\n",
                _ => "",
            }
            .to_owned()
        };
        let mut limits = of_groups("1:cpu:/x\n0::/a/b\n", read);
        limits.sort_unstable();
        assert_eq!(limits, [2_147_483_648, 9_147_483_648]);
        assert_eq!(of_groups("", read), [9_147_483_648]);
    }

    #[test]
    fn reads_what_a_machine_has() {
        let text = "MemTotal: 900 kB\nMemAvailable:    300 kB\nSwapFree:  20 kB\n";
        assert_eq!(of_machine(text), Some(320 * 1024));
        assert_eq!(of_machine(""), None);
        let text = "Max cpu time  unlimited unlimited seconds\nMax address space         2048000000  unlimited  bytes\n";
        assert_eq!(of_process(text), Some(2_048_000_000));
        assert_eq!(
            of_process("Max address space  unlimited unlimited bytes"),
            None
        );
    }
}
