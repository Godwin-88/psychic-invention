//! The whole book under the rules of version 5 (GraphAlpha plan, step 7): one calculation for the gate and the
//! Risk page.
//!
//! VaR is the largest of: delta-normal and delta-gamma simulation on the plain history (rules 2), the same history
//! at today's volatility with its expected shortfall (`tail`), the normal figure with shrunk and with
//! uncertain correlations (`correlation`), and, for a book that holds options, a simulation in which volatility moves
//! too (`simulation`). Nothing is averaged: a new view can only raise the charge.
//!
//! Beside it stand limits that need no probability: the worst cell of the scenario grid and hedges that come
//! loose (`scenario`, `correlation`), vega by maturity, and the largest loss of the options at expiry (`topography`).

use super::correlation::Pairs;
use super::open_orders::{OpenBook, Part};
use super::scenario::{self, Cell, Kind, Line, Under};
use super::simulation::{self, Tail};
use super::stats::{norm_ppf, simulated_var};
use super::types::*;
use super::{tail, topography};
use rayon::prelude::*;
use serde::Serialize;
use std::collections::BTreeMap;

pub type Amounts = BTreeMap<String, f64>;

/// The first rules that use this file.
pub const RULES: u32 = 5;
const SEED: u64 = 20_270_101;

pub struct Model<'a> {
    lines: BTreeMap<&'a str, Line>,
    /// Instruments that cannot be revalued: no price, volatility or rate.
    pub unknown: Vec<&'a str>,
    unders: BTreeMap<String, Under>,
    pairs: Pairs,
    returns: &'a BTreeMap<String, Vec<f64>>,
    proxies: &'a BTreeMap<String, Vec<f64>>,
    scaled: BTreeMap<String, Vec<f64>>,
    scaled_proxies: BTreeMap<String, Vec<f64>>,
    /// Profit of one unit in each cell of the grid.
    grid: BTreeMap<&'a str, Vec<f64>>,
    cells: Vec<Cell>,
    ratio: BTreeMap<String, f64>,
    fallback: f64,
    conf: f64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Var {
    /// The plain history and covariance (rules 2 to 4).
    pub plain: f64,
    /// At today's volatility: VaR, and ES at 97.5%.
    pub scaled: f64,
    pub shortfall: f64,
    /// Normal, with shrunk correlations and with correlations at the end that hurts.
    pub shrunk: f64,
    pub uncertain: f64,
}

impl Var {
    pub fn charged(&self) -> f64 {
        [self.scaled, self.shortfall, self.shrunk, self.uncertain].into_iter().fold(self.plain, f64::max)
    }

