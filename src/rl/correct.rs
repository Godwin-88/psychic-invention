//! A learner that may only correct theory (GraphAlpha plan SBR3; Sutton & Barto, *Reinforcement Learning* § 3.2, ch. 5, 8).
//!
//! **Hedging.** One call on one share is sold at the volatility the rule believes in and hedged once a day for a month. Theory
//! is the Whalley-Wilmott (1997) band of half width B around the delta. The correction has two numbers:
//!   width w ∈ [.5, 3]: half width w·B;  centre c ∈ [−.3, .3]: the middle of the band is delta + c·B.
//! (1, 0) is theory itself. Nothing else can be expressed, so a learner cannot learn a direction of trade.
//! The market is one that the formula does not know: Student-t days, a volatility that jumps between two states and a cost
//! of its own. Score of a month = Σ [x − (γ/2)·x²], x = change of net value of the day after cost (reward.rs). The option is
//! quoted at the believed volatility throughout, and at expiry it is worth its payoff.
//!
//! **Option orders.** A limit starts at a fraction f of the way from the midpoint to the far side and reaches the far side in
//! `steps` equal moves, `wait` seconds each. Theory (plan TDR7): f = 0, 4 moves, 30 s. Allowed: f ∈ [0, .5], 2 to 4 moves,
//! 10 to 30 s: never longer, never past the quote. Fills at a price a distance d (in half spreads) from the far side come
//! at a rate a·e^(−k·d) a second (Avellaneda & Stoikov 2008) and the midpoint drifts and wanders. Score of an order =
//! −(price paid − first midpoint)/half spread for a purchase; a sale is its mirror.
//!
//! Every action sees the same random numbers of a month, so two actions are compared on the same path.

use crate::black_scholes::norm_cdf;
use rand::{rngs::StdRng, Rng, SeedableRng};
use rand_distr::{Distribution, StandardNormal, StudentT};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

pub const WIDTH: [f64; 2] = [0.5, 3.0];
pub const CENTRE: [f64; 2] = [-0.3, 0.3];
pub const FIRST: [f64; 2] = [0.0, 0.5];
pub const MOVES: [f64; 2] = [2.0, 4.0];
pub const WAIT: [f64; 2] = [10.0, 30.0];
const DAY: f64 = 1.0 / 252.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Correction {
    pub width: f64,
    pub centre: f64,
}

impl Correction {
    pub const THEORY: Correction = Correction { width: 1.0, centre: 0.0 };
    pub fn allowed(&self) -> bool {
        (WIDTH[0]..=WIDTH[1]).contains(&self.width) && (CENTRE[0]..=CENTRE[1]).contains(&self.centre)
    }
}

