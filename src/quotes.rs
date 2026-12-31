//! Tests of option quotes that need no model (GraphAlpha plan HR4, TDR11).
//!
//! Hull, *Options, Futures and Other Derivatives*, ch. 11 (bounds and parity) and 12 (spreads); Taleb,
//! *Dynamic Hedging*, ch. 1 (ranking rules). Every rule is applied to prices one could trade at: buy at
//! the ask, sell at the bid. A broken rule names two or three quotes and not the wrong one among them, so
//! the quote that breaks the most rules is marked "do not use", the rest is tested again without it, and so
//! on. Quotes that break equally many are all marked: nothing tells which of them is right.
//! It is not called an arbitrage: the quotes are of slightly different moments, while the rules hold for one.
//! A rule is broken only by more than its quotes could have moved: delta times the stock's move while they were
//! taken. How far that is the chain says itself. By parity each strike's C − P gives the price of the stock, and
//! the scatter of these prices between neighbouring strikes (median deviation, so wrong quotes do not widen it) is
//! the move; two standard deviations are allowed, at most what one minute explains (2σS√t, trading time). With
//! under six neighbours `lag_s` seconds are assumed. Without this, SPY had no usable quote near the money.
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
    /// Seconds by which the quotes may differ in time.
    #[serde(default)]
    pub lag_s: f64,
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
/// Seconds of trading in a year: 252 sessions of 6.5 hours.
const TRADING_YEAR_S: f64 = 252.0 * 6.5 * 3600.0;
/// Above this many broken rules the chain is refused whole.
const MOST: usize = 5_000_000;

fn two_sided(r: &Row) -> bool {
    r.bid.is_finite() && r.ask.is_finite() && r.bid > 0.0 && r.ask > r.bid && r.strike > 0.0
}

#[derive(Clone, Copy)]
enum Rule {
    Order,
    Spread,
    Butterfly,
    Parity,
    Calendar,
}

/// One broken rule: its kind and the quotes in it (the last repeated when there are two).
type Broken = (Rule, [u32; 3]);