    pub fn because(&self) -> &'static str {
        let m = self.charged();
        if m == self.plain { "its plain history" }
        else if m == self.scaled { "its history at today's volatility" }
        else if m == self.shortfall { "the average of its worst days" }
        else if m == self.shrunk { "today's volatility" }
        else { "correlations that are not certain" }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Worst {
    pub loss: f64,
    pub what: String,
}

impl<'a> Model<'a> {
    pub fn new(
        instruments: impl IntoIterator<Item = &'a Instrument>,
        quotes: &BTreeMap<String, Quote>,
        returns: &'a BTreeMap<String, Vec<f64>>,
        ctx: &'a MarketContext,
        limits: &RiskLimits,
        today: i64,
    ) -> Model<'a> {
        let (mut lines, mut unknown) = (BTreeMap::new(), vec![]);
        let mut equity: BTreeMap<String, bool> = BTreeMap::new();
        for i in instruments {
            if i.asset_class == AssetClass::Event || lines.contains_key(i.symbol.as_str()) {
                continue;
            }
            *equity.entry(i.underlying().to_string()).or_default() |= i.asset_class != AssetClass::Crypto;
            match Line::new(i, quotes, today) {
                Some(l) => { lines.insert(i.symbol.as_str(), l); }
                None => unknown.push(i.symbol.as_str()),
            }
        }
        unknown.sort_unstable();
        unknown.dedup();
        let fallback = limits.fallback_daily_vol;
        let usable = |r: &Vec<f64>| r.len() >= limits.min_history;
        let scale = |m: &BTreeMap<String, Vec<f64>>| -> BTreeMap<String, Vec<f64>> {
            m.iter().filter(|(_, r)| usable(r)).filter_map(|(k, r)| Some((k.clone(), tail::rescale(r).ok()?))).collect()
        };
        let unders: BTreeMap<String, Under> = equity
            .iter()
            .map(|(u, eq)| {
                let sd = returns.get(u).filter(|r| usable(r)).and_then(|r| tail::today(r).ok()).unwrap_or(fallback);
                let atm = lines.values().filter(|l| l.und == *u).filter_map(|l| match &l.kind { Kind::Option(c) => Some(c.sigma), _ => None }).fold(0.0, f64::max);
                (u.clone(), Under { sd, atm: if atm > 0.0 { atm } else { sd * 252.0_f64.sqrt() }, single: *eq && !ctx.funds.contains(u) })
            })
            .collect();
        let vols: Amounts = unders.iter().map(|(k, u)| (k.clone(), u.sd)).collect();
        let cells = scenario::cells();
        let grid = lines.par_iter().map(|(k, l)| (*k, scenario::profits(l, &unders[&l.und], &cells))).collect();
        let ratio = unders.iter().map(|(k, u)| (k.clone(), ctx.market_vol.filter(|v| v.is_finite() && *v > 0.0).map_or(1.0, |m| u.sd / m))).collect();
        Model {
            pairs: Pairs::new(unders.keys(), &vols, returns, fallback, limits.min_history),
            scaled: scale(returns),
            scaled_proxies: scale(&ctx.proxies),
            proxies: &ctx.proxies,
            conf: limits.var_confidence,
            lines, unknown, unders, returns, grid, cells, ratio, fallback,
        }
    }

    pub fn has_options(&self, qty: &BTreeMap<&str, f64>) -> bool {
        qty.iter().any(|(k, q)| *q != 0.0 && matches!(self.lines.get(k).map(|l| &l.kind), Some(Kind::Option(_))))
    }

    /// VaR of a book given as $-delta and $-gamma by underlying.
    pub fn var(&self, delta: &Amounts, gamma: &Amounts) -> Var {
        let (hs, par) = simulated_var(delta, gamma, self.returns, self.proxies, self.fallback, self.conf);
        // Names on a stand-in are charged as in the plain simulation: with the book and apart from it, the larger.
        let (now, short) = if self.scaled_proxies.is_empty() {
            tail::book(delta, gamma, &self.scaled, self.conf).unwrap_or_default()
        } else {
            let f = |c: f64| simulated_var(delta, gamma, &self.scaled, &self.scaled_proxies, self.fallback, c).0.unwrap_or_default();
            (f(self.conf).0, f(tail::ES_LEVEL).1)
        };
        let z = norm_ppf(self.conf);
        Var {
            plain: par.max(hs.map_or(0.0, |x| x.0)),
            scaled: now,
            shortfall: short,
            shrunk: z * self.pairs.shrunk(delta),
            uncertain: z * self.pairs.uncertain(delta),
        }
    }

    /// Losses when correlations fail: (held on one side together, hedges loose).
    pub fn failing(&self, delta: &Amounts) -> (f64, f64) {
        let (a, b) = self.pairs.failing(delta);
        let z = norm_ppf(self.conf);
        (z * a, z * b)
    }

    fn profit(&self, sym: &str, i: usize) -> f64 {
        self.grid.get(sym).map_or(0.0, |p| p[i])
    }