fn market() -> f64 {
    100.0
}
fn days() -> usize {
    21
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Month {
    #[serde(default = "market")]
    pub spot: f64,
    #[serde(default = "market")]
    pub strike: f64,
    /// What the rule and the option's price believe, a year; also the market's volatility on calm days.
    pub vol: f64,
    /// Volatility on nervous days as a multiple of `vol`, the chance a day to become nervous and to calm down.
    pub nervous: f64,
    pub enter: f64,
    pub leave: f64,
    /// Degrees of freedom of a day's move; 0 for a normal one.
    pub freedom: f64,
    pub cost: f64,
    pub risk_aversion: f64,
    #[serde(default = "days")]
    pub steps: usize,
}

impl Month {
    fn check(&self) -> Result<(), String> {
        let ok = |x: f64| x.is_finite() && x > 0.0;
        if !(ok(self.spot) && ok(self.strike) && ok(self.vol) && ok(self.nervous) && ok(self.risk_aversion) && self.cost.is_finite() && self.cost >= 0.0)
            || !(0.0..=1.0).contains(&self.enter) || !(0.0..=1.0).contains(&self.leave) || !(self.freedom == 0.0 || self.freedom > 2.0) || !(1..=252).contains(&self.steps)
        {
            return Err("a market needs positive prices and volatility, chances from 0 to 1, more than 2 degrees of freedom and 1 to 252 days".into());
        }
        Ok(())
    }
}

/// (price, delta, gamma) without interest.
fn call(s: f64, k: f64, vol: f64, t: f64) -> (f64, f64, f64) {
    if t <= 1e-12 {
        return ((s - k).max(0.0), f64::from(u8::from(s > k)), 0.0);
    }
    let sd = vol * t.sqrt();
    let d1 = (s / k).ln() / sd + 0.5 * sd;
    let pdf = (-0.5 * d1 * d1).exp() / (2.0 * std::f64::consts::PI).sqrt();
    (s * norm_cdf(d1) - k * norm_cdf(d1 - sd), norm_cdf(d1), pdf / (s * sd))
}

/// The scores of many corrections on one month.
fn one_month(m: &Month, actions: &[Correction], seed: u64) -> Vec<f64> {
    let mut g = StdRng::seed_from_u64(seed);
    let tail = (m.freedom > 0.0).then(|| (StudentT::new(m.freedom).expect("checked"), ((m.freedom - 2.0) / m.freedom).sqrt()));
    let stationary = if m.enter + m.leave > 0.0 { m.enter / (m.enter + m.leave) } else { 0.0 };
    let mut nervous = g.random::<f64>() < stationary;
    let (mut s, mut held, mut total) = (m.spot, vec![0.0f64; actions.len()], vec![0.0f64; actions.len()]);
    let mut c = call(s, m.strike, m.vol, m.steps as f64 * DAY);
    for n in 0..m.steps {
        let v = m.vol * if nervous { m.nervous } else { 1.0 };
        let z: f64 = match &tail {
            Some((t, k)) => t.sample(&mut g) * k,
            None => StandardNormal.sample(&mut g),
        };
        let u: f64 = g.random();
        nervous = if nervous { u >= m.leave } else { u < m.enter };
        let s1 = s * (1.0 + (v * DAY.sqrt() * z).clamp(-0.7, 0.7)); // no drift, so that holding more or less stock earns nothing by itself
        let c1 = call(s1, m.strike, m.vol, (m.steps - n - 1) as f64 * DAY);
        let b = (1.5 * m.cost * s * c.2 * c.2 / m.risk_aversion).cbrt();
        for (i, a) in actions.iter().enumerate() {
            let mid = c.1 + a.centre * b;
            let to = held[i].clamp((mid - a.width * b).clamp(0.0, 1.0), (mid + a.width * b).clamp(0.0, 1.0));
            let x = to * (s1 - s) - (c1.0 - c.0) - m.cost * s * (to - held[i]).abs();
            held[i] = to;
            total[i] += x - 0.5 * m.risk_aversion * x * x;
        }
        (s, c) = (s1, c1);
    }
    total
}

/// Score of each action in each of `count` months from `first` on. The same numbers give the same months.
pub fn months(m: &Month, actions: &[Correction], first: u64, count: usize) -> Result<Vec<Vec<f64>>, String> {
    m.check()?;
    if actions.is_empty() || actions.iter().any(|a| !a.allowed()) {
        return Err("a correction is a width of .5 to 3 and a centre of −.3 to .3".into());
    }
    if count == 0 || count * actions.len() > 20_000_000 {
        return Err("1 to 20 million months times actions".into());
    }
    Ok((0..count).into_par_iter().map(|i| one_month(m, actions, first.wrapping_add(i as u64))).collect())
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Ladder {
    pub first: f64,
    pub moves: f64,
    pub wait: f64,
}

impl Ladder {
    pub const THEORY: Ladder = Ladder { first: 0.0, moves: 4.0, wait: 30.0 };
    pub fn allowed(&self) -> bool {
        (FIRST[0]..=FIRST[1]).contains(&self.first) && (MOVES[0]..=MOVES[1]).contains(&self.moves) && self.moves.fract() == 0.0 && (WAIT[0]..=WAIT[1]).contains(&self.wait)
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Quote {
    /// Fills a second at the far side, and how fast that falls with each half spread away from it.
    pub rate: f64,
    pub fade: f64,
    /// Of the midpoint, in half spreads: against the order a minute, and its standard deviation a minute.
    pub drift: f64,
    pub wander: f64,
}

/// Seconds at each price, simulated second by second; what is left at the end crosses at the far side of that moment.
fn one_order(q: &Quote, actions: &[Ladder], seed: u64) -> Vec<f64> {
    let mut g = StdRng::seed_from_u64(seed);
    let longest = (WAIT[1] * (MOVES[1] + 1.0)) as usize;
    let (mut mid, mut path, mut luck) = (0.0, Vec::with_capacity(longest + 1), Vec::with_capacity(longest));
    path.push(0.0);
    for _ in 0..longest {
        let z: f64 = StandardNormal.sample(&mut g);
        mid += q.drift / 60.0 + q.wander / 60f64.sqrt() * z;
        path.push(mid);
        luck.push(g.random::<f64>());
    }
    actions
        .iter()
        .map(|a| {
            let n = a.moves as usize;
            for k in 0..=n {
                let price = a.first + (1.0 - a.first) * k as f64 / n as f64; // from the first midpoint, in half spreads
                let (from, to) = ((k as f64 * a.wait) as usize, (((k + 1) as f64 * a.wait) as usize).min(longest));
                for t in from..to {
                    let away = (path[t] + 1.0 - price).max(0.0); // below the far side of this second
                    let p = if away == 0.0 { 1.0 } else { 1.0 - (-q.rate * (-q.fade * away).exp()).exp() };
                    if luck[t] < p {
                        return -price.min(path[t] + 1.0);
                    }
                }
            }
            -(path[(((n + 1) as f64 * a.wait) as usize).min(longest)] + 1.0)
        })
        .collect()
}

pub fn orders(q: &Quote, actions: &[Ladder], first: u64, count: usize) -> Result<Vec<Vec<f64>>, String> {
    if !(q.rate > 0.0 && q.rate.is_finite() && q.fade >= 0.0 && q.fade.is_finite() && q.drift.is_finite() && q.wander >= 0.0 && q.wander.is_finite()) {
        return Err("a quote needs a rate of fills, how it fades, a drift and a wander".into());
    }
    if actions.is_empty() || actions.iter().any(|a| !a.allowed()) {
        return Err("a ladder starts at 0 to half of the way, has 2 to 4 moves and waits 10 to 30 seconds".into());
    }
    if count == 0 || count * actions.len() > 20_000_000 {
        return Err("1 to 20 million orders times actions".into());
    }
    Ok((0..count).into_par_iter().map(|i| one_order(q, actions, first.wrapping_add(i as u64))).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rl::dp;

    fn simple() -> Month {
        Month { spot: 100.0, strike: 100.0, vol: 0.2, nervous: 1.0, enter: 0.0, leave: 0.0, freedom: 0.0, cost: 0.001, risk_aversion: 0.1, steps: 21 }
    }
    fn mean(v: &[Vec<f64>], i: usize) -> f64 {
        v.iter().map(|r| r[i]).sum::<f64>() / v.len() as f64
    }

    #[test]
    fn theory_scores_what_the_exact_recursion_says() {
        // Daily scores have a standard deviation near .27 a month here: 4 standard errors of 200,000 months are .003; the grid of dp.rs adds .003.
        let v = months(&simple(), &[Correction::THEORY], 1, 200_000).unwrap();
        let y = dp::yardstick(&dp::World { spot: 100.0, strike: 100.0, vol: 0.2, believed: None, cost: 0.001, risk_aversion: 0.1, steps: 21 }).unwrap();
        assert!((mean(&v, 0) - y.band).abs() < 0.006, "{} {y:?}", mean(&v, 0));
    }

    #[test]
    fn in_the_simple_world_there_is_little_to_correct() {
        let acts: Vec<Correction> = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0].iter().map(|w| Correction { width: *w, centre: 0.0 }).collect();
        let v = months(&simple(), &acts, 1, 100_000).unwrap();
        let s: Vec<f64> = (0..acts.len()).map(|i| mean(&v, i)).collect();
        println!("{s:?}");
        let best = (0..s.len()).max_by(|a, b| s[*a].total_cmp(&s[*b])).unwrap();
        assert!((0.75..=1.25).contains(&acts[best].width), "{s:?}"); // about ×1
    }

    /// Fat tails, two states of volatility and three times the cost: theory is still within 2% of the best correction on a grid.
    /// (Plan 29.4 found 2% in a market of which no record was kept.)
    #[test]
    fn theory_is_near_the_best_in_a_market_it_does_not_know() {
        let m = Month { nervous: 1.5, enter: 0.02, leave: 0.05, freedom: 4.0, cost: 0.003, ..simple() };
        let mut acts = vec![Correction::THEORY];
        for w in [0.5, 0.65, 0.8, 1.0, 1.3, 1.7] { for c in [-0.3, -0.15, 0.0, 0.15, 0.3] { acts.push(Correction { width: w, centre: c }); } }
        let v = months(&m, &acts, 1, 40_000).unwrap();
        let s: Vec<f64> = (0..acts.len()).map(|i| mean(&v, i)).collect();
        let best = s.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        assert!((s[0] + 0.64).abs() < 0.06 && best - s[0] >= 0.0 && best - s[0] < 0.02 * s[0].abs(), "{} {best}", s[0]);
    }

    #[test]
    fn same_seed_same_month_and_nothing_outside_the_bounds() {
        let a = [Correction::THEORY, Correction { width: 3.0, centre: -0.3 }];
        assert_eq!(months(&simple(), &a, 7, 50).unwrap(), months(&simple(), &a, 7, 50).unwrap());
        assert_eq!(months(&simple(), &a, 8, 1).unwrap()[0], months(&simple(), &a, 7, 2).unwrap()[1]);
        for bad in [Correction { width: 3.1, centre: 0.0 }, Correction { width: 1.0, centre: 0.31 }, Correction { width: f64::NAN, centre: 0.0 }] {
            assert!(months(&simple(), &[bad], 1, 1).is_err());
        }
        assert!(months(&Month { freedom: 2.0, ..simple() }, &a, 1, 1).is_err() && months(&simple(), &a, 1, 0).is_err());
    }

    #[test]
    fn an_order_never_pays_more_than_the_far_side() {
        let still = Quote { rate: 0.05, fade: 2.0, drift: 0.0, wander: 0.0 };
        let a = [Ladder::THEORY, Ladder { first: 0.5, moves: 2.0, wait: 10.0 }];
        let v = orders(&still, &a, 1, 20_000).unwrap();
        assert!(v.iter().flatten().all(|x| (-1.0..=0.0).contains(x)));
        // On a market that stands still patience can only help.
        assert!(mean(&v, 0) > mean(&v, 1));
        // When the price runs away at four half spreads a minute, waiting costs more.
        let run = orders(&Quote { drift: 4.0, ..still }, &a, 1, 20_000).unwrap();
        assert!(mean(&run, 1) > mean(&run, 0), "{} {}", mean(&run, 1), mean(&run, 0));
        assert!(orders(&still, &[Ladder { moves: 5.0, ..Ladder::THEORY }], 1, 1).is_err() && orders(&still, &[Ladder { wait: 31.0, ..Ladder::THEORY }], 1, 1).is_err());
    }

    /// The fill at rate r a second at the far side, seen from the closed form: with fade 0 the chance to be filled in
    /// t seconds is 1 − e^(−rt) whatever the price.
    #[test]
    fn fills_come_at_the_rate_they_should() {
        let q = Quote { rate: 0.02, fade: 0.0, drift: 0.0, wander: 0.0 };
        let v = orders(&q, &[Ladder::THEORY], 3, 100_000).unwrap();
        let at_mid = v.iter().filter(|r| r[0] == 0.0).count() as f64 / 1e5;
        assert!((at_mid - (1.0 - (-0.6f64).exp())).abs() < 4.0 * (0.25f64 / 1e5).sqrt(), "{at_mid}");
    }
}