/// Every broken rule among the two-sided quotes. `move_` is how far each price may have moved in the lag.
fn broken(ch: &Chain, rows: &[(usize, &Row)], move_: &[f64], drift: f64) -> Result<Vec<Broken>, String> {
    let mut out: Vec<Broken> = vec![];
    let good: Vec<usize> = (0..rows.len()).filter(|&i| two_sided(rows[i].1)).collect();
    let (bid, ask, k) = (|i: usize| rows[i].1.bid - move_[i], |i: usize| rows[i].1.ask + move_[i], |i: usize| rows[i].1.strike);
    for (x, e) in ch.expiries.iter().enumerate() {
        let side = |right: Right| {
            let mut v: Vec<usize> = good.iter().copied().filter(|&i| rows[i].0 == x && rows[i].1.right == right).collect();
            v.sort_by(|&a, &b| k(a).total_cmp(&k(b)));
            v
        };
        for right in [Right::Call, Right::Put] {
            let v = side(right);
            let n = v.len();
            for i in 0..n {
                for j in i + 1..n {
                    // `dear` must be worth at least `cheap`, and at most the gap between the strikes more.
                    let (dear, cheap) = if right == Right::Call { (v[i], v[j]) } else { (v[j], v[i]) };
                    let two = [v[i] as u32, v[j] as u32, v[j] as u32];
                    if ask(dear) < bid(cheap) - EPS {
                        out.push((Rule::Order, two));
                    }
                    if bid(dear) - ask(cheap) > k(v[j]) - k(v[i]) + EPS {
                        out.push((Rule::Spread, two));
                    }
                }
            }
            // Convex in strike: no middle strike sells for more than the line between two others costs.
            for m in 1..n.saturating_sub(1) {
                for a in 0..m {
                    for b in m + 1..n {
                        let w = (k(v[b]) - k(v[m])) / (k(v[b]) - k(v[a]));
                        if bid(v[m]) - w * ask(v[a]) - (1.0 - w) * ask(v[b]) > EPS {
                            out.push((Rule::Butterfly, [v[a] as u32, v[m] as u32, v[b] as u32]));
                        }
                    }
                }
                if out.len() > MOST {
                    return Err("the chain contradicts itself throughout".into());
                }
            }
        }
        // Parity: S − PV(D) − K ≤ C − P ≤ S − K·e^(−rT) for American options, equality for European.
        let pv: f64 = e.dividends.iter().filter(|(t, _)| *t > 0.0 && *t <= e.tau).map(|(t, d)| d * (-e.rate * t).exp()).sum();
        let fwd = (ch.spot - pv) * (-ch.dividend_yield * e.tau).exp();
        let puts = side(Right::Put);
        for c in side(Right::Call) {
            let Some(&p) = puts.iter().find(|&&p| k(p) == k(c)) else { continue };
            let (qc, qp) = (rows[c].1, rows[p].1);
            let gap = 0.5 * (qc.bid + qc.ask - qp.bid - qp.ask);
            let slack = 0.5 * (qc.ask - qc.bid + qp.ask - qp.bid) + ch.spot_slack + drift + EPS;
            let pvk = qc.strike * (-e.rate * e.tau).exp();
            // With a rate below zero the two bounds change places.
            let (x, y) = if ch.american { (fwd - qc.strike, ch.spot - pvk) } else { (fwd - pvk, fwd - pvk) };
            if gap < x.min(y) - slack || gap > x.max(y) + slack {
                out.push((Rule::Parity, [c as u32, p as u32, p as u32]));
            }
        }
    }
    // Longer is never cheaper: always for American options; for European ones only calls without dividends.
    for &i in &good {
        for &j in &good {
            let (near, far) = (&ch.expiries[rows[i].0], &ch.expiries[rows[j].0]);
            let (r, l) = (rows[i].1, rows[j].1);
            if far.tau <= near.tau || l.right != r.right || l.strike != r.strike {
                continue;
            }
            if !ch.american && (r.right == Right::Put || ch.dividend_yield > 0.0 || !far.dividends.is_empty()) {
                continue;
            }
            if ask(j) < bid(i) - EPS {
                out.push((Rule::Calendar, [i as u32, j as u32, j as u32]));
            }
        }
    }
    Ok(out)
}

fn reason(ch: &Chain, rows: &[(usize, &Row)], b: &Broken) -> String {
    let k = b.1.map(|i| rows[i as usize].1.strike);
    match b.0 {
        Rule::Order => format!("strikes {} and {} are in the wrong order", k[0], k[1]),
        Rule::Spread => format!("the spread {}/{} costs more than it can pay", k[0], k[1]),
        Rule::Butterfly => format!("the butterfly {}/{}/{} costs less than nothing", k[0], k[1], k[2]),
        Rule::Parity => format!("call and put at {} do not agree with the stock at {:.2}", k[0], ch.spot),
        Rule::Calendar => format!("the longer option at {} is cheaper than the shorter one", k[0]),
    }
}

/// The quotes that must not be used, with the reason. Taking a quote out can only end broken rules, never make one,
/// so they are listed once and the worst quotes go until no rule is left broken.
fn faults(ch: &Chain, deltas: &[f64], drift: f64) -> Result<BTreeMap<String, String>, String> {
    let rows: Vec<(usize, &Row)> = ch.expiries.iter().enumerate().flat_map(|(x, e)| e.rows.iter().map(move |r| (x, r))).collect();
    let mut bad: BTreeMap<String, String> = BTreeMap::new();
    for (_, r) in &rows {
        if !(r.bid.is_finite() && r.bid > 0.0) {
            bad.insert(r.symbol.clone(), "no bid".into());
        } else if !(r.ask.is_finite() && r.ask > r.bid) {
            bad.insert(r.symbol.clone(), "the ask is not above the bid".into());
        }
    }
    let move_: Vec<f64> = deltas.iter().map(|d| d.abs() * drift).collect();
    let mut left = broken(ch, &rows, &move_, drift)?;
    while !left.is_empty() {
        let mut hits = vec![0u32; rows.len()];
        let members = |b: &Broken| { let m = b.1; if m[1] == m[2] { vec![m[0], m[1]] } else { m.to_vec() } };
        for b in &left {
            for i in members(b) {
                hits[i as usize] += 1;
            }
        }
        let most = *hits.iter().max().unwrap();
        for b in &left {
            for i in members(b) {
                if hits[i as usize] == most {
                    bad.entry(rows[i as usize].1.symbol.clone()).or_insert_with(|| reason(ch, &rows, b));
                }
            }
        }
        left.retain(|b| b.1.iter().all(|&i| hits[i as usize] != most));
    }
    Ok(bad)
}

