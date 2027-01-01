//! Where a book stands at the extremes: Taleb, *Dynamic Hedging* ch. 13 ("topography").
//!
//! Net Greeks say nothing about a crash or a doubling. There every option is either
//! worthless or a unit of stock, so per underlying
//!
//!   up   = shares + Σ call contracts × multiplier,
//!   down = shares − Σ put contracts × multiplier      (all quantities signed).
//!
//! `up < 0` with net short calls is an unlimited loss. The dollar figures are intrinsic
//! values at −50% and +100% less today's prices: what the position would be worth at
//! expiry there, without a model.

use super::types::{AssetClass, Instrument, Quote, Right};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Extremes {
    /// Shares held after a very large rise and a very large fall.
    pub up: f64,
    pub down: f64,
    /// Net call contracts × multiplier.
    pub calls: f64,
    /// P&L at expiry at −50% and +100%; None if a price is missing.
    pub pnl_half: Option<f64>,
    pub pnl_double: Option<f64>,
}

pub fn extremes<'a>(
    book: impl IntoIterator<Item = (&'a Instrument, f64)>,
    quotes: &BTreeMap<String, Quote>,
) -> BTreeMap<String, Extremes> {
    let mut out: BTreeMap<String, Extremes> = BTreeMap::new();
    let price = |sym: &str| {
        quotes
            .get(sym)
            .map(|q| q.mid())
            .filter(|p| p.is_finite() && *p > 0.0)
    };
    for (inst, qty) in book {
        if inst.asset_class == AssetClass::Event || qty == 0.0 {
            continue;
        }
        let e = out
            .entry(inst.underlying().to_string())
            .or_insert(Extremes {
                pnl_half: Some(0.0),
                pnl_double: Some(0.0),
                ..Default::default()
            });
        let units = qty * inst.multiplier();
        let spot = price(inst.underlying());
        let now = price(&inst.symbol);
        let value = |s: f64| match &inst.option {
            None => s,
            Some(o) if o.right == Right::Call => (s - o.strike).max(0.0),
            Some(o) => (o.strike - s).max(0.0),
        };
        match &inst.option {
            None => {
                e.up += units;
                e.down += units;
            }
            Some(o) if o.right == Right::Call => {
                e.up += units;
                e.calls += units;
            }
            Some(_) => e.down -= units,
        }
        let pnl = |mult: f64| Some(units * (value(spot? * mult) - now?));
        e.pnl_half = e.pnl_half.zip(pnl(0.5)).map(|(a, b)| a + b);
        e.pnl_double = e.pnl_double.zip(pnl(2.0)).map(|(a, b)| a + b);
    }
    out
}

