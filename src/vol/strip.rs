//! Implied variance from a whole chain, without a model (GraphAlpha plan GR2).
//!
//! Gatheral, *The Volatility Surface*, (11.16), the published VIX rule: σ² = (2/T) Σ ΔK/K² e^(rT) Q(K) − (1/T)(F/K₀ − 1)².
//! Q is the out-of-the-money midpoint (the mean of call and put at K₀, the strike at or below F), ΔK half the gap
//! between the neighbours. Going outwards, two strikes in a row without a bid end the strip: nothing is extrapolated.
//! Total variance is interpolated to the wanted date between two expiries. T is in years.

use serde::Deserialize;

const SIDE: usize = 10;

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Quote {
    pub strike: f64,
    /// Bid and ask of the call and of the put; 0 for no bid.
    pub call: (f64, f64),
    pub put: (f64, f64),
}

#[derive(Debug, Clone, Deserialize)]
pub struct Expiry {
    pub tau: f64,
    pub rate: f64,
    pub forward: f64,
    pub quotes: Vec<Quote>,
}

fn mid(q: (f64, f64)) -> Option<f64> {
    (q.0 > 0.0 && q.1 >= q.0 && q.1.is_finite()).then(|| 0.5 * (q.0 + q.1))
}

fn outwards<'a>(it: impl Iterator<Item = &'a Quote>, side: fn(&Quote) -> (f64, f64)) -> Vec<(f64, f64)> {
    let (mut out, mut empty) = (vec![], 0);
    for q in it {
        match mid(side(q)) {
            Some(m) => { out.push((q.strike, m)); empty = 0; }
            None => { empty += 1; if empty == 2 { break; } }
        }
    }
    out
}

/// Annual implied variance of one expiry.
pub fn variance(e: &Expiry) -> Result<f64, String> {
    if !(e.tau > 0.0 && e.forward > 0.0 && e.rate.is_finite() && e.tau.is_finite() && e.forward.is_finite()) {
        return Err("a time and a forward above 0 are needed".into());
    }
    let mut q: Vec<Quote> = e.quotes.iter().copied().filter(|q| q.strike.is_finite() && q.strike > 0.0).collect();
    q.sort_by(|a, b| a.strike.total_cmp(&b.strike));
    q.dedup_by(|a, b| a.strike == b.strike);
    let i0 = q.iter().rposition(|x| x.strike <= e.forward).ok_or("no strike at or below the forward")?;
    let k0 = q[i0].strike;
    if e.forward / k0 - 1.0 > 0.02 {
        return Err("no strike within 2% of the forward".into());
    }
    let middle = match (mid(q[i0].call), mid(q[i0].put)) {
        (Some(c), Some(p)) => 0.5 * (c + p),
        _ => return Err("the strike at the forward has no two-sided quote".into()),
    };
    let mut row = outwards(q[..i0].iter().rev(), |x| x.put);
    let up = outwards(q[i0 + 1..].iter(), |x| x.call);
    if row.len() < SIDE || up.len() < SIDE {
        return Err(format!("{} strikes below and {} above the forward have a bid; {SIDE} a side are needed", row.len(), up.len()));
    }
    row.reverse();
    row.push((k0, middle));
    row.extend(up);
    let n = row.len();
    let sum: f64 = (0..n).map(|i| {
        let gap = match i {
            0 => row[1].0 - row[0].0,
            _ if i == n - 1 => row[i].0 - row[i - 1].0,
            _ => 0.5 * (row[i + 1].0 - row[i - 1].0),
        };
        gap / (row[i].0 * row[i].0) * row[i].1
    }).sum();
    let v = (2.0 * (e.rate * e.tau).exp() * sum - (e.forward / k0 - 1.0).powi(2)) / e.tau;
    if v > 0.0 && v.is_finite() { Ok(v) } else { Err("the strip gives no positive variance".into()) }
}