/// How far the stock may have moved while the quotes were taken: two standard deviations.
fn drift(ch: &Chain, vols: impl Iterator<Item = f64>) -> f64 {
    let mut v: Vec<f64> = vols.collect();
    if v.is_empty() || ch.lag_s <= 0.0 {
        return 0.0;
    }
    let explained = |v: &mut Vec<f64>, seconds: f64| 2.0 * middle(v) * ch.spot * (seconds / TRADING_YEAR_S).sqrt();
    let assumed = explained(&mut v, ch.lag_s);
    let mut gaps = vec![];
    for e in &ch.expiries {
        let mut x: Vec<(f64, f64)> = e.rows.iter().filter(|c| c.right == Right::Call && two_sided(c) && (c.strike / ch.spot - 1.0).abs() <= 0.05).filter_map(|c| {
            let p = e.rows.iter().find(|p| p.right == Right::Put && p.strike == c.strike && two_sided(p))?;
            Some((c.strike, 0.5 * (c.bid + c.ask - p.bid - p.ask) + c.strike))
        }).collect();
        x.sort_by(|a, b| a.0.total_cmp(&b.0));
        gaps.extend(x.windows(2).map(|w| w[1].1 - w[0].1));
    }
    if gaps.len() < 6 {
        return assumed;
    }
    let m = middle(&mut gaps);
    let mut off: Vec<f64> = gaps.iter().map(|g| (g - m).abs()).collect();
    // A gap holds the errors of two strikes, and each strike those of a call and a put with deltas near a half:
    // var(gap) = 2·(¼ + ¼)·σ², so the standard deviation of the gaps is that of the stock's move itself.
    (2.0 * 1.4826 * middle(&mut off)).clamp(assumed, explained(&mut v, 60.0).max(assumed))
}

