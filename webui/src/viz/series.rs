//! Series preparation for charts: gap segmentation, downsampling and extrema.
//!
//! A point value is `Option<f64>`: `None` means "not observed" and is drawn as
//! a break, never as a zero. A gap is a half-open interval `[start_ms, end_ms)`;
//! the renderer shades it and labels it, and a line never crosses it.

/// One sample of one series.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub t_ms: i64,
    pub value: Option<f64>,
}

/// A declared gap in the series (from the wire `gaps` array).
#[derive(Clone, Debug, PartialEq)]
pub struct Gap {
    pub start_ms: i64,
    pub end_ms: i64,
    pub reason: String,
    pub missing: Vec<String>,
}

impl Gap {
    pub fn width_ms(&self) -> i64 {
        (self.end_ms - self.start_ms).max(0)
    }
}

/// A continuous run of observed points; a gap or `None` starts a new run.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub points: Vec<Sample>,
}

/// Split a series into drawable segments. A `None` value, or a sample whose time
/// falls inside a declared gap, ends the current segment. A segment with one
/// point is still returned (the renderer draws a dot, not a line).
pub fn segments(samples: &[Sample], gaps: &[Gap]) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::new();
    let mut current: Vec<Sample> = Vec::new();
    for sample in samples {
        let in_gap = gaps
            .iter()
            .any(|gap| sample.t_ms >= gap.start_ms && sample.t_ms < gap.end_ms);
        if sample.value.is_none() || in_gap {
            if !current.is_empty() {
                out.push(Segment {
                    points: std::mem::take(&mut current),
                });
            }
            continue;
        }
        if let Some(previous) = current.last() {
            // A gap between the previous point and this one also breaks the line.
            let crossed = gaps
                .iter()
                .any(|gap| gap.start_ms > previous.t_ms && gap.start_ms < sample.t_ms);
            if crossed {
                out.push(Segment {
                    points: std::mem::take(&mut current),
                });
            }
        }
        current.push(*sample);
    }
    if !current.is_empty() {
        out.push(Segment { points: current });
    }
    out
}

/// The observed value range; `None` when nothing was observed.
pub fn value_range(samples: &[Sample]) -> Option<(f64, f64)> {
    let mut iter = samples
        .iter()
        .filter_map(|sample| sample.value)
        .filter(|value| value.is_finite());
    let first = iter.next()?;
    let mut min = first;
    let mut max = first;
    for value in iter {
        min = min.min(value);
        max = max.max(value);
    }
    Some((min, max))
}

/// Largest and smallest observed values with their timestamps.
pub fn extrema(samples: &[Sample]) -> Option<(Sample, Sample)> {
    let mut iter = samples
        .iter()
        .filter(|sample| sample.value.is_some_and(f64::is_finite));
    let first = *iter.next()?;
    let mut min = first;
    let mut max = first;
    for sample in iter {
        if sample.value < min.value {
            min = *sample;
        }
        if sample.value > max.value {
            max = *sample;
        }
    }
    Some((max, min))
}

/// The observed span `[first_t, last_t]` of the samples, ignoring gaps.
pub fn time_span(samples: &[Sample]) -> Option<(i64, i64)> {
    let mut iter = samples.iter().map(|sample| sample.t_ms);
    let first = iter.next()?;
    let mut min = first;
    let mut max = first;
    for value in iter {
        min = min.min(value);
        max = max.max(value);
    }
    Some((min, max))
}

/// Downsample to at most `target` points while keeping each bucket's min and max
/// (so spikes survive) and never filling a gap. The returned samples are sorted
/// by time and may exceed `target` by up to one point per bucket.
pub fn downsample(samples: &[Sample], target: usize) -> Vec<Sample> {
    if target == 0 {
        return Vec::new();
    }
    let observed: Vec<Sample> = samples
        .iter()
        .copied()
        .filter(|sample| sample.value.is_some())
        .collect();
    if observed.len() <= target {
        return observed;
    }
    let buckets = (target / 2).max(1);
    let (start, end) = time_span(&observed).unwrap_or((0, 0));
    let span = (end - start).max(1);
    let mut buckets_out: Vec<Vec<Sample>> = vec![Vec::new(); buckets];
    for sample in &observed {
        let offset = (sample.t_ms - start).clamp(0, span);
        let index = ((offset as f64 / span as f64) * (buckets as f64 - 1.0)).round() as usize;
        buckets_out[index.min(buckets - 1)].push(*sample);
    }
    let mut out = Vec::with_capacity(target + buckets);
    for bucket in buckets_out {
        if bucket.is_empty() {
            continue;
        }
        let (max, min) = extrema(&bucket).unwrap();
        if min.t_ms <= max.t_ms {
            out.push(min);
            if max.t_ms != min.t_ms {
                out.push(max);
            }
        } else {
            out.push(max);
            out.push(min);
        }
    }
    out.sort_by_key(|sample| sample.t_ms);
    out.dedup_by_key(|sample| sample.t_ms);
    out
}

