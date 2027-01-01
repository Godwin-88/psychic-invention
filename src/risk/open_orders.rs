//! Orders on their way, as the limits must see them.
//!
//! An accepted order is a promise the book may have to keep, and nobody knows which of
//! them will fill. So each limit is checked at the worst combination: an open order counts
//! as filled where that raises the figure and as not filled where it would lower it. A
//! resting sale therefore gives no room for a purchase. The legs of one package fill
//! together and form one unit.
//!
//! For figures that add up (exposure, delta, vega, gamma) the worst combination is exact:
//! add every unit that pushes up, or every unit that pushes down. VaR does not add up. As
//! a function of what fills it is convex (the parametric part is a norm; expected
//! shortfall is convex, Artzner et al. 1999), so its maximum is at a corner, where every
//! unit is either filled or not. `worst` looks for that corner by switching one unit at a
//! time from four starting points until nothing raises it further.

use std::collections::BTreeMap;

use super::gateway::{instrument_exposure, Exposure};
use super::types::*;

/// One symbol's part of a unit.
pub struct Part<'a> {
    pub inst: &'a Instrument,
    pub qty: f64,
    pub exp: Exposure,
}

pub struct Unit<'a> {
    pub parts: Vec<Part<'a>>,
}

#[derive(Default)]
pub struct OpenBook<'a> {
    pub units: Vec<Unit<'a>>,
    /// Symbols without a usable price.
    pub missing: Vec<&'a str>,
}

impl<'a> OpenBook<'a> {
    pub fn new(
        orders: &'a [OpenOrder],
        quotes: &BTreeMap<String, Quote>,
        limits: &RiskLimits,
        today: i64,
        rules: u32,
    ) -> Self {
        let mut by_unit: BTreeMap<&str, Vec<Part>> = BTreeMap::new();
        let mut missing = Vec::new();
        for o in orders {
            let ok = o.quantity.is_finite() && o.quantity >= 0.0;
            let exp = instrument_exposure(&o.instrument, quotes, limits, today, rules);
            let (Some(mut exp), true) = (exp, ok) else {
                missing.push(o.instrument.symbol.as_str());
                continue;
            };
            // What it would cost: its limit, else the far side of the quote.
            let q = &quotes[&o.instrument.symbol];
            let far = match o.side {
                Side::Buy => q.ask,
                Side::Sell => q.bid,
            };
            let px = [o.limit_price.unwrap_or(0.0), far]
                .into_iter()
                .find(|p| p.is_finite() && *p > 0.0)
                .unwrap_or(exp.price);
            exp.price = px;
            if o.instrument.option.is_none() {
                exp.dollar_delta = px;
            }
            by_unit
                .entry(o.package.as_deref().unwrap_or(&o.client_order_id))
                .or_default()
                .push(Part {
                    inst: &o.instrument,
                    qty: o.signed_qty(),
                    exp,
                });
        }
        missing.sort_unstable();
        missing.dedup();
        OpenBook {
            units: by_unit.into_values().map(|parts| Unit { parts }).collect(),
            missing,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.units.is_empty() && self.missing.is_empty()
    }

    fn parts(&self) -> impl Iterator<Item = &Part<'a>> {
        self.units.iter().flat_map(|u| u.parts.iter())
    }

    /// (units still to be sold as a negative number, units still to be bought) of `sym`.
    pub fn quantity(&self, sym: &str) -> (f64, f64) {
        self.parts()
            .filter(|p| p.inst.symbol == sym)
            .fold((0.0, 0.0), |(s, b), p| {
                (s + p.qty.min(0.0), b + p.qty.max(0.0))
            })
    }

    /// Largest |value| of `sym` that can result from a position worth `value`.
    pub fn notional(&self, sym: &str, value: f64) -> f64 {
        let (lo, hi) = range(
            self.parts()
                .filter(|p| p.inst.symbol == sym)
                .map(|p| p.qty * p.exp.price * p.inst.multiplier()),
        );
        (value + hi).abs().max((value + lo).abs())
    }

    /// Every open instrument, one entry per symbol.
    pub fn instruments(&self) -> BTreeMap<&'a str, (&'a Instrument, Exposure)> {
        self.parts()
            .map(|p| (p.inst.symbol.as_str(), (p.inst, p.exp)))
            .collect()
    }

    /// How far all units together can push a figure that adds up: (down ≤ 0, up ≥ 0).
    pub fn push(&self, of: impl Fn(&Part) -> f64) -> (f64, f64) {
        range(self.units.iter().map(|u| u.parts.iter().map(&of).sum()))
    }

    /// Largest value of `f` over what can fill, starting from the given Δ and Γ by underlying.
    pub fn worst<T>(
        &self,
        delta: &BTreeMap<String, f64>,
        gamma: &BTreeMap<String, f64>,
        f: impl Fn(&BTreeMap<String, f64>, &BTreeMap<String, f64>) -> (f64, T),
    ) -> (f64, T) {
        let n = self.units.len();
        let at = |on: &[bool]| {
            let (mut d, mut g) = (delta.clone(), gamma.clone());
            for (u, _) in self.units.iter().zip(on).filter(|(_, x)| **x) {
                for p in u
                    .parts
                    .iter()
                    .filter(|p| p.inst.asset_class != AssetClass::Event)
                {
                    let und = p.inst.underlying().to_string();
                    *d.entry(und.clone()).or_default() += p.qty * p.exp.dollar_delta;
                    *g.entry(und).or_default() += p.qty * p.exp.dollar_gamma;
                }
            }
            f(&d, &g)
        };
        let mut best = at(&vec![false; n]);
        if n == 0 {
            return best;
        }
        let push: Vec<f64> = self
            .units
            .iter()
            .map(|u| u.parts.iter().map(|p| p.qty * p.exp.dollar_delta).sum())
            .collect();
        let starts: [Vec<bool>; 4] = [
            vec![false; n],
            vec![true; n],
            push.iter().map(|x| *x > 0.0).collect(),
            push.iter().map(|x| *x < 0.0).collect(),
        ];
        for mut on in starts {
            let mut here = at(&on);
            for _ in 0..8 {
                let mut moved = false;
                for i in 0..n {
                    on[i] = !on[i];
                    let next = at(&on);
                    if next.0 > here.0 {
                        here = next;
                        moved = true;
                    } else {
                        on[i] = !on[i];
                    }
                }
                if !moved {
                    break;
                }
            }
            if here.0 > best.0 {
                best = here;
            }
        }
        best
    }
}

fn range(xs: impl Iterator<Item = f64>) -> (f64, f64) {
    xs.fold((0.0, 0.0), |(lo, hi), x| (lo + x.min(0.0), hi + x.max(0.0)))
}

/// Largest absolute value of `x` once it can move by (down, up).
pub fn worst_abs(x: f64, (down, up): (f64, f64)) -> f64 {
    (x + down).abs().max((x + up).abs())
}
