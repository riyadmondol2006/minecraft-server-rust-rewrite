//! Descriptive statistics over repeated measurements.

use serde::Serialize;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Summary {
    pub mean: f64,
    /// Sample standard deviation (n-1); `None` for a single sample.
    pub stddev: Option<f64>,
    pub min: f64,
    pub max: f64,
    pub n: usize,
}

/// Mean, sample stddev, min, max. Non-finite values are ignored; `None` when nothing is left.
pub fn summarize(v: &[f64]) -> Option<Summary> {
    let v: Vec<f64> = v.iter().copied().filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return None;
    }
    let n = v.len();
    let mean = v.iter().sum::<f64>() / n as f64;
    let stddev = (n > 1).then(|| (v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1) as f64).sqrt());
    let min = v.iter().copied().fold(f64::INFINITY, f64::min);
    let max = v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    Some(Summary { mean, stddev, min, max, n })
}

/// Relative improvement of Rust over Java, as a fraction. Positive = Rust better.
/// higher-is-better: (rust - java) / java; lower-is-better: (java - rust) / java.
pub fn improvement(java: f64, rust: f64, higher_is_better: bool) -> Option<f64> {
    if !java.is_finite() || !rust.is_finite() || java == 0.0 {
        return None;
    }
    Some(if higher_is_better { (rust - java) / java } else { (java - rust) / java })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_values() {
        let s = summarize(&[2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0]).unwrap();
        assert_eq!(s.mean, 5.0);
        assert!((s.stddev.unwrap() - 2.138089935).abs() < 1e-6);
        assert_eq!((s.min, s.max, s.n), (2.0, 9.0, 8));
        assert_eq!(summarize(&[3.0]).unwrap().stddev, None);
        assert!(summarize(&[f64::NAN]).is_none());
    }

    #[test]
    fn improvement_formulas() {
        // throughput 100 -> 150 = +50 %
        assert_eq!(improvement(100.0, 150.0, true), Some(0.5));
        // latency 100 -> 150 = -50 % (regression)
        assert_eq!(improvement(100.0, 150.0, false), Some(-0.5));
        // latency 100 -> 25 = +75 %
        assert_eq!(improvement(100.0, 25.0, false), Some(0.75));
        assert_eq!(improvement(0.0, 1.0, true), None);
    }
}
