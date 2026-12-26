//! The search for the finest level of an encoder whose result fits, with as few
//! encodings as possible, because each takes minutes.

/// Levels are whole numbers, and a larger one is coarser.
#[derive(Debug)]
pub(super) struct Levels {
    next: Option<u32>,
    current: u32,
    /// The finest level that fitted and the coarsest that did not.
    fits: Option<u32>,
    exceeds: Option<u32>,
    /// How much the logarithm of the size falls with a level.
    slope: f64,
    last: Option<(u32, f64)>,
}

const FINEST: u32 = 20;
const COARSEST: u32 = 63;
const USUAL_SLOPE: f64 = 0.055;

impl Levels {
    /// The level to try on samples, before anything is known.
    pub(super) const MIDDLE: u32 = 40;

    /// Starts from what samples at the middle level took, as the logarithm of
    /// their size divided by the wanted size.
    pub(super) fn new(excess: f64) -> Self {
        let level = f64::from(Self::MIDDLE) + excess / USUAL_SLOPE;
        let level = level.round().clamp(FINEST.into(), COARSEST.into()) as u32;
        Self {
            next: Some(level),
            current: level,
            fits: None,
            exceeds: None,
            slope: USUAL_SLOPE,
            last: None,
        }
    }

    /// The level to encode with, or none when the best one is found.
    pub(super) fn level(&self) -> Option<u32> {
        self.next
    }

    /// Learns from a result at the current level. `excess` is the logarithm of
    /// its size divided by the wanted size.
    pub(super) fn tried(&mut self, excess: f64, is_fitting: bool) {
        let level = self.current;
        if let Some((other, before)) = self.last
            && other != level
        {
            let slope = (before - excess) / (f64::from(level) - f64::from(other));
            if slope.is_finite() {
                self.slope = slope.clamp(0.02, 0.2);
            }
        }
        self.last = Some((level, excess));
        let steps = (excess.abs() / self.slope).min(f64::from(COARSEST));
        let next = if is_fitting {
            self.fits = Some(self.fits.map_or(level, |fits| fits.min(level)));
            // A level finer than this would be over the limit.
            let finer = steps.floor() as u32;
            if finer == 0 {
                self.next = None;
                return;
            }
            level.saturating_sub(finer).max(FINEST)
        } else {
            self.exceeds = Some(self.exceeds.map_or(level, |exceeds| exceeds.max(level)));
            // While nothing fits it always gets coarser, however close it was.
            level + (steps.ceil() as u32).max(1)
        };
        let least = self.exceeds.map_or(FINEST, |exceeds| exceeds + 1);
        let most = self.fits.map_or(COARSEST, |fits| fits - 1);
        self.next = (least <= most).then(|| next.clamp(least, most));
        self.current = self.next.unwrap_or(level);
    }
}

/// Encodes at one level after another and starts from what [`Levels::new`]
/// takes. `encode` returns the size like [`Levels::tried`] takes it, or none when
/// the encoder refuses.
pub(super) fn search<E>(
    excess: f64,
    mut encode: impl FnMut(u32) -> Result<Option<(f64, bool)>, E>,
) -> Result<(), E> {
    let mut levels = Levels::new(excess);
    while let Some(level) = levels.level() {
        let Some((excess, is_fitting)) = encode(level)? else {
            break;
        };
        levels.tried(excess, is_fitting);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs a search on sizes and returns the level that is kept and the tries.
    fn search(estimate: f64, size: impl Fn(u32) -> f64) -> (Option<u32>, usize) {
        const AIM: f64 = 0.985;
        let (mut best, mut tries) = (None::<u32>, 0);
        let result = super::search(estimate, |level| {
            let size = size(level);
            if size < 1.0 {
                best = Some(best.map_or(level, |best| best.min(level)));
            }
            tries += 1;
            assert!(tries < 50);
            Ok::<_, ()>(Some(((size / AIM).ln(), size < 1.0)))
        });
        assert_eq!(result, Ok(()));
        (best, tries)
    }

    #[test]
    fn goes_on_until_something_fits() {
        // The first level is a hair over the limit, as far as its size tells.
        let size = |level: u32| 1.004 * (-0.055 * (f64::from(level) - 47.0)).exp();
        let estimate = 0.055 * 7.0;
        assert_eq!(search(estimate, size), (Some(48), 2));
        // Each level changes much less than usual.
        let size = |level: u32| 1.1 - 0.002 * f64::from(level);
        let best = search(0.0, size).0.unwrap();
        assert!((51..56).contains(&best), "{best}");
        assert_eq!(search(0.0, |_| 1.5).0, None);
    }

    #[test]
    fn finds_nearly_the_best_level_in_few_tries() {
        let (mut total, mut count) = (0, 0);
        for slope in [0.035, 0.055, 0.09] {
            for wanted in 21..=62 {
                for error in [-0.3, 0.0, 0.3] {
                    let size =
                        |level: u32| 0.99 * (-slope * (f64::from(level) - f64::from(wanted))).exp();
                    let estimate = size(Levels::MIDDLE).ln() + error;
                    let (best, tries) = search(estimate, size);
                    let best = best.unwrap();
                    assert!(
                        (wanted..=wanted + 1).contains(&best),
                        "{slope} {wanted} {best}"
                    );
                    total += tries;
                    count += 1;
                }
            }
        }
        assert!(
            f64::from(total as u32) / f64::from(count) < 3.0,
            "{total} {count}"
        );
    }
}
