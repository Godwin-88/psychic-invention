//! Tests of option quotes that need no model (GraphAlpha plan HR4, TDR11).
//!
//! Hull, *Options, Futures and Other Derivatives*, ch. 11 (bounds and parity) and 12 (spreads); Taleb,
//! *Dynamic Hedging*, ch. 1 (ranking rules). Every rule is applied to prices one could trade at: buy at
//! the ask, sell at the bid. A broken rule names two or three quotes and not the wrong one among them, so
//! the quote that breaks the most rules is marked "do not use", the rest is tested again without it, and so
//! on. Quotes that break equally many are all marked: nothing tells which of them is right.
//! It is not called an arbitrage: the quotes may be of different moments.
//!
//! "A straddle is worth at least any strangle around it in the same expiry" follows from calls falling and
//! puts rising with the strike, so it needs no rule of its own (tested below).

use crate::option::{greeks, implied_vol, Contract, Greeks};
use crate::risk::types::Right;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Deserialize)]
pub struct Row {
    pub symbol: String,
    pub strike: f64,
    pub right: Right,
    pub bid: f64,
    pub ask: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Expiry {
    pub tau: f64,
    pub rate: f64,
    #[serde(default)]
    pub dividends: Vec<(f64, f64)>,
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Chain {
    pub spot: f64,
    /// Half the spread of the stock: how far the spot itself may be off.
    #[serde(default)]
    pub spot_slack: f64,
    #[serde(default = "yes")]
    pub american: bool,
    #[serde(default)]
    pub dividend_yield: f64,
    pub expiries: Vec<Expiry>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Checked {
    /// Volatility at the midpoint, the bid and the ask.
    pub iv: Option<f64>,
    pub iv_bid: Option<f64>,
    pub iv_ask: Option<f64>,
    pub greeks: Option<Greeks>,
    /// Why the quote must not be used; None when it passed every test.
    pub problem: Option<String>,
}

const EPS: f64 = 1e-9;
const PASSES: usize = 40;

fn two_sided(r: &Row) -> bool {
    r.bid.is_finite() && r.ask.is_finite() && r.bid > 0.0 && r.ask > r.bid && r.strike > 0.0
}

/// How many rules each remaining quote breaks, with the first reason.
fn broken(ch: &Chain, bad: &BTreeMap<String, String>) -> BTreeMap<String, (usize, String)> {
    let mut hits: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let mut mark = |rows: &[&Row], why: &dyn Fn() -> String| {
        for r in rows {
            hits.entry(r.symbol.clone()).or_insert_with(|| (0, why())).0 += 1;
        }
    };
    let good = |r: &Row| two_sided(r) && !bad.contains_key(&r.symbol);
    for e in &ch.expiries {
        for right in [Right::Call, Right::Put] {
            let mut rs: Vec<&Row> = e.rows.iter().filter(|r| r.right == right && good(r)).collect();
            rs.sort_by(|a, b| a.strike.total_cmp(&b.strike));
            let n = rs.len();
            for i in 0..n {
                for j in i + 1..n {
                    // `dear` must be worth at least `cheap`, and at most the gap between the strikes more.
                    let (dear, cheap) = if right == Right::Call { (rs[i], rs[j]) } else { (rs[j], rs[i]) };
                    if dear.ask < cheap.bid - EPS {
                        mark(&[dear, cheap], &|| format!("strikes {} and {} are in the wrong order", rs[i].strike, rs[j].strike));
                    }
                    if dear.bid - cheap.ask > rs[j].strike - rs[i].strike + EPS {
                        mark(&[dear, cheap], &|| format!("the spread {}/{} costs more than it can pay", rs[i].strike, rs[j].strike));
                    }
                }
            }
            // Convex in strike: no middle strike sells for more than the line between two others costs.
            for m in 1..n.saturating_sub(1) {
                for a in 0..m {
                    for b in m + 1..n {
                        let w = (rs[b].strike - rs[m].strike) / (rs[b].strike - rs[a].strike);
                        if rs[m].bid - w * rs[a].ask - (1.0 - w) * rs[b].ask > EPS {
                            mark(&[rs[m], rs[a], rs[b]], &|| format!("the butterfly {}/{}/{} costs less than nothing", rs[a].strike, rs[m].strike, rs[b].strike));
                        }
                    }
                }
            }
        }
        // Parity: S − PV(D) − K ≤ C − P ≤ S − K·e^(−rT) for American options, equality for European.
        let pv: f64 = e.dividends.iter().filter(|(t, _)| *t > 0.0 && *t <= e.tau).map(|(t, d)| d * (-e.rate * t).exp()).sum();
        let fwd = (ch.spot - pv) * (-ch.dividend_yield * e.tau).exp();
        for c in e.rows.iter().filter(|r| r.right == Right::Call && good(r)) {
            let Some(p) = e.rows.iter().find(|r| r.right == Right::Put && r.strike == c.strike && good(r)) else { continue };
            let gap = 0.5 * (c.bid + c.ask - p.bid - p.ask);
            let slack = 0.5 * (c.ask - c.bid + p.ask - p.bid) + ch.spot_slack + EPS;
            let pvk = c.strike * (-e.rate * e.tau).exp();
            // With a rate below zero the two bounds change places.
            let (x, y) = if ch.american { (fwd - c.strike, ch.spot - pvk) } else { (fwd - pvk, fwd - pvk) };
            let (low, high) = (x.min(y), x.max(y));
            if gap < low - slack || gap > high + slack {
                mark(&[c, p], &|| format!("call and put at {} do not agree with the stock at {:.2}", c.strike, ch.spot));
            }
        }
    }
    // Longer is never cheaper: always for American options; for European ones only calls without dividends.
    let mut es: Vec<&Expiry> = ch.expiries.iter().collect();
    es.sort_by(|a, b| a.tau.total_cmp(&b.tau));
    for (i, near) in es.iter().enumerate() {
        for far in &es[i + 1..] {
            for r in near.rows.iter().filter(|r| good(r)) {
                if !ch.american && (r.right == Right::Put || ch.dividend_yield > 0.0 || !far.dividends.is_empty()) {
                    continue;
                }
                if let Some(l) = far.rows.iter().find(|x| x.right == r.right && x.strike == r.strike && good(x)) {
                    if l.ask < r.bid - EPS {
                        mark(&[r, l], &|| format!("the longer option at {} is cheaper than the shorter one", r.strike));
                    }
                }
            }
        }
    }
    hits
}

/// The quotes that must not be used, with the reason. Needs no model.
fn faults(ch: &Chain) -> BTreeMap<String, String> {
    let mut bad: BTreeMap<String, String> = BTreeMap::new();
    for r in ch.expiries.iter().flat_map(|e| &e.rows) {
        if !(r.bid.is_finite() && r.bid > 0.0) {
            bad.insert(r.symbol.clone(), "no bid".into());
        } else if !(r.ask.is_finite() && r.ask > r.bid) {
            bad.insert(r.symbol.clone(), "the ask is not above the bid".into());
        }
    }
    for pass in 1..=PASSES {
        let hits = broken(ch, &bad);
        let Some(most) = hits.values().map(|(n, _)| *n).max() else { break };
        // Out of passes: a chain this inconsistent is refused wherever it still breaks a rule.
        bad.extend(hits.into_iter().filter(|(_, (n, _))| *n == most || pass == PASSES).map(|(s, (_, why))| (s, why)));
    }
    bad
}

pub fn check(ch: &Chain) -> Result<BTreeMap<String, Checked>, String> {
    if !(ch.spot.is_finite() && ch.spot > 0.0 && ch.spot_slack >= 0.0) {
        return Err("the spot must be positive".into());
    }
    let bad = faults(ch);
    let rows: Vec<(&Expiry, &Row)> = ch.expiries.iter().flat_map(|e| e.rows.iter().map(move |r| (e, r))).collect();
    Ok(rows
        .par_iter()
        .map(|(e, r)| {
            let mut c = Contract {
                spot: ch.spot,
                strike: r.strike,
                tau: e.tau,
                rate: e.rate,
                sigma: 0.2,
                right: r.right,
                american: ch.american,
                dividend_yield: ch.dividend_yield,
                dividends: e.dividends.clone(),
            };
            let mut out = Checked { problem: bad.get(&r.symbol).cloned(), ..Checked::default() };
            if two_sided(r) {
                match implied_vol(&c, 0.5 * (r.bid + r.ask)) {
                    Ok(v) => {
                        out.iv = Some(v);
                        out.iv_bid = implied_vol(&c, r.bid).ok();
                        out.iv_ask = implied_vol(&c, r.ask).ok();
                        c.sigma = v;
                        out.greeks = greeks(&c).ok();
                    }
                    Err(why) => out.problem = out.problem.or(Some(why)),
                }
            }
            (r.symbol.clone(), out)
        })
        .collect())
}

/// Volatility, Greeks and every test for a chain, by symbol. JSON in and out.
#[pyfunction]
pub fn option_check_chain_json(py: Python<'_>, request: &str) -> PyResult<String> {
    let ch: Chain = serde_json::from_str(request).map_err(|e| PyValueError::new_err(format!("invalid chain: {e}")))?;
    let out = py.allow_threads(|| check(&ch)).map_err(PyValueError::new_err)?;
    serde_json::to_string(&out).map_err(|e| PyValueError::new_err(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::option::price;

    fn chain(american: bool) -> Chain {
        let dividends = vec![(0.1, 0.5)];
        let expiries = [0.15, 0.4]
            .iter()
            .map(|&tau| {
                let mut rows = vec![];
                for i in 0..13 {
                    let strike = 85.0 + 2.5 * i as f64;
                    for right in [Right::Call, Right::Put] {
                        let c = Contract { spot: 100.0, strike, tau, rate: 0.04, right, american, dividend_yield: 0.0, dividends: dividends.clone(),
                            sigma: 0.2 + 0.3 * (strike / 100.0 - 1.0).powi(2) };
                        let p = price(&c);
                        rows.push(Row { symbol: format!("{tau}{right:?}{strike}"), strike, right, bid: p - 0.02, ask: p + 0.02 });
                    }
                }
                Expiry { tau, rate: 0.04, dividends: dividends.clone(), rows }
            })
            .collect();
        Chain { spot: 100.0, spot_slack: 0.01, american, dividend_yield: 0.0, expiries }
    }

    fn row<'a>(c: &'a mut Chain, s: &str) -> &'a mut Row {
        c.expiries.iter_mut().flat_map(|e| e.rows.iter_mut()).find(|r| r.symbol == s).unwrap()
    }

    #[test]
    fn a_consistent_chain_passes_and_gives_its_volatilities_back() {
        for american in [true, false] {
            let out = check(&chain(american)).unwrap();
            for (s, x) in &out {
                assert_eq!(x.problem, None, "{s}");
            }
            let x = &out["0.4Put95"];
            assert!((x.iv.unwrap() - (0.2 + 0.3 * 0.0025)).abs() < 1e-5 && x.iv_bid < x.iv && x.iv < x.iv_ask);
        }
    }

    fn shifted(symbol: &str, by: f64) -> BTreeMap<String, Checked> {
        let mut c = chain(true);
        let r = row(&mut c, symbol);
        r.bid += by;
        r.ask += by;
        check(&c).unwrap()
    }

    #[test]
    fn each_planted_error_is_caught() {
        let why = |m: &BTreeMap<String, Checked>, s: &str| m[s].problem.clone().unwrap_or_default();
        assert!(why(&shifted("0.4Call110", 3.0), "0.4Call110").contains("wrong order"));
        // A call of 90 far too dear against its neighbour: more than the gap of 2.5.
        assert!(why(&shifted("0.4Call85", 1.0), "0.4Call85").contains("more than it can pay"));
        assert!(why(&shifted("0.4Put100", 0.45), "0.4Put100").contains("butterfly"));
        let mut c = chain(true);
        for e in &mut c.expiries {
            e.rows.retain(|r| r.strike == 100.0);
        }
        let mut parity = c.clone();
        row(&mut parity, "0.4Call100").bid += 2.5;
        row(&mut parity, "0.4Call100").ask += 2.5;
        assert!(why(&check(&parity).unwrap(), "0.4Put100").contains("do not agree with the stock"));
        for e in &mut c.expiries {
            e.rows.retain(|r| r.right == Right::Call);
        }
        row(&mut c, "0.4Call100").bid = 1.0;
        row(&mut c, "0.4Call100").ask = 1.04;
        assert!(why(&check(&c).unwrap(), "0.15Call100").contains("longer option"));
        let mut c = chain(true);
        row(&mut c, "0.4Call100").bid = 0.0;
        let r = row(&mut c, "0.4Call105");
        std::mem::swap(&mut r.bid, &mut r.ask);
        let out = check(&c).unwrap();
        assert_eq!((why(&out, "0.4Call100").as_str(), out["0.4Call100"].iv), ("no bid", None));
        assert!(why(&out, "0.4Call105").contains("not above the bid"));
    }

    #[test]
    fn one_wrong_quote_does_not_condemn_its_neighbours() {
        let clean = chain(true);
        let moved = |which: &[(&str, f64)]| {
            let mut c = clean.clone();
            for (s, by) in which {
                let r = row(&mut c, s);
                r.bid += by;
                r.ask += by;
            }
            faults(&c).into_keys().collect::<Vec<_>>()
        };
        for (s, by) in [("0.4Call100", 3.0), ("0.4Call100", -3.0), ("0.4Put100", 0.45), ("0.15Put110", 4.0), ("0.4Call85", 1.0)] {
            assert_eq!(moved(&[(s, by)]), [s], "{by}");
        }
        assert_eq!(moved(&[("0.4Call90", 3.0), ("0.4Put107.5", 3.0)]), ["0.4Call90", "0.4Put107.5"]);
    }

    #[test]
    fn a_straddle_below_a_strangle_around_it_always_breaks_a_ranking_rule() {
        // ask C(K) + ask P(K) < bid C(Kc) + bid P(Kp) with Kp ≤ K ≤ Kc needs one of the two to be out of order.
        let mut c = chain(true);
        for s in ["0.4Call100", "0.4Put100"] {
            let r = row(&mut c, s);
            r.bid = 1.0;
            r.ask = 1.02;
        }
        let out = check(&c).unwrap();
        assert!(out["0.4Call100"].problem.is_some() && out["0.4Put100"].problem.is_some());
    }

    #[test]
    fn stale_quotes_after_a_fall_of_the_stock_are_refused() {
        let mut c = chain(true);
        c.spot = 97.0;
        let out = check(&c).unwrap();
        assert!(out.values().filter(|x| x.problem.is_some()).count() > out.len() * 3 / 4);
    }
}
