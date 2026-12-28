//! Summaries of timings, for the performance lab and the test hook's
//! `bench` command. Nothing here runs in an ordinary copy of Tiddy.

use std::time::Duration;

/// Timings of one thing, taken over and over.
#[derive(Debug, Clone, Default)]
pub struct Samples {
    micros: Vec<f64>,
}

impl Samples {
    pub fn add(&mut self, took: Duration) {
        self.micros.push(took.as_secs_f64() * 1e6);
    }

    pub fn len(&self) -> usize {
        self.micros.len()
    }

    pub fn is_empty(&self) -> bool {
        self.micros.is_empty()
    }

    /// The value that `percent` of the samples do not exceed (nearest rank),
    /// in microseconds. Zero when there are none.
    pub fn percentile(&self, percent: f64) -> f64 {
        let mut sorted = self.micros.clone();
        sorted.sort_by(f64::total_cmp);
        let rank = (percent / 100.0 * sorted.len() as f64).ceil() as usize;
        sorted
            .get(rank.clamp(1, sorted.len().max(1)) - 1)
            .copied()
            .unwrap_or(0.0)
    }

    /// `name  n  median  p95  p99  max`, the times in microseconds.
    pub fn line(&self, name: &str) -> String {
        format!(
            "{name:<34} n={:<6} median={:>10.1} p95={:>10.1} p99={:>10.1} max={:>10.1} us",
            self.len(),
            self.percentile(50.0),
            self.percentile(95.0),
            self.percentile(99.0),
            self.percentile(100.0),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_are_taken_by_nearest_rank() {
        let mut samples = Samples::default();
        for micros in (1..=100).rev() {
            samples.add(Duration::from_micros(micros));
        }
        assert_eq!(samples.percentile(50.0).round(), 50.0);
        assert_eq!(samples.percentile(95.0).round(), 95.0);
        assert_eq!(samples.percentile(99.0).round(), 99.0);
        assert_eq!(samples.percentile(100.0).round(), 100.0);
    }

    #[test]
    fn no_samples_give_zero() {
        assert!(Samples::default().is_empty());
        assert_eq!(Samples::default().percentile(99.0), 0.0);
    }
}
