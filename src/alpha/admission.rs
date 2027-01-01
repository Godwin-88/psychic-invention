//! Before a forecast source may take part, it must beat the simplest answers (GraphAlpha plan HMR3, QMR4).
//!
//! **Direction.** On the same days: always up, the same as last time, and the base rate (the more frequent side so far). A
//! source is let in when it is right more often than each of them, and when its hits are more than its own leaning explains:
//! with p_y the share of days up and p_x the share of calls up, chance gives p_y·p_x + (1 − p_y)(1 − p_x) (Pesaran &
//! Timmermann 1992), tested one-sided at 5%. "Always up" passes no such test however much the market rises.
//!
//! **Models.** Out of sample, on folds in the order of time with a gap of one horizon, the loss must be below that of equal
//! weights and of linear regression by one standard error, and what the model loses between its own years and the next
//! ("excess") must be under twice what the regression loses.

use super::ols;
use crate::black_scholes::norm_cdf;
use crate::risk::stats::norm_ppf;
use serde::{Deserialize, Serialize};

/// Points above chance that n forecasts can show with the given certainty and power (one-sided): (z₁₋ₐ + z₁₋ᵦ)·½/√n.
pub fn visible(n: usize, level: f64, power: f64) -> f64 {
    (norm_ppf(1.0 - level) + norm_ppf(power)) * 0.5 / (n as f64).sqrt()
}