/// The most the options on each underlying can lose at expiry beyond what its shares alone can lose, without a
/// model (GraphAlpha plan TFR5). No figure of volatility enters, and no underlying offsets another.
///
/// The profit is a piecewise linear function of the price: its lowest point is at zero, at a strike, or, with more calls
/// sold than covered, without limit; then the price at twice today's (or the highest strike) is charged. An option that
/// expires before a short one on the same side protects nothing and counts as lost. None: a price is missing.
pub fn option_loss<'a>(
    book: impl IntoIterator<Item = (&'a Instrument, f64)>,
    quotes: &BTreeMap<String, Quote>,
) -> BTreeMap<String, Option<f64>> {
    let mut by: BTreeMap<&str, Vec<(&Instrument, f64)>> = BTreeMap::new();
    for (i, q) in book {
        if i.asset_class != AssetClass::Event && q != 0.0 {
            by.entry(i.underlying()).or_default().push((i, q));
        }
    }
    let price = |s: &str| quotes.get(s).map(|q| q.mid()).filter(|p| p.is_finite() && *p > 0.0);
    let one = |und: &str, legs: &[(&Instrument, f64)]| -> Option<f64> {
        let options: Vec<_> = legs.iter().filter_map(|(i, q)| i.option.as_ref().map(|o| (*i, o, *q))).collect();
        if options.is_empty() {
            return Some(0.0);
        }
        let spot = price(und).or_else(|| options.iter().find_map(|(i, _, _)| quotes.get(&i.symbol)?.underlying_price))?;
        let shares: f64 = legs.iter().filter(|(i, _)| i.option.is_none()).map(|(i, q)| q * i.multiplier()).sum();
        // ISO dates sort as text.
        let last_short = |r: Right| options.iter().filter(|(_, o, q)| *q < 0.0 && o.right == r).map(|(_, o, _)| o.expiry.as_str()).max().unwrap_or("");
        let lasts = |o: &super::types::OptionSpec, q: f64| q < 0.0 || o.expiry.as_str() >= last_short(o.right);
        let paid: f64 = options.iter().map(|(i, _, q)| Some(q * i.multiplier() * price(&i.symbol)?)).sum::<Option<f64>>()?;
        let profit = |s: f64| {
            shares * (s - spot) - paid
                + options.iter().filter(|(_, o, q)| lasts(o, *q)).map(|(i, o, q)| {
                    q * i.multiplier() * if o.right == Right::Call { (s - o.strike).max(0.0) } else { (o.strike - s).max(0.0) }
                }).sum::<f64>()
        };
        let top = options.iter().map(|(_, o, _)| o.strike).fold(2.0 * spot, f64::max);
        let worst = options.iter().map(|(_, o, _)| o.strike).chain([0.0, spot, top]).map(|s| -profit(s)).fold(0.0, f64::max);
        // Long shares can go to nothing, short ones are charged a doubling: that is not the options' doing.
        Some((worst - shares.abs() * spot).max(if shares == 0.0 { worst } else { 0.0 }))
    };
    by.into_iter().map(|(u, legs)| (u.to_string(), one(u, &legs))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::risk::types::OptionSpec;

    fn stock() -> Instrument {
        Instrument {
            symbol: "X".into(),
            asset_class: AssetClass::Equity,
            multiplier: None,
            option: None,
            sector: None,
        }
    }

    fn opt(strike: f64, right: Right) -> Instrument {
        Instrument {
            symbol: format!("X{strike}{right:?}"),
            asset_class: AssetClass::Option,
            multiplier: None,
            option: Some(OptionSpec {
                underlying: "X".into(),
                strike,
                expiry: "2027-01-15".into(),
                right,
            }),
            sector: None,
        }
    }

    fn at(book: &[(Instrument, f64)]) -> (f64, f64) {
        let m = extremes(book.iter().map(|(i, q)| (i, *q)), &BTreeMap::new());
        (m["X"].up, m["X"].down)
    }

    /// Taleb pp. 205–207.
    #[test]
    fn published_positions() {
        // Covered call: long 100 shares, short one call.
        assert_eq!(
            at(&[(stock(), 100.0), (opt(105.0, Right::Call), -1.0)]),
            (0.0, 100.0)
        );
        // Short strangle: short one call, short one put.
        assert_eq!(
            at(&[
                (opt(105.0, Right::Call), -1.0),
                (opt(95.0, Right::Put), -1.0)
            ]),
            (-100.0, 100.0)
        );
        // One-by-two call ratio: long one, short two.
        assert_eq!(
            at(&[
                (opt(100.0, Right::Call), 1.0),
                (opt(110.0, Right::Call), -2.0)
            ]),
            (-100.0, 0.0)
        );
    }

    #[test]
    fn dollar_figures_are_intrinsic_less_price_and_need_prices() {
        let q = |p: f64| Quote {
            bid: p,
            ask: p,
            last: p,
            ts: 0.0,
            implied_vol: None,
            underlying_price: None,
            dividend_yield: None,
            pricing: None,
        };
        let c = opt(105.0, Right::Call);
        let mut quotes = BTreeMap::from([("X".to_string(), q(100.0)), (c.symbol.clone(), q(2.0))]);
        let book = [(stock(), 100.0), (c.clone(), -1.0)];
        let e = &extremes(book.iter().map(|(i, q)| (i, *q)), &quotes)["X"];
        // −50%: shares lose 5,000, the call expires (+200). +100%: capped at 105 plus premium.
        assert!((e.pnl_half.unwrap() + 4_800.0).abs() < 1e-9);
        assert!((e.pnl_double.unwrap() - 700.0).abs() < 1e-9);
        quotes.remove(&c.symbol);
        assert_eq!(
            extremes(book.iter().map(|(i, q)| (i, *q)), &quotes)["X"].pnl_half,
            None
        );
    }
}
