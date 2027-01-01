//! Losses at today's volatility: filtered historical simulation (GraphAlpha plan TFR1, HR2).
//!
//! Each past return is rescaled from the volatility of its day to today's before it is ranked,
//! r*ᵢ = rᵢ·σₙ/σᵢ (Hull & White 1998; Hull, *Options, Futures and Other Derivatives*, 22.8 and p. 490 note 14).
//! The filter reacts within days and counts a fall four times a rise, because equity volatility rises after
//! falls (the leverage effect; Glosten, Jagannathan & Runkle 1993):
//!
//!   σ²ᵢ₊₁ = 0.90·σ²ᵢ + 0.10·g·rᵢ²,   g = 1.6 for a fall, 0.4 for a rise,   σ²₀ = the mean square of 50 days.
//!
//! Each name has its own filter. Scaled name by name, six real books over 20 years broke their 99% VaR on
//! 0.8 to 1.1% of days without clusters; scaling the book's own profit left clusters in one of them.
//!
//! VaR₉₉ says where the bad days start; ES₉₇.₅, the mean of the worst 2.5%, says how bad they are. For normal
//! returns they are 2.326σ and 2.338σ, so one limit serves both.

use std::collections::BTreeMap;

pub const LAMBDA: f64 = 0.90;
pub const FALL: f64 = 1.6;
pub const SEED_DAYS: usize = 50;
pub const ES_LEVEL: f64 = 0.975;

/// Daily volatility of each day, known the evening before, and of the day after the last.
pub fn filter(returns: &[f64]) -> Result<Vec<f64>, String> {
    if returns.len() < SEED_DAYS {
        return Err(format!("{} returns, {SEED_DAYS} needed", returns.len()));
    }
    if returns.iter().any(|x| !x.is_finite()) {
        return Err("a return is missing or not a number".into());
    }
    let mut v = returns[..SEED_DAYS].iter().map(|r| r * r).sum::<f64>() / SEED_DAYS as f64;
    let mut out = Vec::with_capacity(returns.len() + 1);
    for r in returns {
        if v <= 0.0 {
            return Err("the price did not move for 50 days".into());
        }
        out.push(v.sqrt());
        let g = if *r < 0.0 { FALL } else { 2.0 - FALL };
        v = LAMBDA * v + (1.0 - LAMBDA) * g * r * r;
    }
    out.push(v.sqrt());
    Ok(out)
}

/// The returns as they would be at today's volatility.
pub fn rescale(returns: &[f64]) -> Result<Vec<f64>, String> {
    let s = filter(returns)?;
    let now = s[returns.len()];
    Ok(returns.iter().zip(&s).map(|(r, x)| r * now / x).collect())
}

/// Daily volatility to measure today's shocks with: the larger of the filter's and the sample's.
pub fn today(returns: &[f64]) -> Result<f64, String> {
    let now = *filter(returns)?.last().unwrap();
    let n = returns.len() as f64;
    Ok(now.max((returns.iter().map(|r| r * r).sum::<f64>() / n).sqrt()))
}

/// (VaR at `confidence`, ES at `es_level`) of a list of losses, both at least zero.
/// VaR is the k-th worst, k = ⌈(1 − c)·n⌉; ES is the mean of the k worst at its own level.
pub fn var_es(losses: &mut [f64], confidence: f64, es_level: f64) -> (f64, f64) {
    if losses.is_empty() {
        return (0.0, 0.0);
    }
    losses.sort_by(|a, b| b.total_cmp(a));
    let n = losses.len();
    let k = |c: f64| (((1.0 - c) * n as f64 - 1e-9).ceil() as usize).clamp(1, n);
    let (a, b) = (k(confidence), k(es_level));
    (losses[a - 1].max(0.0), (losses[..b].iter().sum::<f64>() / b as f64).max(0.0))
}

