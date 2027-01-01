//! The whole book at once: what to hold, with the proof that nothing better was allowed (plan GOR1, GOR3, GOR4, GOR5, GOR6).
//!
//! With weights w (fractions of net worth), the mean return m, covariance Σ = LLᵀ and one-way cost c of the same period:
//!
//!   maximise  mᵀw − ½(1/f)·‖Lᵀw‖² − cᵀ|w − w⁰|
//!
//! f is the fraction of Kelly: without costs or limits the answer is w = f·Σ⁻¹m (Thorp 2006, § 7). Limits: gross, one for each
//! name, for a group of names, for any exposure Bᵀw, and z·‖Lᵀw‖ ≤ VaR limit. That is a second-order cone problem (Boyd &
//! Vandenberghe § 4.4.2; Guenin, Könemann & Tunçel ch. 7), solved by the interior-point method of `clarabel` (Apache-2.0).
//!
//! The answer is not taken on trust: gap, feasibility and stationarity are computed here again from what the solver returns, in
//! units where the largest coefficient of the objective is 1, and above 1e-7 there is no answer. An error means: open nothing.

use clarabel::algebra::CscMatrix;
use clarabel::solver::{DefaultSettingsBuilder, DefaultSolver, IPSolver, SolverStatus, SupportedConeT};
use serde::{Deserialize, Serialize};

pub const ITERATIONS: u32 = 200;
pub const TOLERANCE: f64 = 1e-7;
pub const PROBLEMS: usize = 500;
/// A change of weight below this is the solver's rounding and no trade.
const DUST: f64 = 1e-7;