/// Annual volatility for `tau` years, from the nearest usable expiries before and after it.
pub fn index(expiries: &[Expiry], tau: f64) -> Result<f64, String> {
    let mut ok = vec![];
    let mut why = String::from("no expiry");
    for e in expiries {
        match variance(e) {
            Ok(v) => ok.push((e.tau, v * e.tau)),
            Err(x) => why = x,
        }
    }
    ok.sort_by(|a, b| a.0.total_cmp(&b.0));
    if let Some(x) = ok.iter().find(|x| (x.0 - tau).abs() < 1e-9) {
        return Ok((x.1 / tau).sqrt());
    }
    let near = ok.iter().rev().find(|x| x.0 < tau);
    let far = ok.iter().find(|x| x.0 > tau);
    match (near, far) {
        (Some(a), Some(b)) => Ok(((a.1 + (tau - a.0) / (b.0 - a.0) * (b.1 - a.1)) / tau).sqrt()),
        _ => Err(format!("no usable expiry on both sides of the date ({why})")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use statrs::distribution::{ContinuousCDF, Normal};

    fn quote(f: f64, k: f64, s: f64, t: f64, r: f64) -> Quote {
        let n = Normal::new(0.0, 1.0).unwrap();
        let sd = s * t.sqrt();
        let d = (f / k).ln() / sd + 0.5 * sd;
        let c = (-r * t).exp() * (f * n.cdf(d) - k * n.cdf(d - sd));
        let p = (-r * t).exp() * (k * n.cdf(sd - d) - f * n.cdf(-d));
        Quote { strike: k, call: (c, c), put: (p, p) }
    }

    fn flat(t: f64, s: f64) -> Expiry {
        spaced(t, s, 1.0)
    }

    fn spaced(t: f64, s: f64, gap: f64) -> Expiry {
        let n = (210.0 / gap) as usize;
        Expiry { tau: t, rate: 0.04, forward: 100.3, quotes: (0..=n).map(|i| quote(100.3, 40.0 + gap * i as f64, s, t, 0.04)).collect() }
    }

    #[test]
    fn flat_volatility_is_returned() {
        // The only error is that of strikes a distance apart: ΔK²/(6F²T), so a quarter of it at half the distance.
        for t in [1.0 / 12.0, 0.25, 1.0] {
            for gap in [1.0, 0.5] {
                let v = variance(&spaced(t, 0.2, gap)).unwrap();
                let due = gap * gap / (6.0 * 100.3 * 100.3 * t);
                assert!((v - 0.04 - due).abs() < 0.05 * due, "{t} {gap} {v} {due}");
            }
        }
    }

    #[test]
    fn a_smile_gives_the_level_and_the_curvature_and_not_the_skew() {
        // Gatheral (11.5): σ²(z) = σ₀² + αz + βz², z = d₂, gives E[σ²] = σ₀² + β.
        for (alpha, beta) in [(0.0, 0.004), (0.006, 0.0), (0.006, 0.004)] {
            let t = 0.25;
            let quotes: Vec<Quote> = (0..=1200).map(|i| {
                let z = 6.0 - i as f64 * 0.01;
                let w = (0.04 + alpha * z + beta * z * z) * t;
                quote(100.0, 100.0 * (-(z + 0.5 * w.sqrt()) * w.sqrt()).exp(), (w / t).sqrt(), t, 0.0)
            }).collect();
            let v = variance(&Expiry { tau: t, rate: 0.0, forward: 100.0, quotes }).unwrap();
            assert!((v - 0.04 - beta).abs() < 5e-5, "{alpha} {beta} {v}");
        }
    }

    #[test]
    fn dates_between_and_missing_quotes() {
        // total variance is linear: 20% at .05 and 30% at .15 give √((.002 + .0135)/2 / .1) at .1
        let v = index(&[flat(0.15, 0.3), flat(0.05, 0.2)], 0.1).unwrap();
        assert!((v - f64::sqrt(0.0775)).abs() < 2e-3, "{v}");
        assert!(index(&[flat(0.15, 0.3)], 0.1).is_err());
        let mut e = flat(0.25, 0.2);
        for q in e.quotes.iter_mut().filter(|q| q.strike == 92.0 || q.strike == 91.0) {
            q.put.0 = 0.0;
        }
        assert!(variance(&e).unwrap_err().contains("7 strikes below"));
        e = flat(0.25, 0.2);
        e.quotes.retain(|q| q.strike < 97.0 || q.strike > 104.0);
        assert!(variance(&e).unwrap_err().contains("2%"));
    }
}
