//! Two searches that need few tries: for the setting whose result is just small
//! enough, and for the step whose result is best.

use std::ops::RangeInclusive;

/// Between the largest setting that fits and the smallest that does not.
///
/// Settings are numbers on a scale on which the logarithm of the size grows
/// about evenly, such as the logarithm of a bit rate.
#[derive(Debug, Default)]
pub(crate) struct Bracket {
    fits: Option<Try>,
    exceeds: Option<Try>,
    tries: u32,
}

#[derive(Debug, Clone, Copy)]
struct Try {
    setting: f64,
    /// The logarithm of the size divided by the wanted size.
    excess: f64,
}

/// Every so many tries the middle is taken, because a line through the last
/// two can creep towards the goal from one side.
const TAKE_THE_MIDDLE: u32 = 4;

impl Bracket {
    /// Remembers a try and returns the next setting. `slope` tells how much the
    /// logarithm of the size usually grows with the setting.
    pub(crate) fn next(&mut self, setting: f64, excess: f64, is_fitting: bool, slope: f64) -> f64 {
        let this = Some(Try { setting, excess });
        if is_fitting {
            self.fits = this;
        } else {
            self.exceeds = this;
        }
        self.tries += 1;
        let (Some(fits), Some(exceeds)) = (self.fits, self.exceeds) else {
            /// A little further, so that the goal is soon between two tries.
            const FURTHER: f64 = 1.1;
            return setting - excess / slope * FURTHER;
        };
        let share = if self.tries.is_multiple_of(TAKE_THE_MIDDLE) {
            0.5
        } else {
            let share = fits.excess / (fits.excess - exceeds.excess);
            if share.is_finite() {
                share.clamp(0.02, 0.98)
            } else {
                0.5
            }
        };
        fits.setting + (exceeds.setting - fits.setting) * share
    }

    /// The distance between the two sides, once both are known.
    pub(crate) fn width(&self) -> Option<f64> {
        Some((self.exceeds?.setting - self.fits?.setting).abs())
    }
}

/// Walks from `first` to the step with the highest score, given that scores
/// rise up to it and fall after it. A step without a score is too large, and
/// the next one may do.
pub(crate) fn climb<E>(
    steps: RangeInclusive<u32>,
    first: u32,
    mut score: impl FnMut(u32) -> Result<Option<f64>, E>,
) -> Result<Option<u32>, E> {
    let mut step = first.clamp(*steps.start(), *steps.end());
    let mut best = loop {
        if let Some(best) = score(step)? {
            break best;
        }
        if step == *steps.end() {
            return Ok(None);
        }
        step += 1;
    };
    for direction in [-1, 1] {
        let start = step;
        while let Some(next) = step.checked_add_signed(direction)
            && steps.contains(&next)
            && let Some(score) = score(next)?
            && score > best
        {
            (step, best) = (next, score);
        }
        if step != start {
            break;
        }
    }
    Ok(Some(step))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many tries it takes to use 98.5 percent of a limit of 1.
    fn tries(size: impl Fn(f64) -> f64) -> usize {
        let mut bracket = Bracket::default();
        let mut setting = 0.0;
        for count in 1..100 {
            let size = size(setting);
            if (0.985..1.0).contains(&size) {
                return count;
            }
            setting = bracket.next(setting, (size / 0.9925).ln(), size < 1.0, 1.0);
        }
        100
    }

    #[test]
    fn comes_close_quickly() {
        assert!(tries(|setting| 3.0 * (0.7 * setting).exp()) <= 6);
        assert!(tries(|setting| 0.001 + 0.02 * setting.exp()) <= 8);
        assert!(tries(|setting| 40.0 * setting.exp() / (1.0 + setting.exp())) <= 12);
    }

    #[test]
    fn a_jump_in_the_size_does_not_trap_it() {
        let mut bracket = Bracket::default();
        let mut setting = 0.0;
        for _ in 0..40 {
            let excess = if setting < 1.234 { -0.5 } else { 0.5 };
            setting = bracket.next(setting, excess, excess < 0.0, 1.0);
        }
        assert!(bracket.width().unwrap() < 1e-3);
        assert!((setting - 1.234).abs() < 1e-3);
    }

    #[test]
    fn climbs_to_the_top_from_both_sides() {
        let top = |first| {
            climb::<()>(0..=20, first, |step| {
                Ok((step >= 3).then(|| -(f64::from(step) - 7.0).abs()))
            })
        };
        for first in [0, 3, 6, 7, 9, 20, 99] {
            assert_eq!(top(first), Ok(Some(7)), "{first}");
        }
        assert_eq!(climb::<()>(0..=4, 1, |_| Ok(None)), Ok(None));
        assert_eq!(climb(0..=4, 1, |_| Err("no")), Err("no"));
    }
}