fn yes() -> bool {
    true
}
fn half() -> f64 {
    0.5
}
fn z99() -> f64 {
    2.326
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Asset {
    pub name: String,
    #[serde(default)]
    pub mean: f64,
    #[serde(default)]
    pub cost: f64,
    #[serde(default)]
    pub holding: f64,
    /// Largest |w|; none: only the other limits.
    #[serde(default)]
    pub cap: Option<f64>,
    #[serde(default)]
    pub short: bool,
    /// False: this name may only be reduced (no forecast, no exposure, not tradable today).
    #[serde(default = "yes")]
    pub open: bool,
    #[serde(default)]
    pub locked: Option<f64>,
    /// Weight of one contract, for what is traded whole.
    #[serde(default)]
    pub lot: Option<f64>,
}

/// lower ≤ coefᵀw ≤ upper
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Exposure {
    pub name: String,
    pub coef: Vec<f64>,
    #[serde(default)]
    pub lower: Option<f64>,
    #[serde(default)]
    pub upper: Option<f64>,
}

/// Σ|w| over the members ≤ limit
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Group {
    pub name: String,
    pub members: Vec<usize>,
    pub limit: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BookRequest {
    pub assets: Vec<Asset>,
    pub covariance: Vec<Vec<f64>>,
    #[serde(default = "half")]
    pub kelly: f64,
    #[serde(default)]
    pub gross: Option<f64>,
    #[serde(default)]
    pub var_limit: Option<f64>,
    #[serde(default = "z99")]
    pub z: f64,
    #[serde(default)]
    pub exposures: Vec<Exposure>,
    #[serde(default)]
    pub groups: Vec<Group>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Price {
    pub limit: String,
    pub bound: f64,
    pub used: f64,
    /// Gain of the objective for one more unit of the limit; 0 when it does not bind.
    pub price: f64,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Proof {
    /// Distance to the best possible value, as a share of the value.
    pub gap: f64,
    pub feasibility: f64,
    pub stationarity: f64,
    pub iterations: u32,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Book {
    /// "solved", or "restored": the holdings broke a limit, and this is the smallest reduction that mends it.
    pub status: String,
    pub weights: Vec<f64>,
    pub trades: Vec<f64>,
    pub value: f64,
    pub value_of_holding: f64,
    pub volatility: f64,
    pub prices: Vec<Price>,
    pub proof: Proof,
    pub problems: usize,
    /// Whole contracts only: how much better a book might still exist when the search stopped.
    pub whole_gap: f64,
}

// ── one cone problem: min ½xᵀPx + qᵀx, Ax + s = b, s in the cones ───────────
#[derive(Default)]
struct Cone {
    n: usize,
    p: (Vec<usize>, Vec<usize>, Vec<f64>),
    q: Vec<f64>,
    a: (Vec<usize>, Vec<usize>, Vec<f64>),
    b: Vec<f64>,
    cones: Vec<SupportedConeT<f64>>,
}

struct Answer {
    x: Vec<f64>,
    z: Vec<f64>,
    proof: Proof,
}

impl Cone {
    fn new(n: usize) -> Self {
        Cone { n, q: vec![0.0; n], ..Default::default() }
    }

    fn row(&mut self, terms: &[(usize, f64)], b: f64) -> usize {
        let r = self.b.len();
        for (j, v) in terms.iter().filter(|t| t.1 != 0.0) {
            self.a.0.push(r);
            self.a.1.push(*j);
            self.a.2.push(*v);
        }
        self.b.push(b);
        r
    }

    fn solve(self) -> Result<Answer, String> {
        let m = self.b.len();
        let p = CscMatrix::new_from_triplets(self.n, self.n, self.p.0.clone(), self.p.1.clone(), self.p.2.clone());
        let a = CscMatrix::new_from_triplets(m, self.n, self.a.0.clone(), self.a.1.clone(), self.a.2.clone());
        let set = DefaultSettingsBuilder::default()
            .verbose(false)
            .max_iter(ITERATIONS)
            .max_threads(1)
            .tol_gap_abs(1e-11)
            .tol_gap_rel(1e-11)
            .tol_feas(1e-10)
            .build()
            .map_err(|e| format!("solver settings: {e:?}"))?;
        let mut solver = DefaultSolver::new(&p, &self.q, &a, &self.b, &self.cones, set).map_err(|e| format!("the problem was refused: {e:?}"))?;
        solver.solve();
        let r = &solver.solution;
        match r.status {
            // The last two reached a looser mark of the solver's own; the test below decides, not its word.
            SolverStatus::Solved | SolverStatus::AlmostSolved | SolverStatus::InsufficientProgress => {}
            SolverStatus::PrimalInfeasible | SolverStatus::AlmostPrimalInfeasible => return Err("no portfolio meets every limit".into()),
            other => return Err(format!("no proven answer: {other:?} after {} steps", r.iterations)),
        }
        let (x, z, s) = (&r.x, &r.z, &r.s);
        if x.iter().chain(z).chain(s).any(|v| !v.is_finite()) {
            return Err("no proven answer: the solver returned a value that is not a number".into());
        }
        let mut px = vec![0.0; self.n]; // the upper triangle is given: its mirror counts too
        for ((i, j), v) in self.p.0.iter().zip(&self.p.1).zip(&self.p.2) {
            px[*i] += v * x[*j];
            if i != j {
                px[*j] += v * x[*i];
            }
        }
        let mut dual: Vec<f64> = px.iter().zip(&self.q).map(|(a, b)| a + b).collect();
        let mut primal: Vec<f64> = s.iter().zip(&self.b).map(|(s, b)| s - b).collect();
        for ((i, j), v) in self.a.0.iter().zip(&self.a.1).zip(&self.a.2) {
            dual[*j] += v * z[*i];
            primal[*i] += v * x[*j];
        }
        let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
        let (xpx, qx, bz) = (dot(x, &px), dot(&self.q, x), dot(&self.b, z));
        let worst = |v: &[f64]| v.iter().fold(0.0f64, |m, x| m.max(x.abs()));
        let proof = Proof {
            gap: (xpx + qx + bz).abs() / (0.5 * xpx + qx).abs().max(1e-2),
            feasibility: worst(&primal).max(outside(&self.cones, s, false)),
            stationarity: worst(&dual).max(outside(&self.cones, z, true)),
            iterations: r.iterations,
        };
        if !(proof.gap <= TOLERANCE && proof.feasibility <= TOLERANCE && proof.stationarity <= TOLERANCE) {
            return Err(format!("no proven answer: gap {:.1e}, feasibility {:.1e}, stationarity {:.1e}", proof.gap, proof.feasibility, proof.stationarity));
        }
        Ok(Answer { x: x.clone(), z: z.clone(), proof })
    }
}

/// How far v lies outside its cones (the dual cones for the prices).
fn outside(cones: &[SupportedConeT<f64>], v: &[f64], dual: bool) -> f64 {
    let (mut at, mut worst) = (0, 0.0f64);
    for c in cones {
        let n = match c {
            SupportedConeT::ZeroConeT(n) | SupportedConeT::NonnegativeConeT(n) | SupportedConeT::SecondOrderConeT(n) => *n,
            _ => 3,
        };
        let u = &v[at..at + n];
        worst = worst.max(match c {
            SupportedConeT::ZeroConeT(_) => if dual { 0.0 } else { u.iter().fold(0.0, |m, x| m.max(x.abs())) },
            SupportedConeT::NonnegativeConeT(_) => u.iter().fold(0.0, |m, x| m.max(-x)),
            SupportedConeT::SecondOrderConeT(_) => u[1..].iter().map(|x| x * x).sum::<f64>().sqrt() - u[0],
            // exponential cone y·e^(x/y) ≤ z; its dual −u·e^(v/u) ≤ e·w, u < 0
            _ if dual => if u[0] < 0.0 { -u[0] * (u[1] / u[0]).exp() / std::f64::consts::E - u[2] } else { u[0].max(-u[1]).max(-u[2]) },
            _ => if u[1] > 0.0 { u[1] * (u[0] / u[1]).exp() - u[2] } else { u[0].max(-u[1]).max(-u[2]) },
        });
        at += n;
    }
    worst
}

/// Lower triangle L with Σ = LLᵀ. Fails unless Σ is symmetric and positive definite.
pub fn cholesky(m: &[Vec<f64>]) -> Result<Vec<Vec<f64>>, String> {
    let n = m.len();
    if n == 0 || m.iter().any(|r| r.len() != n || r.iter().any(|x| !x.is_finite())) {
        return Err("the covariance matrix must be square and complete".into());
    }
    let mut l = vec![vec![0.0; n]; n];
    for i in 0..n {
        for j in 0..=i {
            if (m[i][j] - m[j][i]).abs() > 1e-9 * (m[i][i].abs() + m[j][j].abs()) {
                return Err("the covariance matrix is not symmetric".into());
            }
            let s = m[i][j] - (0..j).map(|k| l[i][k] * l[j][k]).sum::<f64>();
            if i == j {
                if s <= 1e-12 * m[i][i].abs() || s <= 0.0 {
                    return Err("the covariance matrix is not positive definite".into());
                }
                l[i][i] = s.sqrt();
            } else {
                l[i][j] = s / l[j][j];
            }
        }
    }
    Ok(l)
}

fn check(r: &BookRequest) -> Result<Vec<Vec<f64>>, String> {
    let n = r.assets.len();
    let ok = |x: f64| x.is_finite() && x >= 0.0;
    if n == 0 || r.covariance.len() != n {
        return Err("one row of covariance for each asset is needed".into());
    }
    for a in &r.assets {
        let fine = a.mean.is_finite() && ok(a.cost) && a.holding.is_finite() && a.cap.is_none_or(ok) && a.lot.is_none_or(|x| x.is_finite() && x > 0.0) && a.locked.is_none_or(f64::is_finite);
        if !fine {
            return Err(format!("{}: mean, cost, holding, cap or lot is not usable", a.name));
        }
    }
    if !(r.kelly.is_finite() && r.kelly > 0.0 && r.z.is_finite() && r.z > 0.0) || !r.gross.is_none_or(ok) || !r.var_limit.is_none_or(|v| v.is_finite() && v > 0.0) {
        return Err("the Kelly fraction, z and the limits must be positive numbers".into());
    }
    if r.exposures.iter().any(|e| e.coef.len() != n || e.coef.iter().chain(&e.lower).chain(&e.upper).any(|x| !x.is_finite()))
        || r.groups.iter().any(|g| g.members.iter().any(|i| *i >= n) || !ok(g.limit))
    {
        return Err("an exposure or a group does not fit the assets".into());
    }
    cholesky(&r.covariance)
}

/// What each name may weigh. A name that is not open may only move towards zero.
fn bounds(r: &BookRequest) -> Vec<(f64, f64)> {
    let inf = f64::INFINITY;
    r.assets
        .iter()
        .map(|a| match a.locked {
            Some(w) => (w, w),
            None if !a.open => (a.holding.min(0.0), a.holding.max(0.0)),
            None if !a.short => (a.holding.min(0.0), inf),
            None => (-inf, inf),
        })
        .collect()
}

enum Aim {
    Best,
    /// Smallest Σ|w − w⁰|
    Restore,
}

struct Solved {
    w: Vec<f64>,
    prices: Vec<Price>,
    proof: Proof,
}

/// x = [w, b, s, p, q, y]: w − b + s = w⁰, w − p + q = 0, Lᵀw/σ̄ − y = 0, and b, s, p, q ≥ 0.
fn program(r: &BookRequest, l: &[Vec<f64>], box_: &[(f64, f64)], aim: Aim) -> Result<Solved, String> {
    let n = r.assets.len();
    let (b, s, p, q, y) = (n, 2 * n, 3 * n, 4 * n, 5 * n);
    let wide = (0..n).map(|i| r.covariance[i][i]).fold(0.0, f64::max).sqrt();
    let best = matches!(aim, Aim::Best);
    let size = if best { r.assets.iter().map(|a| a.mean.abs().max(a.cost)).fold(wide * wide / r.kelly, f64::max) } else { 1.0 };
    let mut c = Cone::new(6 * n);
    for (i, a) in r.assets.iter().enumerate() {
        let fee = if best { a.cost / size } else { 1.0 };
        c.q[i] = if best { -a.mean / size } else { 0.0 };
        c.q[b + i] = fee;
        c.q[s + i] = fee;
        if best {
            c.p.0.push(y + i);
            c.p.1.push(y + i);
            c.p.2.push(wide * wide / r.kelly / size);
        }
    }
    for (i, a) in r.assets.iter().enumerate() {
        c.row(&[(i, 1.0), (b + i, -1.0), (s + i, 1.0)], a.holding);
        c.row(&[(i, 1.0), (p + i, -1.0), (q + i, 1.0)], 0.0);
        let mut t: Vec<(usize, f64)> = (i..n).map(|k| (k, l[k][i] / wide)).collect();
        t.push((y + i, -1.0));
        c.row(&t, 0.0);
        if box_[i].0 == box_[i].1 {
            c.row(&[(i, 1.0)], box_[i].0);
        }
    }
    let exact: Vec<&Exposure> = r.exposures.iter().filter(|e| e.lower.is_some() && e.lower == e.upper).collect();
    let dense = |v: &[f64], sign: f64| v.iter().enumerate().map(|(i, x)| (i, sign * x)).collect::<Vec<_>>();
    let mut named: Vec<(usize, String, f64, f64)> = vec![]; // row, name, bound, units of the row in one unit of the limit
    for e in &exact {
        let at = c.row(&dense(&e.coef, 1.0), e.upper.unwrap());
        named.push((at, e.name.clone(), e.upper.unwrap(), 1.0));
    }
    c.cones.push(SupportedConeT::ZeroConeT(c.b.len()));
    let first = c.b.len();
    for i in b..y {
        c.row(&[(i, -1.0)], 0.0);
    }
    let both = |i: usize| [(p + i, 1.0), (q + i, 1.0)];
    for (i, a) in r.assets.iter().enumerate() {
        let (lo, hi) = box_[i];
        if lo != hi {
            if lo.is_finite() {
                c.row(&[(i, -1.0)], -lo);
            }
            if hi.is_finite() {
                c.row(&[(i, 1.0)], hi);
            }
        }
        if let Some(cap) = a.cap {
            named.push((c.row(&both(i), cap), format!("name:{}", a.name), cap, 1.0));
        }
    }
    if let Some(g) = r.gross {
        named.push((c.row(&(0..n).flat_map(both).collect::<Vec<_>>(), g), "gross".into(), g, 1.0));
    }
    for g in &r.groups {
        named.push((c.row(&g.members.iter().flat_map(|i| both(*i)).collect::<Vec<_>>(), g.limit), format!("group:{}", g.name), g.limit, 1.0));
    }
    for e in r.exposures.iter().filter(|e| e.lower.is_none() || e.lower != e.upper) {
        if let Some(u) = e.upper {
            named.push((c.row(&dense(&e.coef, 1.0), u), format!("{}:most", e.name), u, 1.0));
        }
        if let Some(x) = e.lower {
            named.push((c.row(&dense(&e.coef, -1.0), -x), format!("{}:least", e.name), x, 1.0));
        }
    }
    c.cones.push(SupportedConeT::NonnegativeConeT(c.b.len() - first));
    if let Some(v) = r.var_limit {
        let k = r.z * wide;
        named.push((c.row(&[], v / k), "var".into(), v, 1.0 / k));
        for i in 0..n {
            c.row(&[(y + i, -1.0)], 0.0);
        }
        c.cones.push(SupportedConeT::SecondOrderConeT(n + 1));
    }
    let got = c.solve()?;
    let w: Vec<f64> = (0..n)
        .map(|i| {
            let (v, held, (lo, hi)) = (got.x[i], r.assets[i].holding, box_[i]);
            let v = if (v - held).abs() < DUST { held } else if v.abs() < DUST { 0.0 } else { v };
            v.clamp(lo, hi)
        })
        .collect();
    let prices = named.into_iter().map(|(at, limit, bound, unit)| Price { used: used(r, l, &w, &limit), price: got.z[at] * unit * size, limit, bound }).collect();
    Ok(Solved { w, prices, proof: got.proof })
}

fn volatility(l: &[Vec<f64>], w: &[f64]) -> f64 {
    (0..w.len()).map(|i| (i..w.len()).map(|k| l[k][i] * w[k]).sum::<f64>().powi(2)).sum::<f64>().sqrt()
}

fn used(r: &BookRequest, l: &[Vec<f64>], w: &[f64], limit: &str) -> f64 {
    let gross = |m: &[usize]| m.iter().map(|i| w[*i].abs()).sum::<f64>();
    if limit == "gross" {
        return w.iter().map(|x| x.abs()).sum();
    }
    if limit == "var" {
        return r.z * volatility(l, w);
    }
    if let Some(g) = limit.strip_prefix("group:").and_then(|x| r.groups.iter().find(|g| g.name == x)) {
        return gross(&g.members);
    }
    if let Some(i) = limit.strip_prefix("name:").and_then(|x| r.assets.iter().position(|a| a.name == x)) {
        return w[i].abs();
    }
    let name = limit.strip_suffix(":most").or(limit.strip_suffix(":least")).unwrap_or(limit);
    r.exposures.iter().find(|e| e.name == name).map_or(f64::NAN, |e| e.coef.iter().zip(w).map(|(a, b)| a * b).sum())
}

/// The names of the limits that `w` breaks.
fn broken(r: &BookRequest, l: &[Vec<f64>], w: &[f64]) -> Vec<String> {
    const SLACK: f64 = 1e-7;
    let sum = |m: &mut dyn Iterator<Item = usize>| m.map(|i| w[i].abs()).sum::<f64>();
    let mut out = vec![];
    for (a, x) in r.assets.iter().zip(w) {
        if a.cap.is_some_and(|c| x.abs() > c + SLACK) {
            out.push(format!("name:{}", a.name));
        }
    }
    if r.gross.is_some_and(|g| sum(&mut (0..w.len())) > g + SLACK) {
        out.push("gross".into());
    }
    out.extend(r.groups.iter().filter(|g| sum(&mut g.members.iter().copied()) > g.limit + SLACK).map(|g| format!("group:{}", g.name)));
    for e in &r.exposures {
        let x: f64 = e.coef.iter().zip(w).map(|(a, b)| a * b).sum();
        if e.upper.is_some_and(|u| x > u + SLACK) || e.lower.is_some_and(|u| x < u - SLACK) {
            out.push(e.name.clone());
        }
    }
    if r.var_limit.is_some_and(|v| r.z * volatility(l, w) > v + SLACK) {
        out.push("var".into());
    }
    out
}

pub fn value(r: &BookRequest, l: &[Vec<f64>], w: &[f64]) -> f64 {
    let (gain, cost) = r.assets.iter().zip(w).fold((0.0, 0.0), |(g, c), (a, x)| (g + a.mean * x, c + a.cost * (x - a.holding).abs()));
    gain - 0.5 / r.kelly * volatility(l, w).powi(2) - cost
}

/// The best book allowed. Names with a `lot` are held in whole contracts (branch and bound, Guenin et al. ch. 6).
pub fn book(r: &BookRequest) -> Result<Book, String> {
    let l = check(r)?;
    let held: Vec<f64> = r.assets.iter().map(|a| a.holding).collect();
    // An exposure that is asked for exactly is a wish for the new book, not a limit that the old one broke.
    let limits = BookRequest { exposures: r.exposures.iter().filter(|e| e.lower != e.upper || e.lower.is_none()).cloned().collect(), ..r.clone() };
    let restore = !broken(&limits, &l, &held).is_empty();
    let (r, bounds) = if restore {
        let b = r.assets.iter().map(|a| match a.locked {
            Some(_) => (a.holding, a.holding),
            None => (a.holding.min(0.0), a.holding.max(0.0)),
        });
        (&limits, b.collect::<Vec<_>>())
    } else {
        (r, bounds(r))
    };
    let aim = || if restore { Aim::Restore } else { Aim::Best };
    // Judged by what is being sought: the value, or the least trading.
    let worth = |w: &[f64]| if restore { -w.iter().zip(&held).map(|(a, b)| (a - b).abs()).sum::<f64>() } else { value(r, &l, w) };
    let root = program(r, &l, &bounds, aim())?;
    let (mut problems, mut whole_gap) = (1, 0.0);
    let best = if r.assets.iter().any(|a| a.lot.is_some()) { whole(r, &l, bounds, root, &worth, &aim, &mut problems, &mut whole_gap)? } else { root };
    Ok(Book {
        status: if restore { "restored" } else { "solved" }.into(),
        trades: best.w.iter().zip(&held).map(|(a, b)| a - b).collect(),
        value: value(r, &l, &best.w),
        value_of_holding: value(r, &l, &held),
        volatility: volatility(&l, &best.w),
        weights: best.w,
        prices: best.prices,
        proof: best.proof,
        problems,
        whole_gap,
    })
}

/// The name whose count is farthest from a whole number, with its count.
fn fraction(r: &BookRequest, w: &[f64]) -> Option<(usize, f64)> {
    let off = |k: f64| (k - k.round()).abs();
    r.assets
        .iter()
        .enumerate()
        .filter_map(|(i, a)| a.lot.map(|u| (i, w[i] / u)))
        .filter(|(_, k)| off(*k) > 1e-5)
        .max_by(|a, b| off(a.1).total_cmp(&off(b.1)))
}

#[allow(clippy::too_many_arguments)]
fn whole(r: &BookRequest, l: &[Vec<f64>], bounds: Vec<(f64, f64)>, root: Solved, worth: &dyn Fn(&[f64]) -> f64, aim: &dyn Fn() -> Aim, problems: &mut usize, gap: &mut f64) -> Result<Solved, String> {
    let exact = |mut s: Solved| {
        for (a, w) in r.assets.iter().zip(s.w.iter_mut()) {
            if let Some(u) = a.lot {
                *w = (*w / u).round() * u;
            }
        }
        s
    };
    let mut best: Option<(f64, Solved)> = None;
    // Every whole count rounded towards zero, the rest solved again: the answer if the search finds nothing better.
    let zero: Vec<(f64, f64)> = bounds.iter().enumerate().map(|(i, b)| r.assets[i].lot.map_or(*b, |u| { let k = (root.w[i] / u + 1e-9 * root.w[i].signum()).trunc() * u; (k, k) })).collect();
    *problems += 1;
    if let Ok(s) = program(r, l, &zero, aim()) {
        let s = exact(s);
        best = Some((worth(&s.w), s));
    }
    let mut open = vec![(worth(&root.w), bounds, root)];
    while let Some(at) = (0..open.len()).max_by(|a, b| open[*a].0.total_cmp(&open[*b].0)) {
        let (bound, limits, node) = open.swap_remove(at);
        let size = bound.abs().max(1e-12);
        if best.as_ref().is_some_and(|b| bound <= b.0 + TOLERANCE * size) {
            break; // the best of what is left is no better
        }
        let Some((i, k)) = fraction(r, &node.w) else {
            let s = exact(node);
            best = Some((worth(&s.w), s)); // its bound was above the best so far
            continue;
        };
        if *problems + 2 > PROBLEMS {
            *gap = best.as_ref().map_or(f64::INFINITY, |b| bound - b.0);
            break;
        }
        let u = r.assets[i].lot.unwrap();
        for side in [(limits[i].0, k.floor() * u), (k.ceil() * u, limits[i].1)] {
            if side.0 > side.1 {
                continue;
            }
            let mut b = limits.clone();
            b[i] = side;
            *problems += 1;
            match program(r, l, &b, aim()) {
                Ok(s) => open.push((worth(&s.w), b, s)),
                Err(e) if e.starts_with("no portfolio") => {}
                Err(e) => return Err(e),
            }
        }
    }
    best.map(|b| b.1).ok_or_else(|| "no whole number of contracts meets every limit".into())
}

// ── options: growth over scenarios, where mean and variance say nothing ─────
#[derive(Debug, Clone, Deserialize)]
pub struct GrowthRequest {
    /// returns[scenario][name]: profit per dollar at risk, after costs
    pub returns: Vec<Vec<f64>>,
    pub probabilities: Vec<f64>,
    pub caps: Vec<f64>,
    #[serde(default)]
    pub gross: Option<f64>,
    #[serde(default = "half")]
    pub kelly: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Growth {
    pub weights: Vec<f64>,
    /// Expected log growth at these weights.
    pub growth: f64,
    pub worst: f64,
    pub proof: Proof,
}

/// Maximise Σπⱼ·ln(1 + wᵀRⱼ), 0 ≤ w ≤ cap, then take the fraction f of it (Kelly 1956; Cover & Thomas ch. 16). In cone form
/// tⱼ ≤ ln(1 + wᵀRⱼ) is (tⱼ, 1, 1 + wᵀRⱼ) in the exponential cone.
pub fn growth(r: &GrowthRequest) -> Result<Growth, String> {
    let (n, m) = (r.caps.len(), r.returns.len());
    if n == 0 || m == 0 || r.probabilities.len() != m || r.returns.iter().any(|x| x.len() != n || x.iter().any(|v| !v.is_finite())) {
        return Err("each scenario needs a probability and a return for every name".into());
    }
    if r.probabilities.iter().any(|p| !(p.is_finite() && *p >= 0.0)) || (r.probabilities.iter().sum::<f64>() - 1.0).abs() > 1e-9 {
        return Err("the probabilities must be from 0 to 1 and add up to 1".into());
    }
    if r.caps.iter().chain(&r.gross).any(|c| !(c.is_finite() && *c >= 0.0)) || !(r.kelly > 0.0 && r.kelly <= 1.0) {
        return Err("limits must not be negative, and the Kelly fraction lies in (0, 1]".into());
    }
    let mut c = Cone::new(n + m);
    for j in 0..m {
        c.q[n + j] = -r.probabilities[j];
    }
    for i in 0..n {
        c.row(&[(i, -1.0)], 0.0);
        c.row(&[(i, 1.0)], r.caps[i]);
    }
    if let Some(g) = r.gross {
        c.row(&(0..n).map(|i| (i, 1.0)).collect::<Vec<_>>(), g);
    }
    c.cones.push(SupportedConeT::NonnegativeConeT(c.b.len()));
    for (j, x) in r.returns.iter().enumerate() {
        c.row(&[(n + j, -1.0)], 0.0);
        c.row(&[], 1.0);
        c.row(&x.iter().enumerate().map(|(i, v)| (i, -v)).collect::<Vec<_>>(), 1.0);
        c.cones.push(SupportedConeT::ExponentialConeT());
    }
    let got = c.solve()?;
    let weights: Vec<f64> = (0..n).map(|i| if got.x[i] < 1e-6 { 0.0 } else { got.x[i] * r.kelly }).collect();
    let wealth: Vec<f64> = r.returns.iter().map(|x| 1.0 + x.iter().zip(&weights).map(|(a, b)| a * b).sum::<f64>()).collect();
    let worst = wealth.iter().copied().fold(f64::INFINITY, f64::min);
    if worst <= 0.0 {
        return Err("one of the scenarios would lose everything".into());
    }
    Ok(Growth { growth: wealth.iter().zip(&r.probabilities).map(|(w, p)| p * w.ln()).sum(), weights, worst: worst - 1.0, proof: got.proof })
}

/// Equal risk from each name: minimise ½yᵀΣy − (1/n)·Σ ln yᵢ, w = y/Σy (Spinu 2013), by cyclic coordinate descent, where each
/// step has a closed form (Griveau-Billion, Richard & Roncalli 2013). At the optimum yᵢ·(Σy)ᵢ = 1/n for every name.
pub fn equal_risk(cov: &[Vec<f64>]) -> Result<Vec<f64>, String> {
    cholesky(cov)?;
    let n = cov.len();
    let share = 1.0 / n as f64;
    let mut y: Vec<f64> = (0..n).map(|i| (share / cov[i][i]).sqrt()).collect();
    for _ in 0..20_000 {
        for i in 0..n {
            let rest: f64 = (0..n).filter(|k| *k != i).map(|k| cov[i][k] * y[k]).sum();
            let root = (rest * rest + 4.0 * cov[i][i] * share).sqrt();
            // the positive root, without the difference of two near numbers when rest > 0
            y[i] = if rest > 0.0 { 2.0 * share / (rest + root) } else { (root - rest) / (2.0 * cov[i][i]) };
        }
        let off = (0..n).map(|i| (y[i] * (0..n).map(|k| cov[i][k] * y[k]).sum::<f64>() * n as f64 - 1.0).abs()).fold(0.0, f64::max);
        if off < 1e-10 {
            let sum: f64 = y.iter().sum();
            return Ok(y.iter().map(|v| v / sum).collect());
        }
    }
    Err("equal risk was not reached in 20,000 rounds".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str, mean: f64, cost: f64, holding: f64) -> Asset {
        Asset { name: name.into(), mean, cost, holding, cap: None, short: true, open: true, locked: None, lot: None }
    }
    fn request(assets: Vec<Asset>, covariance: Vec<Vec<f64>>) -> BookRequest {
        BookRequest { assets, covariance, kelly: 0.5, gross: None, var_limit: None, z: 2.326, exposures: vec![], groups: vec![] }
    }
    /// A factor model with n names: positive definite by construction, no random numbers needed.
    fn many(n: usize) -> BookRequest {
        let x = |i: usize, k: usize| ((i * 37 + k * 101) as f64 * 0.7).sin();
        let cov = (0..n).map(|i| (0..n).map(|j| 1e-4 * ((1.0 + 0.3 * x(i, 1)) * (1.0 + 0.3 * x(j, 1)) + 0.3 * x(i, 2) * x(j, 2)) + if i == j { 2e-4 * (1.2 + x(i, 3)) } else { 0.0 }).collect()).collect();
        let a = (0..n).map(|i| Asset { cap: Some(0.1), ..asset(&format!("A{i}"), 4e-4 * x(i, 4), 2e-5, 0.0) }).collect();
        BookRequest { gross: Some(1.0), ..request(a, cov) }
    }
    fn price(b: &Book, name: &str) -> f64 {
        b.prices.iter().find(|p| p.limit == name).unwrap().price
    }

    #[test]
    fn one_asset_is_kelly_and_two_alike_share_it() {
        let b = book(&request(vec![asset("A", 4e-4, 0.0, 0.0)], vec![vec![4e-4]])).unwrap();
        assert!((b.weights[0] - 0.5).abs() < 1e-7, "{b:?}"); // f·m/σ²
        let b = book(&request(vec![asset("A", 4e-4, 0.0, 0.0), asset("B", 4e-4, 0.0, 0.0)], vec![vec![4e-4, 3.9996e-4], vec![3.9996e-4, 4e-4]])).unwrap();
        assert!((b.weights[0] - 0.25).abs() < 1e-4 && (b.weights[1] - 0.25).abs() < 1e-4, "{b:?}");
    }

    #[test]
    fn no_forecast_no_order_and_a_small_difference_is_not_worth_its_cost() {
        let mut r = many(20);
        r.assets.iter_mut().for_each(|a| a.mean = 0.0);
        assert!(book(&r).unwrap().trades.iter().all(|t| *t == 0.0));
        // The slope at the holding is m − w/f·σ² = 4e-4 − .49/.5·4e-4 = 8e-6, below the cost of 1e-5; above 5e-6 it trades.
        let one = |c| book(&request(vec![asset("A", 4e-4, c, 0.49)], vec![vec![4e-4]])).unwrap().trades[0];
        assert_eq!(one(1e-5), 0.0);
        assert!((one(5e-6) - 0.00375).abs() < 1e-7); // up to where the slope is the cost: w = f(m − c)/σ²
    }

    #[test]
    fn the_price_of_a_limit_is_what_a_little_more_of_it_earns() {
        for n in [20, 200] {
            let mut r = many(n);
            r.var_limit = Some(0.006);
            let t = std::time::Instant::now();
            let b = book(&r).unwrap();
            assert!(n < 200 || cfg!(debug_assertions) || t.elapsed().as_secs_f64() < 3.0);
            let h = 1e-3;
            let at = |gross: f64, var: f64| book(&BookRequest { gross: Some(gross), var_limit: Some(var), ..r.clone() }).unwrap().value;
            let g = (at(1.0 + h, 0.006) - at(1.0 - h, 0.006)) / (2.0 * h);
            let v = (at(1.0, 0.006 + 1e-5) - at(1.0, 0.006 - 1e-5)) / 2e-5;
            assert!((price(&b, "gross") - g).abs() < 1e-4 * g.abs().max(1e-4), "{n}: {} {g}", price(&b, "gross"));
            assert!((price(&b, "var") - v).abs() < 1e-3 * v.abs().max(1e-3), "{n}: {} {v}", price(&b, "var"));
            assert!(b.prices.iter().all(|p| p.used > p.bound - 1e-4 || p.price.abs() < 1e-8), "an idle limit costs nothing");
        }
    }

    #[test]
    fn a_broken_limit_is_mended_with_the_least_trading_and_nothing_new() {
        let mut r = many(20);
        r.assets.iter_mut().enumerate().for_each(|(i, a)| a.holding = if i < 15 { 0.08 } else { 0.0 });
        let b = book(&r).unwrap(); // gross 1.2 against 1.0
        assert_eq!(b.status, "restored");
        assert!((b.trades.iter().map(|t| t.abs()).sum::<f64>() - 0.2).abs() < 1e-6);
        assert!(b.trades.iter().all(|t| *t <= 0.0) && b.weights[15..].iter().all(|w| *w == 0.0));
    }

    #[test]
    fn exposures_locks_and_closed_names_are_kept() {
        let mut r = many(20);
        let beta: Vec<f64> = (0..20).map(|i| 1.0 + 0.3 * ((i * 37 + 101) as f64 * 0.7).sin()).collect();
        r.exposures.push(Exposure { name: "market".into(), coef: beta.clone(), lower: Some(-0.05), upper: Some(0.05) });
        r.assets[3].locked = Some(0.04);
        r.assets[4].open = false;
        let b = book(&r).unwrap();
        assert!(b.weights.iter().zip(&beta).map(|(a, b)| a * b).sum::<f64>().abs() <= 0.05 + 1e-7);
        assert!((b.weights[3] - 0.04).abs() < 1e-12 && b.weights[4] == 0.0);
        r.assets[3].locked = Some(0.2); // above its own limit
        assert!(book(&r).unwrap_err().contains("no portfolio"));
        r.covariance[0][0] = -1.0;
        assert!(book(&r).is_err());
    }

    #[test]
    fn whole_contracts_are_searched_and_not_rounded() {
        // The tie factory (Guenin et al. ch. 6): profit 60 and 50; the best fraction is (2.8, 1.8) worth 258, its neighbours give
        // at most 230, and the best whole answer is (4, 0) worth 240. The two limits are rebuilt from the printed answer.
        let lot = |n: &str, m: f64| Asset { short: false, lot: Some(1.0), ..asset(n, m, 0.0, 0.0) };
        let mut r = request(vec![lot("silk", 60.0), lot("wool", 50.0)], vec![vec![1e-7, 0.0], vec![0.0, 1e-7]]);
        r.exposures = vec![
            Exposure { name: "cloth".into(), coef: vec![2.0, 1.5], lower: None, upper: Some(8.3) },
            Exposure { name: "hours".into(), coef: vec![2.0, 4.0], lower: None, upper: Some(12.8) },
        ];
        let b = book(&r).unwrap();
        assert_eq!(b.weights, vec![4.0, 0.0]);
        assert!((b.value - 240.0).abs() < 1e-4 && b.whole_gap == 0.0 && b.problems < 30);
        r.assets.iter_mut().for_each(|a| a.lot = None);
        let b = book(&r).unwrap();
        assert!((b.value - 258.0).abs() < 1e-4 && (b.weights[0] - 2.8).abs() < 1e-5, "{b:?}");
    }

    #[test]
    fn growth_is_kelly_for_one_bet_and_refuses_what_has_no_edge() {
        let r = |p: f64| GrowthRequest { returns: vec![vec![1.5], vec![-1.0]], probabilities: vec![p, 1.0 - p], caps: vec![1.0], gross: None, kelly: 1.0 };
        assert!((growth(&r(0.45)).unwrap().weights[0] - 1.0 / 12.0).abs() < 1e-5); // (.45·1.5 − .55)/1.5
        assert_eq!(growth(&r(0.40)).unwrap().weights[0], 0.0);
        assert_eq!(growth(&r(0.35)).unwrap().weights[0], 0.0);
        // Small, nearly symmetric returns: the same as mean and variance, within 3%
        let (m, s) = (2e-4, 0.01);
        let g = growth(&GrowthRequest { returns: vec![vec![m + s], vec![m - s]], probabilities: vec![0.5, 0.5], caps: vec![10.0], gross: None, kelly: 0.5 }).unwrap();
        assert!((g.weights[0] / (0.5 * m / (s * s)) - 1.0).abs() < 0.03, "{g:?}");
    }

    #[test]
    fn equal_risk_is_equal() {
        let w = equal_risk(&[vec![0.01, 0.0], vec![0.0, 0.04]]).unwrap();
        assert!((w[0] - 2.0 / 3.0).abs() < 1e-9);
        let c = many(50).covariance;
        let w = equal_risk(&c).unwrap();
        let part: Vec<f64> = (0..50).map(|i| w[i] * (0..50).map(|k| c[i][k] * w[k]).sum::<f64>()).collect();
        let all: f64 = part.iter().sum();
        assert!(part.iter().all(|p| (p / all - 0.02).abs() < 1e-5));
    }

    #[test]
    fn least_risk_is_the_same_problem_with_no_forecast() {
        let mut r = request(vec![asset("A", 0.0, 0.0, 0.0), asset("B", 0.0, 0.0, 0.0)], vec![vec![0.01, 0.0], vec![0.0, 0.04]]);
        r.exposures.push(Exposure { name: "invested".into(), coef: vec![1.0, 1.0], lower: Some(1.0), upper: Some(1.0) });
        let b = book(&r).unwrap();
        assert!((b.weights[0] - 0.8).abs() < 1e-6, "{b:?}");
    }
}
