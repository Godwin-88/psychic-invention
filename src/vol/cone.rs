//! What volatility has been over windows of one length, and what a coming event is worth (plan SR2, SR5).

use super::garch::YEAR;
use super::optim::quantile;

/// Smallest, 25%, 50%, 75% and largest annual volatility over `h` sessions in the given daily returns. Overlapping
/// windows understate the spread; Hodges and Tompkins (2002): variance × m = 1/(1 − h/n + (h² − 1)/(3n²)), n windows.
pub fn cone(returns: &[f64], h: usize) -> Option<[f64; 5]> {
    if h < 2 || returns.len() < 2 * h {
        return None;
    }
    let n = returns.len() - h + 1;
    let m = overlap(h, n);
    let mut v: Vec<f64> = returns.windows(h).map(|w| {
        let mean = w.iter().sum::<f64>() / h as f64;
        (YEAR * m * w.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (h - 1) as f64).sqrt()
    }).collect();
    v.sort_by(f64::total_cmp);
    Some([0.0, 0.25, 0.5, 0.75, 1.0].map(|p| quantile(&v, p)))
}

pub fn overlap(h: usize, n: usize) -> f64 {
    let (h, n) = (h as f64, n as f64);
    1.0 / (1.0 - h / n + (h * h - 1.0) / (3.0 * n * n))
}

/// Sinclair, *Volatility Trading*: two expiries after the event, volatilities at the money s1 (t1 years) and s2 (t2).
/// Returns (volatility between them, standard deviation of the event, expected absolute move). The event's variance is
/// None when it comes out negative: no event is priced.
pub fn event(s1: f64, t1: f64, s2: f64, t2: f64) -> Result<(Option<f64>, Option<f64>, Option<f64>), String> {
    if !(s1 > 0.0 && s2 > 0.0 && t1 > 0.0 && t2 > t1 && s1.is_finite() && s2.is_finite() && t2.is_finite()) {
        return Err("two volatilities and 0 < t1 < t2 are needed".into());
    }
    let between = (s2 * s2 * t2 - s1 * s1 * t1) / (t2 - t1);
    let e = (s1 * s1 - s2 * s2) * t1 * t2 / (t2 - t1);
    let sd = (e > 0.0).then(|| e.sqrt());
    Ok(((between >= 0.0).then(|| between.sqrt()), sd, sd.map(|s| s * (2.0 / std::f64::consts::PI).sqrt())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_factor_of_the_plan() {
        // 1,006 days and windows of 60: 947 windows
        assert!((overlap(60, 1006 - 60 + 1) - 1.066).abs() < 5e-4);
    }

    #[test]
    fn a_steady_series_has_a_flat_cone() {
        let r: Vec<f64> = (0..500).map(|i| if i % 2 == 0 { 0.01 } else { -0.01 }).collect();
        let c = cone(&r, 20).unwrap();
        assert!((c[4] - c[0]).abs() < 1e-12 && c[2] > 0.158);
        assert!(cone(&r[..30], 20).is_none());
    }

    #[test]
    fn the_event_of_the_plan() {
        let (f, s, m) = event(0.45, 18.0 / 365.0, 0.35, 46.0 / 365.0).unwrap();
        assert!((f.unwrap() - 0.267).abs() < 5e-4 && (s.unwrap() - 0.0805).abs() < 5e-5 && (m.unwrap() - 0.064).abs() < 5e-4);
        // no event in a rising term structure; the two totals are returned exactly
        assert_eq!(event(0.2, 0.1, 0.25, 0.3).unwrap().1, None);
        assert!(event(0.2, 0.3, 0.2, 0.1).is_err());
    }
}