/// (VaR, ES₉₇.₅) of a book of $-delta and $-gamma by underlying, at today's volatility; None when a name
/// has no usable history.
pub fn book(
    delta: &BTreeMap<String, f64>,
    gamma: &BTreeMap<String, f64>,
    scaled: &BTreeMap<String, Vec<f64>>,
    confidence: f64,
) -> Option<(f64, f64)> {
    let at = |m: &BTreeMap<String, f64>, k: &str| m.get(k).copied().unwrap_or(0.0);
    let mut names: Vec<&String> = delta.keys().chain(gamma.keys()).collect();
    names.sort_unstable();
    names.dedup();
    names.retain(|k| at(delta, k) != 0.0 || at(gamma, k) != 0.0);
    if names.is_empty() {
        return Some((0.0, 0.0));
    }
    let rows: Vec<(&Vec<f64>, f64, f64)> =
        names.iter().map(|k| Some((scaled.get(*k)?, at(delta, k), at(gamma, k)))).collect::<Option<_>>()?;
    let n = rows.iter().map(|r| r.0.len()).min()?;
    if n < super::stats::MIN_HS_HISTORY {
        return None;
    }
    let mut loss: Vec<f64> = (0..n)
        .map(|t| -rows.iter().map(|(r, d, g)| { let x = r[r.len() - n + t]; d * x + g * (x / 0.01).powi(2) }).sum::<f64>())
        .collect();
    Some(var_es(&mut loss, confidence, ES_LEVEL))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_losses_give_one_number_for_both() {
        // Exact normal quantiles as the sample: VaR₉₉ = 2.326σ, ES₉₇.₅ = φ(z)/0.025 = 2.338σ.
        let n = 200_000;
        let mut l: Vec<f64> = (0..n).map(|i| super::super::stats::norm_ppf((i as f64 + 0.5) / n as f64)).collect();
        let (v, e) = var_es(&mut l, 0.99, ES_LEVEL);
        assert!((v - 2.3263).abs() < 1e-3 && (e - 2.3378).abs() < 1e-3, "{v} {e}");
        let (v, e) = var_es(&mut l, 0.99, 0.99);
        assert!(e >= v);
    }

    #[test]
    fn a_fall_counts_four_times_a_rise_and_a_flat_price_is_refused() {
        let mut r: Vec<f64> = (0..60).map(|i| if i % 2 == 0 { 0.01 } else { -0.01 }).collect();
        let base = filter(&r).unwrap()[60].powi(2);
        r.push(-0.05);
        let down = filter(&r).unwrap()[61].powi(2) - LAMBDA * base;
        *r.last_mut().unwrap() = 0.05;
        let up = filter(&r).unwrap()[61].powi(2) - LAMBDA * base;
        assert!((down / up - 4.0).abs() < 1e-9 && (down - 0.1 * 1.6 * 0.0025).abs() < 1e-15);
        assert!(filter(&[0.0; 100]).is_err() && filter(&[0.01; 20]).is_err());
        r[3] = f64::NAN;
        assert!(rescale(&r).is_err());
    }

    #[test]
    fn a_calm_past_is_scaled_up_to_a_wild_present() {
        let r: Vec<f64> = (0..300).map(|i| (if i < 250 { 0.005 } else { 0.03 }) * if i % 2 == 0 { 1.0 } else { -1.0 }).collect();
        let s = rescale(&r).unwrap();
        assert!(s[100].abs() > 4.0 * r[100].abs() && (s[299].abs() / r[299].abs() - 1.0).abs() < 0.1);
        let one = |r: &[f64]| BTreeMap::from([("A".to_string(), r.to_vec())]);
        let d = BTreeMap::from([("A".to_string(), 1e6)]);
        let (now, _) = book(&d, &BTreeMap::new(), &one(&s), 0.99).unwrap();
        assert!(now > 29_000.0);
        assert!(book(&d, &BTreeMap::new(), &BTreeMap::new(), 0.99).is_none());
    }
}