    /// The worst cell. An open order counts as filled where that makes the cell worse; profits add up, so that is
    /// exact in each cell.
    pub fn worst(&self, qty: &BTreeMap<&str, f64>, open: &OpenBook) -> Worst {
        let mut out = Worst { loss: 0.0, what: "nothing on the grid loses money".into() };
        for (i, c) in self.cells.iter().enumerate() {
            let sum = |und: Option<&str>| {
                let here = |sym: &str| und.is_none_or(|u| self.lines.get(sym).is_some_and(|l| l.und == u));
                let held: f64 = qty.iter().filter(|(s, _)| here(s)).map(|(s, q)| q * self.profit(s, i)).sum();
                let coming: f64 = open.units.iter().map(|u| {
                    u.parts.iter().filter(|p| here(&p.inst.symbol)).map(|p: &Part| p.qty * self.profit(&p.inst.symbol, i)).sum::<f64>().min(0.0)
                }).sum();
                -(held + coming)
            };
            if c.alone {
                for u in self.unders.keys() {
                    let l = sum(Some(u));
                    if l > out.loss {
                        out = Worst { loss: l, what: c.words(Some(u)) };
                    }
                }
            } else {
                let l = sum(None);
                if l > out.loss {
                    out = Worst { loss: l, what: c.words(None) };
                }
            }
        }
        out
    }

    /// Convexity of the book on its worse side: the largest of |Σ q·g| at ±1 and ±2 standard deviations.
    pub fn side_gamma(&self, qty: &BTreeMap<&str, f64>, open: &OpenBook) -> f64 {
        let g = self.side_gammas();
        (0..4).map(|k| {
            let at = |s: &str| g.get(s).map_or(0.0, |x| x[k]);
            let held: f64 = qty.iter().map(|(s, q)| q * at(s)).sum();
            super::open_orders::worst_abs(held, open.push(|p| p.qty * at(&p.inst.symbol)))
        }).fold(0.0, f64::max)
    }

    fn side_gammas(&self) -> BTreeMap<&'a str, [f64; 4]> {
        self.lines.par_iter().filter(|(_, l)| matches!(l.kind, Kind::Option(_)))
            .map(|(k, l)| (*k, scenario::side_gammas(l, &self.unders[&l.und], self.ratio[&l.und]))).collect()
    }

    /// Net vega in points of 3-month volatility: the larger of the measured weights and Hull's.
    pub fn weighted_vega(&self, qty: &BTreeMap<&str, f64>, vega: &BTreeMap<&str, f64>, open: &OpenBook) -> f64 {
        let days = |s: &str| self.lines.get(s).map_or(30.0, |l| l.days());
        [
            &(|s: &str| scenario::weight(days(s))) as &dyn Fn(&str) -> f64,
            &|s: &str| scenario::garch_weight(scenario::HULL_A, 1.0, 1.0, days(s) * 252.0 / 365.0),
        ]
        .iter()
        .map(|w| {
            let held: f64 = qty.iter().map(|(s, q)| q * vega.get(s).copied().unwrap_or(0.0) * w(s)).sum();
            super::open_orders::worst_abs(held, open.push(|p| p.qty * p.exp.vega * w(&p.inst.symbol)))
        })
        .fold(0.0, f64::max)
    }

    /// Fat-tailed simulation of one day, every open order filled where that is worse. None without options.
    pub fn simulate(&self, qty: &BTreeMap<&str, f64>, open: &OpenBook) -> Option<Result<Tail, String>> {
        let mut all: BTreeMap<&str, f64> = qty.clone();
        open.units.iter().flat_map(|u| &u.parts).for_each(|p| { all.entry(p.inst.symbol.as_str()).or_insert(1.0); });
        if !self.has_options(&all) {
            return None;
        }
        Some(simulation::draw(&self.pairs.matrix(), simulation::NU, SEED).map(|d| {
            let place: BTreeMap<&String, usize> = self.pairs.names.iter().enumerate().map(|(i, k)| (k, i)).collect();
            let one: BTreeMap<&str, Vec<f64>> = self.lines.par_iter().map(|(k, l)| {
                let i = place[&l.und];
                (*k, simulation::profits(l, &self.unders[&l.und], &d.price[i], &d.vol[i], 1.0))
            }).collect();
            let add = |to: &mut Vec<f64>, s: &str, q: f64| if let Some(p) = one.get(s) {
                to.iter_mut().zip(p).for_each(|(a, b)| *a += q * b);
            };
            let mut base = vec![0.0; simulation::PATHS];
            qty.iter().filter(|(_, q)| **q != 0.0).for_each(|(s, q)| add(&mut base, s, *q));
            let of = |p: &Vec<f64>| simulation::tail(p, self.conf, tail::ES_LEVEL);
            let size = |t: &Tail| t.var.max(t.es);
            let mut best = of(&base);
            // One pass over the open orders: each is filled if that raises the figure.
            for u in &open.units {
                let mut with = base.clone();
                u.parts.iter().for_each(|p| add(&mut with, &p.inst.symbol, p.qty));
                let t = of(&with);
                if size(&t) > size(&best) {
                    (base, best) = (with, t);
                }
            }
            best
        }))
    }
}

