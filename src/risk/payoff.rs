//! Worst and best result of an option structure at expiry, from its payoff alone.
//!
//! The profit is piecewise linear in the final price S, with kinks only at strikes:
//!   profit(S) = Σ qᵢ·mᵢ·max(±(S − Kᵢ), 0) + shares·(S − cost) − net premium,
//! so its extremes are at S = 0, at a strike, or at infinity, where the slope is
//! Σ calls qᵢ·mᵢ + shares. Hull 8e ch. 11 tabulates the same structures by hand.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Leg {
    pub strike: f64,
    pub is_call: bool,
    /// Contracts, negative when sold.
    pub quantity: f64,
    pub multiplier: f64,
    /// Premium per share, positive.
    pub price: f64,
    pub expiry: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Bounds {
    /// None when unlimited.
    pub max_profit: Option<f64>,
    /// Loss as a positive number (0 if it cannot lose); None when unlimited.
    pub max_loss: Option<f64>,
    pub break_evens: Vec<f64>,
    /// Loss if the price doubles or goes to zero, whichever is worse: ranks unlimited losses.
    pub stress_loss: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoundsRequest {
    pub legs: Vec<Leg>,
    #[serde(default)]
    pub shares: f64,
    #[serde(default)]
    pub share_cost: f64,
    /// Spot today; needed only for `stress_loss`.
    pub spot: f64,
}

pub fn profit(r: &BoundsRequest, s: f64) -> f64 {
    r.legs
        .iter()
        .map(|l| {
            let v = if l.is_call {
                s - l.strike
            } else {
                l.strike - s
            };
            l.quantity * l.multiplier * (v.max(0.0) - l.price)
        })
        .sum::<f64>()
        + r.shares * (s - r.share_cost)
}

pub fn bounds(r: &BoundsRequest) -> Result<Bounds, String> {
    let ok = |x: f64| x.is_finite();
    if r.legs.is_empty() {
        return Err("no legs".into());
    }
    for l in &r.legs {
        if !(ok(l.strike) && l.strike > 0.0 && ok(l.quantity) && l.quantity != 0.0)
            || !(ok(l.multiplier) && l.multiplier > 0.0 && ok(l.price) && l.price >= 0.0)
        {
            return Err("a leg needs a positive strike, a quantity and a price".into());
        }
        if l.expiry != r.legs[0].expiry {
            return Err("legs with different expiries have no single payoff".into());
        }
    }
    if !(ok(r.shares) && ok(r.share_cost) && ok(r.spot) && r.spot > 0.0) {
        return Err("shares, their cost and the spot must be finite".into());
    }
    let mut x: Vec<f64> = r.legs.iter().map(|l| l.strike).collect();
    x.push(0.0);
    x.sort_by(f64::total_cmp);
    x.dedup();
    let y: Vec<f64> = x.iter().map(|s| profit(r, *s)).collect();
    let slope: f64 = r.shares
        + r.legs
            .iter()
            .filter(|l| l.is_call)
            .map(|l| l.quantity * l.multiplier)
            .sum::<f64>();
    let hi = y.iter().copied().fold(f64::MIN, f64::max);
    let lo = y.iter().copied().fold(f64::MAX, f64::min);
    let mut be = Vec::new();
    for i in 0..x.len() {
        if y[i] == 0.0 {
            be.push(x[i]);
        } else if i + 1 < x.len() && y[i] * y[i + 1] < 0.0 {
            be.push(x[i] - y[i] * (x[i + 1] - x[i]) / (y[i + 1] - y[i]));
        }
    }
    let (xl, yl) = (x[x.len() - 1], y[y.len() - 1]);
    if yl * slope < 0.0 {
        be.push(xl - yl / slope);
    }
    let flat = 1e-9;
    let stress = profit(r, 0.0).min(profit(r, 2.0 * r.spot)).min(lo);
    Ok(Bounds {
        max_profit: (slope <= flat).then_some(hi),
        max_loss: (slope >= -flat).then_some((-lo).max(0.0)),
        break_evens: be,
        stress_loss: (-stress).max(0.0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leg(q: f64, k: f64, call: bool, p: f64) -> Leg {
        Leg {
            strike: k,
            is_call: call,
            quantity: q,
            multiplier: 1.0,
            price: p,
            expiry: "e".into(),
        }
    }
    fn b(legs: Vec<Leg>) -> Bounds {
        bounds(&BoundsRequest {
            legs,
            shares: 0.0,
            share_cost: 0.0,
            spot: 70.0,
        })
        .unwrap()
    }

    /// Hull 8e pp. 239, 243 and 247, per share.
    #[test]
    fn hull_chapter_11() {
        let x = b(vec![leg(1.0, 30.0, true, 3.0), leg(-1.0, 35.0, true, 1.0)]);
        assert_eq!(
            (x.max_profit, x.max_loss, x.break_evens),
            (Some(3.0), Some(2.0), vec![32.0])
        );
        let x = b(vec![
            leg(1.0, 55.0, true, 10.0),
            leg(-2.0, 60.0, true, 7.0),
            leg(1.0, 65.0, true, 5.0),
        ]);
        assert_eq!(
            (x.max_profit, x.max_loss, x.break_evens),
            (Some(4.0), Some(1.0), vec![56.0, 64.0])
        );
        let r = BoundsRequest {
            legs: vec![leg(1.0, 70.0, true, 4.0), leg(1.0, 70.0, false, 3.0)],
            shares: 0.0,
            share_cost: 0.0,
            spot: 69.0,
        };
        assert_eq!((profit(&r, 70.0), profit(&r, 90.0)), (-7.0, 13.0));
        let x = bounds(&r).unwrap();
        assert_eq!(
            (x.max_profit, x.max_loss, x.break_evens),
            (None, Some(7.0), vec![63.0, 77.0])
        );
    }

    #[test]
    fn a_short_straddle_is_unlimited_and_has_a_stress_loss() {
        let x = b(vec![
            leg(-1.0, 70.0, true, 4.0),
            leg(-1.0, 70.0, false, 3.0),
        ]);
        assert_eq!(
            (x.max_profit, x.max_loss, x.stress_loss),
            (Some(7.0), None, 63.0)
        );
    }

    #[test]
    fn covered_call_loses_the_share_not_nothing() {
        let r = BoundsRequest {
            legs: vec![leg(-1.0, 105.0, true, 2.0)],
            shares: 1.0,
            share_cost: 100.0,
            spot: 100.0,
        };
        let x = bounds(&r).unwrap();
        assert_eq!((x.max_profit, x.max_loss), (Some(7.0), Some(98.0)));
    }

    #[test]
    fn no_final_price_beats_the_stated_bounds() {
        let mut z = 7u64;
        let mut rnd = |n: u64| {
            z = z
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (z >> 33) % n
        };
        for _ in 0..2000 {
            let legs: Vec<Leg> = (0..1 + rnd(4))
                .map(|_| {
                    let q = [-2.0, -1.0, 1.0, 2.0][rnd(4) as usize];
                    leg(q, 50.0 + rnd(100) as f64, rnd(2) == 0, rnd(20) as f64)
                })
                .collect();
            let r = BoundsRequest {
                legs,
                shares: rnd(3) as f64 - 1.0,
                share_cost: 90.0,
                spot: 100.0,
            };
            let x = bounds(&r).unwrap();
            for s in 0..400 {
                let p = profit(&r, s as f64);
                assert!(x.max_loss.is_none_or(|l| p >= -l - 1e-9), "{r:?} at {s}");
                assert!(x.max_profit.is_none_or(|h| p <= h + 1e-9), "{r:?} at {s}");
            }
            assert!(x.break_evens.iter().all(|s| profit(&r, *s).abs() < 1e-6));
        }
    }

    #[test]
    fn unusable_legs_are_refused() {
        let mut two = vec![leg(1.0, 50.0, true, 1.0), leg(1.0, 55.0, true, 1.0)];
        two[1].expiry = "f".into();
        for legs in [
            vec![],
            two,
            vec![leg(1.0, 0.0, true, 1.0)],
            vec![leg(1.0, 5.0, true, f64::NAN)],
        ] {
            assert!(bounds(&BoundsRequest {
                legs,
                shares: 0.0,
                share_cost: 0.0,
                spot: 1.0
            })
            .is_err());
        }
    }
}
