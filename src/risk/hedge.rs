//! Delta hedge in shares. Hull, *Options, Futures and Other Derivatives* 8e, 18.4:
//! the hedge of an option position is −Δ units of its own underlying, whatever the
//! share price. Hedging a whole book with one index (Hull 3.5) is a separate choice:
//! it needs the beta of every name and leaves each name's own risk in place.
//!
//! Units: `delta` is per share of the underlying (stock 1), `quantity` is signed, the
//! net delta and the trade are in shares, dollar amounts in account currency.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub underlying: String,
    pub quantity: f64,
    pub multiplier: f64,
    /// None when it could not be measured: the name then gets no proposal.
    pub delta: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Index {
    pub symbol: String,
    pub price: f64,
    /// 1 for a fund, 250 for a future on Hull's index.
    pub multiplier: f64,
    pub betas: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HedgeRequest {
    pub lines: Vec<Line>,
    pub spots: BTreeMap<String, f64>,
    /// No trade while |net delta| is within the band, in shares.
    pub band: f64,
    #[serde(default)]
    pub index: Option<Index>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Trade {
    pub symbol: String,
    pub net_delta: Option<f64>,
    /// Signed shares (or contracts) to trade; 0 when none is proposed.
    pub trade: f64,
    pub reason: String,
}

pub fn hedge(req: &HedgeRequest) -> Vec<Trade> {
    let mut net: BTreeMap<&str, Result<f64, String>> = BTreeMap::new();
    for l in &req.lines {
        let one = match l.delta {
            Some(d)
                if d.is_finite()
                    && d.abs() <= 1.0 + 1e-9
                    && l.quantity.is_finite()
                    && l.multiplier > 0.0 =>
            {
                Ok(l.quantity * l.multiplier * d)
            }
            _ => Err("a position has no usable delta".to_string()),
        };
        let e = net.entry(&l.underlying).or_insert(Ok(0.0));
        *e = match (e.clone(), one) {
            (Ok(a), Ok(b)) => Ok(a + b),
            (Err(x), _) | (_, Err(x)) => Err(x),
        };
    }
    for (u, d) in net.iter_mut() {
        if d.is_ok() && !req.spots.get(*u).is_some_and(|s| s.is_finite() && *s > 0.0) {
            *d = Err("no usable price".into());
        }
    }
    let none = |symbol: &str, net_delta, reason: String| Trade {
        symbol: symbol.into(),
        net_delta,
        trade: 0.0,
        reason,
    };
    let propose = |symbol: &str, d: f64, band: f64| {
        if d.abs() <= band {
            return none(
                symbol,
                Some(d),
                format!("|{d:.1}| shares is inside the band of {band:.1}"),
            );
        }
        Trade {
            symbol: symbol.into(),
            net_delta: Some(d),
            trade: (-d + 1e-9f64.copysign(-d)).trunc(),
            reason: format!("net delta {d:+.1} is outside the band of {band:.1}"),
        }
    };
    let Some(ix) = &req.index else {
        return net
            .iter()
            .map(|(u, d)| match d {
                Ok(d) => propose(u, *d, req.band),
                Err(e) => none(u, None, e.clone()),
            })
            .collect();
    };
    let unit = ix.price * ix.multiplier;
    let mut dollars = 0.0;
    for (u, d) in &net {
        let (Ok(d), Some(b)) = (d, ix.betas.get(*u).filter(|b| b.is_finite())) else {
            return vec![none(
                &ix.symbol,
                None,
                format!("{u}: no delta, price or beta"),
            )];
        };
        dollars += b * d * req.spots[*u];
    }
    if !(unit.is_finite() && unit > 0.0) {
        return vec![none(&ix.symbol, None, "no usable index price".into())];
    }
    vec![propose(
        &ix.symbol,
        dollars / unit,
        req.band / ix.multiplier,
    )]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(lines: &[(&str, f64, f64, f64)], band: f64) -> Vec<Trade> {
        hedge(&HedgeRequest {
            lines: lines
                .iter()
                .map(|(u, q, m, d)| Line {
                    underlying: u.to_string(),
                    quantity: *q,
                    multiplier: *m,
                    delta: Some(*d),
                })
                .collect(),
            spots: lines.iter().map(|l| (l.0.to_string(), 100.0)).collect(),
            band,
            index: None,
        })
    }

    /// Hull 8e p. 381: 20 calls sold at delta 0.6 → buy 1,200 shares, at any share price.
    #[test]
    fn hull_delta_hedge() {
        assert_eq!(run(&[("X", -20.0, 100.0, 0.6)], 0.0)[0].trade, 1200.0);
        assert_eq!(run(&[("X", -10.0, 100.0, 0.5)], 20.0)[0].trade, 500.0);
        // p. 386: long 1,000 calls (.533), short 2,000 calls (.468), short 500 puts (−.508).
        let book = [
            ("X", 1000.0, 100.0, 0.533),
            ("X", -2000.0, 100.0, 0.468),
            ("X", -500.0, 100.0, -0.508),
        ];
        assert_eq!(run(&book, 0.0)[0].trade, 14_900.0);
        // The hedge itself is delta 1: with it the net is zero.
        let hedged = [book.to_vec(), vec![("X", 14_900.0, 1.0, 1.0)]].concat();
        assert!(run(&hedged, 0.0)[0].net_delta.unwrap().abs() < 1e-9);
    }

    #[test]
    fn each_name_is_hedged_with_itself_and_bad_data_gives_no_trade() {
        let t = run(&[("XLF", 100.0, 1.0, 1.0), ("SPY", 1.0, 100.0, 0.05)], 20.0);
        assert_eq!((t[0].symbol.as_str(), t[0].trade), ("SPY", 0.0));
        assert_eq!((t[1].symbol.as_str(), t[1].trade), ("XLF", -100.0));
        let t = run(&[("X", 1.0, 100.0, f64::NAN), ("X", 100.0, 1.0, 1.0)], 0.0);
        assert_eq!((t[0].net_delta, t[0].trade), (None, 0.0));
    }

    /// Hull 8e p. 62: $5.05m at beta 1.5, index 1,010, $250 a point → short 30 contracts.
    #[test]
    fn hull_index_hedge() {
        let mut r = HedgeRequest {
            lines: vec![Line {
                underlying: "P".into(),
                quantity: 50_500.0,
                multiplier: 1.0,
                delta: Some(1.0),
            }],
            spots: BTreeMap::from([("P".into(), 100.0)]),
            band: 0.0,
            index: Some(Index {
                symbol: "IX".into(),
                price: 1010.0,
                multiplier: 250.0,
                betas: BTreeMap::from([("P".into(), 1.5)]),
            }),
        };
        assert_eq!(hedge(&r)[0].trade, -30.0);
        r.index.as_mut().unwrap().betas.clear();
        assert_eq!(hedge(&r)[0].net_delta, None);
    }
}