/// Largest loss of all options at expiry, open orders filled; None when a price is missing.
pub fn option_loss(book: &BTreeMap<&str, (&Instrument, f64)>, open: &OpenBook, quotes: &BTreeMap<String, Quote>) -> Option<f64> {
    let total = |legs: Vec<(&Instrument, f64)>| topography::option_loss(legs, quotes).into_values().sum::<Option<f64>>();
    let mut out = total(book.values().copied().collect())?;
    for u in &open.units {
        out += total(u.parts.iter().map(|p| (p.inst, p.qty)).collect())?;
    }
    Some(out)
}

// ── The Risk page ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, serde::Deserialize)]
pub struct ReportRequest {
    pub portfolio: PortfolioSnapshot,
    pub quotes: BTreeMap<String, Quote>,
    #[serde(default)]
    pub limits: RiskLimits,
    pub now: f64,
    pub context: MarketContext,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub var: Var,
    pub charged: f64,
    /// Which figure is charged, in words.
    pub because: String,
    /// VaR and ES at 97.5% of the same book: tomorrow's score needs both (`backtest`).
    pub var_es: f64,
    pub es: f64,
    pub simulated: Option<Tail>,
    /// Event contracts at what they can lose, part of `charged`.
    pub events: f64,
    pub worst: Worst,
    /// Every cell of the joint grid: the cell and the loss of the book.
    pub grid: Vec<(Cell, f64)>,
    /// Worst case of each name moved alone.
    pub alone: BTreeMap<String, Worst>,
    pub failing: (f64, f64),
    pub weighted_vega: f64,
    pub vega_buckets: [f64; 6],
    pub vega_risk: f64,
    pub option_loss: Option<f64>,
    /// Convexity by underlying at −2, −1, +1 and +2 standard deviations, and plain.
    pub gamma: BTreeMap<String, ([f64; 4], f64)>,
    pub stability: BTreeMap<String, scenario::Stability>,
    pub daily_vol: Amounts,
    /// Holdings without a figure: the rest is not the whole book.
    pub unknown: Vec<String>,
}