#[derive(Debug, Clone, Deserialize)]
pub struct DirectionRequest {
    /// Up or down as called, and as it came; in the order of time, each after the one before it was finished.
    pub called: Vec<bool>,
    pub came: Vec<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Direction {
    pub n: usize,
    pub hits: f64,
    pub always_up: f64,
    pub as_last_time: f64,
    pub base_rate: f64,
    /// [called up, came up], [called up, came down], [called down, came up], [called down, came down]
    pub table: [usize; 4],
    pub by_chance: f64,
    pub z: f64,
    pub p: f64,
    /// Smallest edge over chance, in hits, that this many forecasts can show (5%, power 80%).
    pub visible: f64,
    pub admitted: bool,
    pub why: String,
}

pub fn direction(r: &DirectionRequest) -> Result<Direction, String> {
    let n = r.called.len();
    if n != r.came.len() || n < 30 {
        return Err("at least 30 calls with their outcomes are needed".into());
    }
    let nf = n as f64;
    let share = |f: &dyn Fn(usize) -> bool| (0..n).filter(|&i| f(i)).count() as f64 / nf;
    let hits = share(&|i| r.called[i] == r.came[i]);
    let always_up = share(&|i| r.came[i]);
    let as_last_time = share(&|i| if i == 0 { r.came[0] } else { r.came[i] == r.came[i - 1] });
    let mut ups = vec![0usize; n + 1];
    for i in 0..n {
        ups[i + 1] = ups[i] + usize::from(r.came[i]);
    }
    let base_rate = share(&|i| (2 * ups[i] >= i) == r.came[i]);
    let (py, px) = (always_up, share(&|i| r.called[i]));
    let by_chance = py * px + (1.0 - py) * (1.0 - px);
    let v = by_chance * (1.0 - by_chance) / nf;
    let w = ((2.0 * py - 1.0).powi(2) * px * (1.0 - px) + (2.0 * px - 1.0).powi(2) * py * (1.0 - py)) / nf + 4.0 * py * px * (1.0 - py) * (1.0 - px) / (nf * nf);
    let z = if v - w > 1e-15 { (hits - by_chance) / (v - w).sqrt() } else { 0.0 }; // one side only was called: no timing to judge
    let p = 1.0 - norm_cdf(z);
    let best = [("always up", always_up), ("the same as last time", as_last_time), ("the base rate", base_rate)]
        .into_iter().fold(("", 0.0), |a, b| if b.1 > a.1 { b } else { a });
    let (skill, better) = (p < 0.05, hits > best.1);
    let mut table = [0; 4];
    (0..n).for_each(|i| table[2 * usize::from(!r.called[i]) + usize::from(!r.came[i])] += 1);
    let why = if !better {
        format!("right {:.1}% of the time; \"{}\" was right {:.1}%", 100.0 * hits, best.0, 100.0 * best.1)
    } else if !skill {
        format!("right {:.1}% of the time; its leaning alone gives {:.1}%, and the difference may be luck", 100.0 * hits, 100.0 * by_chance)
    } else {
        format!("right {:.1}% of the time, more than each simple rule and more than its leaning gives", 100.0 * hits)
    };
    Ok(Direction { n, hits, always_up, as_last_time, base_rate, table, by_chance, z, p, visible: visible(n, 0.05, 0.8), admitted: skill && better, why })
}

#[derive(Debug, Clone, Deserialize)]
pub struct Fold {
    /// Rows used to fit (all before `test_from`) and rows tested: [from, to).
    pub train: (usize, usize),
    pub test: (usize, usize),
    /// The model's own forecasts of its training rows and of the test rows.
    pub inside: Vec<f64>,
    pub outside: Vec<f64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModelRequest {
    /// Inputs by row, rows in the order of time; what the model saw.
    pub inputs: Vec<Vec<f64>>,
    pub outcome: Vec<f64>,
    /// Session of each row: several names share one.
    pub session: Vec<i64>,
    pub horizon: i64,
    pub folds: Vec<Fold>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Scores {
    pub inside: f64,
    pub outside: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelCard {
    pub n: usize,
    pub sessions: usize,
    pub model: Scores,
    pub equal: Scores,
    pub regression: Scores,
    /// How much lower the model's loss is, with its standard error over sessions.
    pub gain_on_equal: (f64, f64),
    pub gain_on_regression: (f64, f64),
    pub excess: f64,
    pub excess_allowed: f64,
    /// The model is the regression itself: it has nothing to beat, only not to overfit.
    pub is_baseline: bool,
    pub admitted: bool,
    pub why: Vec<String>,
}

/// Loss: squared error over the mean square of the outcome in the same rows, so 1 is "no forecast".
pub fn model(r: &ModelRequest) -> Result<ModelCard, String> {
    let n = r.outcome.len();
    let k = r.inputs.first().map_or(0, Vec::len);
    if n == 0 || k == 0 || r.inputs.len() != n || r.session.len() != n || r.horizon < 1 || r.inputs.iter().any(|x| x.len() != k) {
        return Err("inputs, outcomes and sessions of one length are needed".into());
    }
    if r.session.windows(2).any(|w| w[1] < w[0]) {
        return Err("the rows are not in the order of time".into());
    }
    if r.folds.len() < 2 {
        return Err("at least two folds are needed".into());
    }
    let mut tested_to = 0;
    for f in &r.folds {
        let ((a, b), (c, d)) = (f.train, f.test);
        if !(a < b && b <= c && c < d && d <= n && c >= tested_to) || f.inside.len() != b - a || f.outside.len() != d - c {
            return Err("a fold is trained on days after its test, or its forecasts do not fit its rows: shuffled folds are refused".into());
        }
        if r.session[c] - r.session[b - 1] < r.horizon {
            return Err(format!("fold from row {c}: less than one horizon lies between training and test"));
        }
        tested_to = d;
    }
    let bad = |v: &f64| !v.is_finite();
    if r.inputs.iter().flatten().any(bad) || r.outcome.iter().any(bad) || r.folds.iter().any(|f| f.inside.iter().chain(&f.outside).any(bad)) {
        return Err("an input, outcome or forecast is not a number".into());
    }
    let mut sums = [[0.0f64; 2]; 4]; // model, equal, regression, outcome² : inside and outside
    let mut days: std::collections::BTreeMap<i64, [f64; 4]> = Default::default();
    let mut same = true;
    for f in &r.folds {
        let (a, b) = f.train;
        let (mut m, mut s) = (vec![0.0; k], vec![0.0; k]);
        let t = (b - a) as f64;
        for j in 0..k {
            m[j] = r.inputs[a..b].iter().map(|x| x[j]).sum::<f64>() / t;
            s[j] = (r.inputs[a..b].iter().map(|x| (x[j] - m[j]).powi(2)).sum::<f64>() / t).sqrt();
        }
        let z = |x: &[f64]| -> Vec<f64> { std::iter::once(1.0).chain((0..k).map(|j| if s[j] > 0.0 { (x[j] - m[j]) / s[j] } else { 0.0 })).collect() };
        let mean = |x: &[f64]| { let v = z(x); vec![1.0, v[1..].iter().sum::<f64>() / k as f64] };
        let y = &r.outcome[a..b];
        let long: Vec<Vec<f64>> = r.inputs[a..b].iter().map(|x| z(x)).collect();
        let short: Vec<Vec<f64>> = r.inputs[a..b].iter().map(|x| mean(x)).collect();
        let (wl, ws) = (ols::fit(&long, y)?, ols::fit(&short, y)?);
        for (from, to, own, side) in [(a, b, &f.inside, 0), (f.test.0, f.test.1, &f.outside, 1)] {
            for i in from..to {
                let y = r.outcome[i];
                let lin = ols::predict(&z(&r.inputs[i]), &wl);
                same &= (own[i - from] - lin).abs() <= 1e-9 * (1.0 + lin.abs());
                let l = [(y - own[i - from]).powi(2), (y - ols::predict(&mean(&r.inputs[i]), &ws)).powi(2), (y - lin).powi(2), y * y];
                for (slot, v) in sums.iter_mut().zip(l) {
                    slot[side] += v;
                }
                if side == 1 {
                    let d = days.entry(r.session[i]).or_default();
                    d.iter_mut().zip(l).for_each(|(s, v)| *s += v);
                }
            }
        }
    }
    if sums[3][0] <= 0.0 || sums[3][1] <= 0.0 {
        return Err("the outcomes never move".into());
    }
    let card = |i: usize| Scores { inside: sums[i][0] / sums[3][0], outside: sums[i][1] / sums[3][1] };
    let (own, equal, regression) = (card(0), card(1), card(2));
    let d: Vec<[f64; 4]> = days.into_values().collect();
    let gain = |other: usize| {
        let g: Vec<f64> = d.iter().map(|x| x[other] - x[0]).collect();
        let m = g.iter().sum::<f64>() / g.len() as f64;
        let h = (r.horizon as usize).min(g.len());
        let cov = |k: usize| (k..g.len()).map(|t| (g[t] - m) * (g[t - k] - m)).sum::<f64>();
        let v = (cov(0) + 2.0 * (1..h).map(|k| (1.0 - k as f64 / h as f64) * cov(k)).sum::<f64>()).max(0.0); // never negative (Newey & West)
        (g.iter().sum::<f64>() / sums[3][1], v.sqrt() / sums[3][1])
    };
    let (on_equal, on_regression) = (gain(1), gain(2));
    let excess = own.outside - own.inside;
    let allowed = 2.0 * (regression.outside - regression.inside).max(on_regression.1);
    let mut why = Vec::new();
    if !same {
        for (name, g) in [("equal weights", on_equal), ("linear regression", on_regression)] {
            if g.0 <= g.1 {
                why.push(format!("its loss is {:.2}% lower than that of {name}; one standard error is {:.2}%", 100.0 * g.0, 100.0 * g.1));
            }
        }
        if excess >= allowed {
            why.push(format!("it loses {:.1}% between its own years and the next; {:.1}% is allowed", 100.0 * excess, 100.0 * allowed));
        }
    }
    Ok(ModelCard { n, sessions: d.len(), model: own, equal, regression, gain_on_equal: on_equal, gain_on_regression: on_regression, excess, excess_allowed: allowed,
                   is_baseline: same, admitted: why.is_empty(), why })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{rngs::StdRng, Rng, SeedableRng};
    use rand_distr::{Distribution, StandardNormal};

    #[test]
    fn what_a_thousand_forecasts_can_show() {
        assert!((visible(1_000, 0.05, 0.8) - 0.0393).abs() < 5e-5); // plan HMR3: 3.9 points
    }

    fn admitted(right: f64, up: f64, n: usize, seed: u64, runs: usize) -> f64 {
        let mut g = StdRng::seed_from_u64(seed);
        (0..runs).filter(|_| {
            let came: Vec<bool> = (0..n).map(|_| g.random::<f64>() < up).collect();
            let called = came.iter().map(|c| *c == (g.random::<f64>() < right)).collect();
            direction(&DirectionRequest { called, came }).unwrap().admitted
        }).count() as f64 / runs as f64
    }

    #[test]
    fn skill_of_five_points_is_mostly_let_in_and_none_is_not() {
        let p = admitted(0.55, 0.5, 1_000, 1, 1_000);
        assert!(p >= 0.8, "{p}"); // plan HMR3
        let p = admitted(0.5, 0.5, 1_000, 2, 1_000);
        assert!(p <= 0.05 + 3.0 * 0.0069, "{p}");
    }

    #[test]
    fn leaning_with_a_rising_market_is_not_skill() {
        // Halls-Moore's six methods were right 49.0% to 51.3% of the time; the market rose on 51.1% of those days.
        let mut g = StdRng::seed_from_u64(4);
        let came: Vec<bool> = (0..1_000).map(|i| (i * 511) % 1_000 < 511).collect();
        let always = direction(&DirectionRequest { called: vec![true; 1_000], came: came.clone() }).unwrap();
        assert!(!always.admitted && (always.hits - 0.511).abs() < 1e-12 && always.z == 0.0);
        for hits in [0.490, 0.495, 0.500, 0.505, 0.511, 0.513] {
            // The right number of hits, on days drawn at random.
            let mut right: Vec<bool> = (0..1_000).map(|i| (i as f64) < hits * 1_000.0).collect();
            for i in (1..1_000).rev() {
                right.swap(i, g.random_range(0..=i));
            }
            let called = came.iter().zip(&right).map(|(c, r)| c == r).collect();
            let d = direction(&DirectionRequest { called, came: came.clone() }).unwrap();
            assert!(!d.admitted && (d.hits - hits).abs() < 1e-12, "{hits}: {d:?}");
            assert_eq!(d.table.iter().sum::<usize>(), 1_000);
        }
    }

    fn world(seed: u64, curve: f64) -> (Vec<Vec<f64>>, Vec<f64>) {
        let mut g = StdRng::seed_from_u64(seed);
        let x: Vec<Vec<f64>> = (0..1_200).map(|_| (0..3).map(|_| StandardNormal.sample(&mut g)).collect()).collect();
        let y = x.iter().map(|x| { let e: f64 = StandardNormal.sample(&mut g); 0.3 * x[0] - 0.2 * x[1] + curve * x[0] * x[1] + e }).collect();
        (x, y)
    }

    fn request(x: &[Vec<f64>], y: &[f64], f: impl Fn(usize, usize, usize) -> f64) -> ModelRequest {
        // f(end of training, row, 0 inside / 1 outside)
        let folds = (0..3).map(|i| { let (b, c) = (300 * (i + 1), 300 * (i + 1) + 5); let d = 300 * (i + 2);
            Fold { train: (0, b), test: (c, d), inside: (0..b).map(|r| f(b, r, 0)).collect(), outside: (c..d).map(|r| f(b, r, 1)).collect() } }).collect();
        ModelRequest { inputs: x.to_vec(), outcome: y.to_vec(), session: (0..y.len() as i64).collect(), horizon: 5, folds }
    }

    fn regression(x: &[Vec<f64>], y: &[f64], b: usize, row: usize) -> f64 {
        let long: Vec<Vec<f64>> = x[..b].iter().map(|r| vec![1.0, r[0], r[1], r[2]]).collect();
        let w = ols::fit(&long, &y[..b]).unwrap();
        w[0] + w[1] * x[row][0] + w[2] * x[row][1] + w[3] * x[row][2]
    }

    #[test]
    fn memory_is_refused_the_baseline_passes_and_a_real_gain_is_let_in() {
        let (x, y) = world(1, 0.0);
        // A network that learned its years by heart: the nearest training row's outcome.
        let nearest = |b: usize, row: usize, _| {
            let far = |i: usize| (0..3).map(|j| (x[i][j] - x[row][j]).powi(2)).sum::<f64>();
            y[(0..b).min_by(|&i, &j| far(i).total_cmp(&far(j))).unwrap()]
        };
        let c = model(&request(&x, &y, nearest)).unwrap();
        assert!(!c.admitted && c.model.inside == 0.0 && c.excess > 1.0 && c.why.len() == 3, "{c:?}");
        let c = model(&request(&x, &y, |b, row, _| regression(&x, &y, b, row))).unwrap();
        assert!(c.admitted && c.is_baseline && (c.model.outside - c.regression.outside).abs() < 1e-9);
        let (x, y) = world(2, 0.5);
        let c = model(&request(&x, &y, |b, row, _| regression(&x, &y, b, row) + 0.5 * x[row][0] * x[row][1])).unwrap();
        assert!(c.admitted && !c.is_baseline && c.gain_on_regression.0 > 3.0 * c.gain_on_regression.1, "{c:?}");
    }

    #[test]
    fn shuffled_folds_and_folds_without_a_gap_are_refused() {
        let (x, y) = world(3, 0.0);
        let mut r = request(&x, &y, |_, _, _| 0.0);
        r.folds[1].train = (700, 1_200);
        r.folds[1].inside = vec![0.0; 500];
        assert!(model(&r).unwrap_err().contains("shuffled"));
        let mut r = request(&x, &y, |_, _, _| 0.0);
        r.folds[0].test.0 = 301;
        r.folds[0].outside = vec![0.0; 299];
        assert!(model(&r).unwrap_err().contains("horizon"));
    }
}