fn middle(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

pub fn check(ch: &Chain) -> Result<BTreeMap<String, Checked>, String> {
    if !(ch.spot.is_finite() && ch.spot > 0.0 && ch.spot_slack >= 0.0) {
        return Err("the spot must be positive".into());
    }
    if !(0.0..=60.0).contains(&ch.lag_s) {
        return Err("the quotes must be at most a minute apart".into());
    }
    let rows: Vec<(&Expiry, &Row)> = ch.expiries.iter().flat_map(|e| e.rows.iter().map(move |r| (e, r))).collect();
    let mut out: Vec<(String, Checked)> = rows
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
            let mut out = Checked::default();
            if two_sided(r) {
                match implied_vol(&c, 0.5 * (r.bid + r.ask)) {
                    Ok(v) => {
                        out.iv = Some(v);
                        out.iv_bid = implied_vol(&c, r.bid).ok();
                        out.iv_ask = implied_vol(&c, r.ask).ok();
                        c.sigma = v;
                        out.greeks = greeks(&c).ok();
                    }
                    Err(why) => out.problem = Some(why),
                }
            }
            (r.symbol.clone(), out)
        })
        .collect();
    // The volatility that tells how far prices move: options within 10% of the stock.
    let near = out.iter().zip(&rows).filter(|(_, (_, r))| (r.strike / ch.spot - 1.0).abs() <= 0.1).filter_map(|((_, c), _)| c.iv);
    let far = drift(ch, near);
    // Without a volatility an option in the money stands at its payoff and moves with the stock.
    let deltas: Vec<f64> = out.iter().zip(&rows).map(|((_, c), (_, r))| {
        let inside = if r.right == Right::Call { r.strike < ch.spot } else { r.strike > ch.spot };
        c.greeks.as_ref().map_or(if inside { 1.0 } else { 0.0 }, |g| g.delta)
    }).collect();
    let bad = faults(ch, &deltas, far)?;
    for (symbol, c) in &mut out {
        if let Some(why) = bad.get(symbol) {
            c.problem = Some(why.clone());
        }
    }
    Ok(out.into_iter().collect())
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
        Chain { spot: 100.0, spot_slack: 0.01, lag_s: 0.0, american, dividend_yield: 0.0, expiries }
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
            check(&c).unwrap().into_iter().filter(|x| x.1.problem.is_some()).map(|x| x.0).collect::<Vec<_>>()
        };
        for (s, by) in [("0.4Call100", 3.0), ("0.4Call100", -3.0), ("0.4Put100", 0.45), ("0.15Put110", 4.0), ("0.4Call85", 1.0)] {
            assert_eq!(moved(&[(s, by)]), [s], "{by}");
        }
        assert_eq!(moved(&[("0.4Call90", 3.0), ("0.4Put107.5", 3.0)]), ["0.4Call90", "0.4Put107.5"]);
    }

    /// Strikes a dollar apart from 600 to 840 at 721, and each quote taken with the stock a little elsewhere.
    fn seconds_apart(seed: u64) -> Chain {
        scattered(seed, 1.0)
    }

    fn scattered(seed: u64, times: f64) -> Chain {
        use rand::{rngs::StdRng, Rng, SeedableRng};
        let mut g = StdRng::seed_from_u64(seed);
        let (spot, sigma, tau) = (721.0, 0.15, 8.0 / 365.0);
        let far = times * sigma * spot * (2.0f64 / TRADING_YEAR_S).sqrt();
        let mut rows = vec![];
        for i in 0..121 {
            for right in [Right::Call, Right::Put] {
                let s = spot + far * (2.0 * g.random::<f64>() - 1.0);
                let c = Contract { spot: s, strike: 600.0 + 2.0 * i as f64, tau, rate: 0.04, right, american: true, dividend_yield: 0.0, dividends: vec![], sigma };
                let p = price(&c);
                if p > 0.05 {
                    rows.push(Row { symbol: format!("{right:?}{}", c.strike), strike: c.strike, right, bid: p - 0.025, ask: p + 0.025 });
                }
            }
        }
        Chain { spot, spot_slack: 0.01, lag_s: 2.0, american: true, dividend_yield: 0.0, expiries: vec![Expiry { tau, rate: 0.04, dividends: vec![], rows }] }
    }

    #[test]
    fn quotes_taken_seconds_apart_do_not_condemn_the_chain() {
        for seed in 0..3 {
            let mut c = seconds_apart(seed);
            // An option deep in the money can stand below its own payoff when the stock has moved: it has no volatility.
            let refused = |c: &Chain| check(c).unwrap().into_iter().filter(|x| x.1.problem.as_ref().is_some_and(|p| !p.contains("the least it can be worth"))).map(|x| x.0).collect::<Vec<_>>();
            assert!(refused(&c).is_empty(), "{:?}", refused(&c));
            // A quote that is off by more than time explains is still found, alone.
            let r = row(&mut c, "Call720");
            r.bid += 1.5;
            r.ask += 1.5;
            assert_eq!(refused(&c), ["Call720"]);
            // Taken for one moment, the same chain breaks the rules.
            c.lag_s = 0.0;
            assert!(refused(&c).len() > 20);
        }
        // Three times the scatter is measured from the chain itself; a hundred times is more than a minute explains.
        for (times, fine) in [(3.0, true), (100.0, false)] {
            let c = scattered(5, times);
            let bad = check(&c).unwrap().values().filter(|x| x.problem.as_ref().is_some_and(|p| !p.contains("the least it can be worth"))).count();
            assert_eq!(bad <= c.expiries[0].rows.len() / 25, fine, "{times}: {bad}");
        }
        let mut c = seconds_apart(0);
        c.lag_s = 600.0;
        assert!(check(&c).is_err());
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
