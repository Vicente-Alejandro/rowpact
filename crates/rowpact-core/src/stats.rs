//! Streaming O(1) numeric statistics (Welford) and memory-bounded uniqueness tracking.

use std::collections::HashSet;

/// Single-pass online mean, variance, min, and max tracker using Welford's algorithm.
///
/// Consumes constant `O(1)` memory regardless of stream length.
#[derive(Debug, Clone, Default)]
pub struct WelfordStats {
    count: u64,
    mean: f64,
    m2: f64,
    min: Option<f64>,
    max: Option<f64>,
}

impl WelfordStats {
    /// Creates an empty statistics accumulator.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            count: 0,
            mean: 0.0,
            m2: 0.0,
            min: None,
            max: None,
        }
    }

    /// Evaluates the absolute z-score of `value` against observations seen so far,
    /// returning `Some(z)` once at least `warmup_rows` observations have been recorded
    /// and standard deviation is strictly positive.
    #[must_use]
    pub fn z_score_against_current(&self, value: f64, warmup_rows: u64) -> Option<f64> {
        if self.count < warmup_rows || self.count < 2 {
            return None;
        }
        let std_dev = self.std_dev()?;
        if std_dev <= f64::EPSILON {
            return None;
        }
        Some(((value - self.mean) / std_dev).abs())
    }

    /// Incorporates a finite numeric observation into the running distribution.
    #[allow(clippy::cast_precision_loss)]
    pub fn update(&mut self, value: f64) {
        if !value.is_finite() {
            return;
        }
        self.count += 1;
        let delta = value - self.mean;
        self.mean += delta / (self.count as f64);
        let delta2 = value - self.mean;
        self.m2 += delta * delta2;

        self.min = Some(self.min.map_or(value, |cur| cur.min(value)));
        self.max = Some(self.max.map_or(value, |cur| cur.max(value)));
    }

    /// Number of finite numeric values observed.
    #[must_use]
    pub const fn count(&self) -> u64 {
        self.count
    }

    /// Sample mean, or `None` if no values were observed.
    #[must_use]
    pub const fn mean(&self) -> Option<f64> {
        if self.count == 0 {
            None
        } else {
            Some(self.mean)
        }
    }

    /// Unbiased sample standard deviation (`n - 1` denominator), or `None` when `count < 2`.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn std_dev(&self) -> Option<f64> {
        if self.count < 2 {
            None
        } else {
            Some((self.m2 / ((self.count - 1) as f64)).sqrt())
        }
    }

    /// Minimum observed value.
    #[must_use]
    pub const fn min(&self) -> Option<f64> {
        self.min
    }

    /// Maximum observed value.
    #[must_use]
    pub const fn max(&self) -> Option<f64> {
        self.max
    }
}

/// Outcome of inserting a field into [`BoundedUniqueTracker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UniqueOutcome {
    /// First time this fingerprint was observed.
    Unique,
    /// Fingerprint was already observed in an earlier row.
    Duplicate,
    /// Tracker reached its configured memory cap; uniqueness is no longer guaranteed.
    Saturated,
}

/// Memory-bounded uniqueness tracker storing 64-bit FNV-1a fingerprints of field bytes.
///
/// Using deterministic 64-bit fingerprints instead of owned `String` keys cuts heap
/// overhead to ~8–12 bytes per distinct entry and avoids OS-entropy dependencies on WASM.
#[derive(Debug, Clone)]
pub struct BoundedUniqueTracker {
    seen: HashSet<u64>,
    max_keys: usize,
    saturated: bool,
}

impl BoundedUniqueTracker {
    /// Creates a new tracker that stores at most `max_keys` distinct 64-bit fingerprints.
    #[must_use]
    pub fn new(max_keys: usize) -> Self {
        Self {
            seen: HashSet::new(),
            max_keys,
            saturated: false,
        }
    }

    /// Checks and records `bytes` against the bounded fingerprint set.
    pub fn observe(&mut self, bytes: &[u8]) -> UniqueOutcome {
        let hash = fnv1a_64(bytes);
        if self.seen.contains(&hash) {
            return UniqueOutcome::Duplicate;
        }
        if self.seen.len() >= self.max_keys {
            self.saturated = true;
            return UniqueOutcome::Saturated;
        }
        self.seen.insert(hash);
        UniqueOutcome::Unique
    }

    /// Returns `true` if the tracker hit `max_keys` and stopped recording new fingerprints.
    #[must_use]
    pub const fn is_saturated(&self) -> bool {
        self.saturated
    }

    /// Number of distinct fingerprints currently retained.
    #[must_use]
    pub fn len(&self) -> usize {
        self.seen.len()
    }

    /// Returns `true` if no fingerprints have been recorded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.seen.is_empty()
    }
}

/// Deterministic 64-bit FNV-1a hash over raw bytes.
#[inline]
#[must_use]
pub fn fnv1a_64(bytes: &[u8]) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0100_0000_01b3;
    let mut hash = OFFSET_BASIS;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::{BoundedUniqueTracker, UniqueOutcome, WelfordStats};

    #[test]
    fn welford_computes_accurate_mean_and_flags_extreme_outlier() {
        let mut stats = WelfordStats::new();
        for i in 0..50 {
            let val = if i % 2 == 0 { 99.0 } else { 101.0 };
            stats.update(val);
        }
        let mean = stats.mean().expect("mean present");
        let std_dev = stats.std_dev().expect("stddev present");
        assert!((mean - 100.0).abs() < 1e-9);
        assert!((std_dev - 1.010_152_544).abs() < 1e-6);

        let z = stats
            .z_score_against_current(500.0, 30)
            .expect("z-score computed after warmup");
        assert!(z > 100.0);
    }

    #[test]
    fn bounded_unique_tracker_detects_duplicates_and_caps_memory() {
        let mut tracker = BoundedUniqueTracker::new(2);
        assert_eq!(tracker.observe(b"id-1"), UniqueOutcome::Unique);
        assert_eq!(tracker.observe(b"id-2"), UniqueOutcome::Unique);
        assert_eq!(tracker.observe(b"id-1"), UniqueOutcome::Duplicate);
        assert!(!tracker.is_saturated());

        assert_eq!(tracker.observe(b"id-3"), UniqueOutcome::Saturated);
        assert!(tracker.is_saturated());
        assert_eq!(tracker.len(), 2);
        // Existing keys are still recognized as duplicates even after saturation
        assert_eq!(tracker.observe(b"id-2"), UniqueOutcome::Duplicate);
    }
}