pub fn report(q: &ReportRequest) -> Report {
    let today = q.portfolio.today.as_deref().and_then(days_from_civil).unwrap_or((q.now / SECONDS_PER_DAY).floor() as i64);
    let held: Vec<&Holding> = q.portfolio.holdings.iter().filter(|h| h.quantity != 0.0).collect();
    let m = Model::new(held.iter().map(|h| &h.instrument), &q.quotes, &q.portfolio.returns_history, &q.context, &q.limits, today);
    let (mut delta, mut gamma) = (Amounts::new(), Amounts::new());
    let (mut qty, mut vega, mut plain) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
    let (mut events, mut buckets) = (0.0, [0.0; 6]);
    let mut unknown: Vec<String> = m.unknown.iter().map(|s| s.to_string()).collect();
    for h in &held {
        let (i, s) = (&h.instrument, h.instrument.symbol.as_str());
        let e = super::gateway::instrument_exposure(i, &q.quotes, &q.limits, today, q.context.rules);
        let Some(e) = e else { unknown.push(s.to_string()); continue };
        if i.asset_class == AssetClass::Event {
            events += if h.quantity >= 0.0 { h.quantity * e.price } else { -h.quantity * (1.0 - e.price) } * i.multiplier();
            continue;
        }
        *qty.entry(s).or_insert(0.0) += h.quantity;
        vega.insert(s, e.vega);
        plain.insert(s, e.dollar_gamma);
        *delta.entry(i.underlying().to_string()).or_default() += h.quantity * e.dollar_delta;
        *gamma.entry(i.underlying().to_string()).or_default() += h.quantity * e.dollar_gamma;
        if let Some(l) = m.lines.get(s) {
            scenario::spread_vega(h.quantity * e.vega, l.days(), &mut buckets);
        }
    }
    unknown.extend(delta.keys().filter(|u| !m.scaled.contains_key(*u) && !m.scaled_proxies.contains_key(*u)).cloned());
    unknown.sort();
    unknown.dedup();
    let none = OpenBook::default();
    let var = m.var(&delta, &gamma);
    let simulated = m.simulate(&qty, &none).and_then(|r| r.ok());
    let sim = simulated.map_or(0.0, |t| t.var.max(t.es));
    let base = var.charged().max(sim);
    let charge = q.context.charge.filter(|c| c.is_finite()).unwrap_or(1.0).max(1.0);
    let at_es = tail::book(&delta, &gamma, &m.scaled, tail::ES_LEVEL).unwrap_or((var.shortfall, var.shortfall));
    let worst = m.worst(&qty, &none);
    let loss = |i: usize, und: Option<&str>| -qty.iter().filter(|(s, _)| und.is_none_or(|u| m.lines.get(*s).is_some_and(|l| l.und == u))).map(|(s, n)| n * m.profit(s, i)).sum::<f64>();
    let grid = m.cells.iter().enumerate().filter(|(_, c)| !c.alone).map(|(i, c)| (*c, loss(i, None))).collect();
    let alone = m.unders.keys().map(|u| {
        let w = m.cells.iter().enumerate().map(|(i, c)| (loss(i, Some(u)), c)).max_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
        (u.clone(), Worst { loss: w.0.max(0.0), what: w.1.words(Some(u)) })
    }).collect();
    let sides = m.side_gammas();
    let mut by_name: BTreeMap<String, ([f64; 4], f64)> = BTreeMap::new();
    for (s, g) in &sides {
        let e = by_name.entry(m.lines[s].und.clone()).or_default();
        let n = qty.get(s).copied().unwrap_or(0.0);
        (0..4).for_each(|k| e.0[k] += n * g[k]);
        e.1 += n * plain.get(s).copied().unwrap_or(0.0);
    }
    let stability = m.unders.iter().filter_map(|(u, x)| {
        let legs: Vec<(&Line, f64)> = m.lines.iter().filter(|(_, l)| l.und == *u).map(|(s, l)| (l, qty.get(s).copied().unwrap_or(0.0))).collect();
        Some((u.clone(), scenario::stability(&legs, x)?))
    }).collect();
    let (moves, r) = scenario::market_moves();
    let book: BTreeMap<&str, (&Instrument, f64)> = held.iter().map(|h| (h.instrument.symbol.as_str(), (&h.instrument, h.quantity))).collect();
    Report {
        because: if sim > var.charged() { "a simulated day with volatility moving too".into() } else { var.because().into() },
        charged: (base + events) * charge,
        var_es: at_es.0,
        es: at_es.1,
        failing: m.failing(&delta),
        weighted_vega: m.weighted_vega(&qty, &vega, &none),
        vega_risk: scenario::bucket_risk(&buckets, &moves, &r),
        option_loss: option_loss(&book, &none, &q.quotes),
        daily_vol: m.unders.iter().map(|(k, u)| (k.clone(), u.sd)).collect(),
        gamma: by_name,
        vega_buckets: buckets,
        var, simulated, events, worst, grid, alone, stability, unknown,
    }
}