/// The number of samples that are unobserved (`None`).
pub fn unobserved_count(samples: &[Sample]) -> usize {
    samples
        .iter()
        .filter(|sample| sample.value.is_none())
        .count()
}

/// The largest gap width in milliseconds, or 0 when there is none.
pub fn largest_gap(gaps: &[Gap]) -> i64 {
    gaps.iter().map(Gap::width_ms).max().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(t: i64, value: Option<f64>) -> Sample {
        Sample { t_ms: t, value }
    }

    fn gap(start: i64, end: i64) -> Gap {
        Gap {
            start_ms: start,
            end_ms: end,
            reason: "sampler_stopped".into(),
            missing: vec!["proxy.traffic_up_bytes".into()],
        }
    }

    #[test]
    fn a_none_value_breaks_the_line() {
        let samples = [
            sample(0, Some(1.0)),
            sample(1000, Some(2.0)),
            sample(2000, None),
            sample(3000, Some(3.0)),
        ];
        let parts = segments(&samples, &[]);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].points.len(), 2);
        assert_eq!(parts[1].points.len(), 1);
    }

    #[test]
    fn a_declared_gap_breaks_the_line_even_without_a_none_sample() {
        let samples = [
            sample(0, Some(1.0)),
            sample(1000, Some(2.0)),
            sample(2000, Some(3.0)),
        ];
        let parts = segments(&samples, &[gap(500, 1500)]);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].points.len(), 1);
        assert_eq!(parts[1].points.len(), 1);
        assert_eq!(parts[1].points[0].t_ms, 2000);
    }

    #[test]
    fn a_gap_with_no_samples_inside_still_splits_the_run() {
        let samples = [sample(0, Some(1.0)), sample(5000, Some(2.0))];
        let parts = segments(&samples, &[gap(1000, 2000)]);
        assert_eq!(parts.len(), 2);
    }

    #[test]
    fn a_fully_observed_series_is_one_segment() {
        let samples = [sample(0, Some(1.0)), sample(1000, Some(2.0))];
        assert_eq!(segments(&samples, &[]).len(), 1);
        assert!(segments(&[], &[]).is_empty());
    }

    #[test]
    fn value_range_and_extrema_ignore_unobserved_points() {
        let samples = [
            sample(0, None),
            sample(1, Some(5.0)),
            sample(2, Some(1.0)),
            sample(3, Some(3.0)),
        ];
        assert_eq!(value_range(&samples), Some((1.0, 5.0)));
        let (max, min) = extrema(&samples).unwrap();
        assert_eq!(max.value, Some(5.0));
        assert_eq!(min.value, Some(1.0));
        assert_eq!(value_range(&[sample(0, None)]), None);
    }

    #[test]
    fn time_span_ignores_nothing_but_returns_bounds() {
        let samples = [sample(10, None), sample(50, Some(1.0))];
        assert_eq!(time_span(&samples), Some((10, 50)));
        assert_eq!(time_span(&[]), None);
    }

    #[test]
    fn downsampling_keeps_spikes_and_never_fills_a_gap() {
        let mut samples = Vec::new();
        for index in 0..1000 {
            let value = if index == 500 { 99.0 } else { 1.0 };
            samples.push(sample(index * 1000, Some(value)));
        }
        samples[100] = sample(100_000, None);
        let reduced = downsample(&samples, 100);
        assert!(reduced.len() <= 120, "{}", reduced.len());
        assert!(reduced.iter().all(|sample| sample.value.is_some()));
        assert!(
            reduced.iter().any(|sample| sample.value == Some(99.0)),
            "spike lost"
        );
        assert!(reduced.windows(2).all(|pair| pair[0].t_ms <= pair[1].t_ms));
    }

    #[test]
    fn downsampling_leaves_a_short_series_alone() {
        let samples = [sample(0, Some(1.0)), sample(1, None), sample(2, Some(2.0))];
        let reduced = downsample(&samples, 10);
        assert_eq!(reduced.len(), 2);
        assert_eq!(downsample(&samples, 0).len(), 0);
    }

    #[test]
    fn unobserved_count_and_largest_gap_are_reported() {
        let samples = [sample(0, None), sample(1, Some(1.0)), sample(2, None)];
        assert_eq!(unobserved_count(&samples), 2);
        assert_eq!(largest_gap(&[gap(0, 1000), gap(5000, 9000)]), 4000);
        assert_eq!(largest_gap(&[]), 0);
    }
}
