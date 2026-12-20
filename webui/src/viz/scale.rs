//! Scales and ticks for time, linear and categorical axes.

/// A numeric domain [min, max]; an empty domain is `None`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Domain {
    pub min: f64,
    pub max: f64,
}

impl Domain {
    pub fn from_values(values: &[f64]) -> Option<Domain> {
        let mut iter = values.iter().filter(|value| value.is_finite());
        let first = *iter.next()?;
        let mut min = first;
        let mut max = first;
        for value in iter {
            min = min.min(*value);
            max = max.max(*value);
        }
        Some(Domain { min, max })
    }

    /// Pad a domain to "nice" bounds; a flat domain expands to a small band so
    /// a constant series still draws as a line rather than dividing by zero.
    pub fn nice(self, ticks: usize) -> (Domain, f64) {
        let span = (self.max - self.min).abs();
        if span == 0.0 {
            let pad = if self.max == 0.0 {
                1.0
            } else {
                self.max.abs() * 0.1
            };
            let domain = Domain {
                min: self.min - pad,
                max: self.max + pad,
            };
            return (domain, nice_step(domain.max - domain.min, ticks));
        }
        let step = nice_step(span, ticks);
        let min = (self.min / step).floor() * step;
        let max = (self.max / step).ceil() * step;
        (Domain { min, max }, step)
    }

    pub fn map(&self, value: f64, out_min: f64, out_max: f64) -> f64 {
        let span = self.max - self.min;
        if span.abs() < f64::EPSILON {
            return (out_min + out_max) / 2.0;
        }
        out_min + (value - self.min) / span * (out_max - out_min)
    }
}

/// A "nice" step (1, 2, 5 × 10^n) for about `ticks` intervals over `span`.
pub fn nice_step(span: f64, ticks: usize) -> f64 {
    let ticks = ticks.max(1) as f64;
    let raw = (span.abs() / ticks).max(f64::MIN_POSITIVE);
    let power = 10f64.powf(raw.log10().floor());
    let fraction = raw / power;
    let nice = if fraction <= 1.0 {
        1.0
    } else if fraction <= 2.0 {
        2.0
    } else if fraction <= 5.0 {
        5.0
    } else {
        10.0
    };
    nice * power
}

/// Tick values covering the domain at the given step.
pub fn ticks(domain: Domain, step: f64) -> Vec<f64> {
    if step <= 0.0 || !step.is_finite() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let first = (domain.min / step).ceil() * step;
    let mut value = first;
    let mut guard = 0;
    while value <= domain.max + step * 1e-9 && guard < 1000 {
        out.push(if value.abs() < step * 1e-9 {
            0.0
        } else {
            value
        });
        value += step;
        guard += 1;
    }
    out
}

/// Choose up to `max_ticks` evenly spaced time ticks between `start_ms` and `end_ms`,
/// snapped to round second/minute/hour steps.
pub fn time_ticks(start_ms: i64, end_ms: i64, max_ticks: usize) -> Vec<i64> {
    let span = end_ms - start_ms;
    if span <= 0 || max_ticks == 0 {
        return Vec::new();
    }
    const STEPS: [i64; 12] = [
        1_000, 5_000, 10_000, 15_000, 30_000, 60_000, 300_000, 900_000, 1_800_000, 3_600_000,
        10_800_000, 21_600_000,
    ];
    let target = span / max_ticks.max(1) as i64;
    let step = STEPS
        .iter()
        .copied()
        .find(|step| *step >= target)
        .unwrap_or(21_600_000);
    let mut out = Vec::new();
    let mut value = start_ms.div_euclid(step) * step;
    if value < start_ms {
        value += step;
    }
    while value <= end_ms && out.len() < max_ticks * 2 {
        out.push(value);
        value += step;
    }
    out
}

/// A band scale for categorical axes: n slots in [0, 1], centred in each slot.
pub fn band(index: usize, count: usize) -> (f64, f64) {
    if count == 0 {
        return (0.0, 0.0);
    }
    let width = 1.0 / count as f64;
    (index as f64 * width, width)
}

/// A log10 scale for counts spanning orders of magnitude.
pub fn log10_map(value: f64, min: f64, max: f64, out_min: f64, out_max: f64) -> Option<f64> {
    if value <= 0.0 || min <= 0.0 || max <= min {
        return None;
    }
    let fraction = (value.log10() - min.log10()) / (max.log10() - min.log10());
    Some(out_min + fraction * (out_max - out_min))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_domain_needs_at_least_one_finite_value() {
        assert_eq!(Domain::from_values(&[]), None);
        assert_eq!(Domain::from_values(&[f64::NAN]), None);
        assert_eq!(
            Domain::from_values(&[3.0, 1.0, 2.0]),
            Some(Domain { min: 1.0, max: 3.0 })
        );
    }

    #[test]
    fn nice_domains_expand_to_round_bounds() {
        let (domain, step) = Domain {
            min: 3.0,
            max: 97.0,
        }
        .nice(4);
        assert!(domain.min <= 3.0 && domain.max >= 97.0);
        assert_eq!(step, 50.0);
        assert_eq!(domain.min, 0.0);
        assert_eq!(domain.max, 100.0);
    }

    #[test]
    fn a_flat_domain_expands_instead_of_dividing_by_zero() {
        let (domain, _) = Domain { min: 5.0, max: 5.0 }.nice(4);
        assert!(domain.min < 5.0 && domain.max > 5.0);
        let mapped = domain.map(5.0, 0.0, 100.0);
        assert!(mapped > 0.0 && mapped < 100.0);
    }

    #[test]
    fn mapping_is_linear_and_handles_a_flat_span() {
        let domain = Domain {
            min: 0.0,
            max: 10.0,
        };
        assert_eq!(domain.map(0.0, 0.0, 100.0), 0.0);
        assert_eq!(domain.map(10.0, 0.0, 100.0), 100.0);
        assert_eq!(domain.map(5.0, 0.0, 100.0), 50.0);
        let flat = Domain { min: 2.0, max: 2.0 };
        assert_eq!(flat.map(2.0, 0.0, 100.0), 50.0);
    }

    #[test]
    fn ticks_cover_the_domain_without_floating_point_duplicates() {
        let domain = Domain { min: 0.0, max: 1.0 };
        let values = ticks(domain, 0.25);
        assert_eq!(values, vec![0.0, 0.25, 0.5, 0.75, 1.0]);
        assert!(ticks(domain, 0.0).is_empty());
    }

    #[test]
    fn time_ticks_snap_to_round_steps() {
        let start = 0;
        let end = 60_000;
        let values = time_ticks(start, end, 6);
        assert!(!values.is_empty());
        assert!(values.iter().all(|value| value % 10_000 == 0), "{values:?}");
        assert!(values.iter().all(|value| *value >= start && *value <= end));
        assert!(time_ticks(100, 100, 6).is_empty());
    }

    #[test]
    fn band_slots_are_evenly_spaced_and_centred_by_the_caller() {
        assert_eq!(band(0, 4), (0.0, 0.25));
        assert_eq!(band(3, 4), (0.75, 0.25));
        assert_eq!(band(0, 0), (0.0, 0.0));
    }

    #[test]
    fn log_scale_refuses_non_positive_values() {
        assert_eq!(log10_map(0.0, 1.0, 100.0, 0.0, 1.0), None);
        assert_eq!(log10_map(10.0, 1.0, 100.0, 0.0, 1.0), Some(0.5));
        assert_eq!(log10_map(100.0, 1.0, 100.0, 0.0, 1.0), Some(1.0));
    }
}
