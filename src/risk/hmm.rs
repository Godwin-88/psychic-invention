//! The state of the market as a hidden Markov model (GraphAlpha plan DR7 and MAR1).
//!
//! P(state today) ∝ P(today's data | state) × Σ P(state yesterday) × P(change). Fitted by Baum and Welch's method;
//! the Student-t with fixed degrees by the weights (ν + 1)/(ν + z²) of Liu and Rubin (1995), which also never lowers
//! the likelihood. Within a state the features are independent; a missing one has likelihood 1.
//! Only the forward filter is offered: probabilities smoothed with later days stay inside the fit and leave it
//! through no function, so no chart, decision or test can read the future.

use rand::{rngs::StdRng, Rng, SeedableRng};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use statrs::function::gamma::ln_gamma;

const ROUNDS: usize = 200;
const STARTS: u64 = 10;
/// Change of the log likelihood for each day at which the fit stops.
const TOL: f64 = 1e-6;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Law {
    /// Student-t with 5 degrees of freedom.
    T5,
    Normal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Model {
    pub laws: Vec<Law>,
    pub start: Vec<f64>,
    /// moves[i][j] = P(j today | i yesterday)
    pub moves: Vec<Vec<f64>>,
    /// location[state][feature], scale[state][feature]; states in rising order of the first feature's scale.
    pub location: Vec<Vec<f64>>,
    pub scale: Vec<Vec<f64>>,
    pub log_likelihood: f64,
    pub bic: f64,
    pub days: usize,
}

pub type Day = Vec<Option<f64>>;

fn ln_density(law: Law, x: f64, m: f64, s: f64) -> f64 {
    let z2 = ((x - m) / s).powi(2);
    match law {
        Law::Normal => -0.5 * (z2 + (2.0 * std::f64::consts::PI).ln()) - s.ln(),
        Law::T5 => ln_gamma(3.0) - ln_gamma(2.5) - 0.5 * (5.0 * std::f64::consts::PI).ln() - s.ln() - 3.0 * (z2 / 5.0).ln_1p(),
    }
}

impl Model {
    fn ln_b(&self, day: &Day, j: usize) -> f64 {
        day.iter().enumerate().filter_map(|(f, x)| x.map(|x| ln_density(self.laws[f], x, self.location[j][f], self.scale[j][f]))).sum()
    }

    /// Probabilities of the states before anything of the next day is seen.
    fn ahead(&self, p: &[f64]) -> Vec<f64> {
        (0..p.len()).map(|j| (0..p.len()).map(|i| p[i] * self.moves[i][j]).sum()).collect()
    }

    /// One session: prior from yesterday, likelihood of today. Returns (posterior, ln P(today)).
    pub fn step(&self, yesterday: Option<&[f64]>, day: &Day) -> (Vec<f64>, f64) {
        let prior = yesterday.map_or_else(|| self.start.clone(), |p| self.ahead(p));
        let l: Vec<f64> = (0..prior.len()).map(|j| self.ln_b(day, j)).collect();
        let top = l.iter().copied().fold(f64::MIN, f64::max);
        let mut p: Vec<f64> = prior.iter().zip(&l).map(|(a, b)| a * (b - top).exp()).collect();
        let sum: f64 = p.iter().sum();
        p.iter_mut().for_each(|x| *x /= sum);
        (p, top + sum.ln())
    }

    /// Forward probabilities of every day, each from the days up to it, and the log likelihood.
    pub fn filter(&self, days: &[Day]) -> (Vec<Vec<f64>>, f64) {
        let mut out: Vec<Vec<f64>> = Vec::with_capacity(days.len());
        let mut total = 0.0;
        for d in days {
            let (p, l) = self.step(out.last().map(|v| v.as_slice()), d);
            total += l;
            out.push(p);
        }
        (out, total)
    }

    pub fn check(&self) -> Result<(), String> {
        let k = self.start.len();
        let one = |v: &Vec<f64>| v.len() == k && v.iter().all(|x| (0.0..=1.0).contains(x)) && (v.iter().sum::<f64>() - 1.0).abs() < 1e-6;
        let f = self.laws.len();
        if k == 0 || !one(&self.start) || self.moves.len() != k || !self.moves.iter().all(one) {
            return Err("the probabilities of the model do not add to 1".into());
        }
        let shape = |v: &Vec<Vec<f64>>| v.len() == k && v.iter().all(|r| r.len() == f && r.iter().all(|x| x.is_finite()));
        if !shape(&self.location) || !shape(&self.scale) || self.scale.iter().flatten().any(|s| *s <= 0.0) {
            return Err("the model has an impossible location or scale".into());
        }
        Ok(())
    }

    /// One round of Baum and Welch. Returns the likelihood of the model before the change.
    fn improve(&mut self, days: &[Day], floor: &[f64]) -> f64 {
        let (n, k) = (days.len(), self.start.len());
        let mut b = vec![0.0; n * k];
        let mut a = vec![0.0; n * k];
        let mut c = vec![0.0; n];
        let mut total = 0.0;
        for t in 0..n {
            let l: Vec<f64> = (0..k).map(|j| self.ln_b(&days[t], j)).collect();
            let top = l.iter().copied().fold(f64::MIN, f64::max);
            for j in 0..k {
                b[t * k + j] = (l[j] - top).exp();
                let prior = if t == 0 { self.start[j] } else { (0..k).map(|i| a[(t - 1) * k + i] * self.moves[i][j]).sum() };
                a[t * k + j] = prior * b[t * k + j];
            }
            c[t] = a[t * k..(t + 1) * k].iter().sum();
            a[t * k..(t + 1) * k].iter_mut().for_each(|x| *x /= c[t]);
            total += top + c[t].ln();
        }
        let mut back = vec![1.0; k];
        let mut moves = vec![vec![1e-10; k]; k];
        let mut w = a.clone();
        for t in (0..n - 1).rev() {
            let mut before = vec![0.0; k];
            for i in 0..k {
                for j in 0..k {
                    let x = self.moves[i][j] * b[(t + 1) * k + j] * back[j] / c[t + 1];
                    before[i] += x;
                    moves[i][j] += a[t * k + i] * x;
                }
                w[t * k + i] = a[t * k + i] * before[i];
            }
            back = before;
        }
        self.start = w[..k].to_vec();
        let s: f64 = self.start.iter().sum();
        self.start.iter_mut().for_each(|x| *x /= s);
        for r in moves.iter_mut() {
            let s: f64 = r.iter().sum();
            r.iter_mut().for_each(|x| *x /= s);
        }
        self.moves = moves;
        for j in 0..k {
            for f in 0..self.laws.len() {
                let (m, s) = (self.location[j][f], self.scale[j][f]);
                let (mut wu, mut wux, mut wn) = (0.0, 0.0, 0.0);
                let weigh = |x: f64| if self.laws[f] == Law::T5 { 6.0 / (5.0 + ((x - m) / s).powi(2)) } else { 1.0 };
                for t in 0..n {
                    if let Some(x) = days[t][f] {
                        let g = w[t * k + j];
                        wn += g;
                        wu += g * weigh(x);
                        wux += g * weigh(x) * x;
                    }
                }
                if wn < 1e-6 {
                    continue;
                }
                let m2 = wux / wu;
                let ss: f64 = (0..n).filter_map(|t| days[t][f].map(|x| w[t * k + j] * weigh(x) * (x - m2).powi(2))).sum();
                self.location[j][f] = m2;
                self.scale[j][f] = (ss / wn).sqrt().max(floor[f]);
            }
        }
        total
    }

    fn order(&mut self) {
        let k = self.start.len();
        let mut i: Vec<usize> = (0..k).collect();
        i.sort_by(|&x, &y| self.scale[x][0].total_cmp(&self.scale[y][0]));
        self.start = i.iter().map(|&x| self.start[x]).collect();
        self.moves = i.iter().map(|&x| i.iter().map(|&y| self.moves[x][y]).collect()).collect();
        self.location = i.iter().map(|&x| self.location[x].clone()).collect();
        self.scale = i.iter().map(|&x| self.scale[x].clone()).collect();
    }
}

fn spread(days: &[Day], f: usize) -> Option<(f64, f64)> {
    let v: Vec<f64> = days.iter().filter_map(|d| d[f]).collect();
    if v.len() < 30 {
        return None;
    }
    let m = v.iter().sum::<f64>() / v.len() as f64;
    let s = (v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / v.len() as f64).sqrt();
    (s > 0.0 && s.is_finite()).then_some((m, s))
}

/// Best of ten starts. `floor[f]` is the smallest scale allowed. Err when no start converges.
pub fn fit(days: &[Day], laws: &[Law], states: usize, floor: &[f64], seed: u64) -> Result<Model, String> {
    let nf = laws.len();
    if !(1..=4).contains(&states) || nf == 0 || floor.len() != nf || days.iter().any(|d| d.len() != nf || d.iter().flatten().any(|x| !x.is_finite())) {
        return Err("one to four states and finite data with one value or gap for each feature are needed".into());
    }
    if days.len() < 100 * states {
        return Err(format!("{} days; {} are needed for {states} states", days.len(), 100 * states));
    }
    let whole: Vec<(f64, f64)> = (0..nf).map(|f| spread(days, f).ok_or_else(|| format!("feature {} has too few or equal values", f + 1))).collect::<Result<_, _>>()?;
    let run = |start: u64| -> Option<Model> {
        let mut g = StdRng::seed_from_u64(seed.wrapping_mul(1000) + start);
        let stay = 0.9 + 0.09 * g.random::<f64>();
        let off = if states > 1 { (1.0 - stay) / (states - 1) as f64 } else { 0.0 };
        let mut m = Model {
            laws: laws.to_vec(),
            start: vec![1.0 / states as f64; states],
            moves: (0..states).map(|i| (0..states).map(|j| if i == j { if states > 1 { stay } else { 1.0 } } else { off }).collect()).collect(),
            location: (0..states).map(|_| whole.iter().map(|w| w.0 + 0.5 * w.1 * (g.random::<f64>() - 0.5)).collect()).collect(),
            scale: (0..states).map(|j| whole.iter().zip(floor).map(|(w, lo)| (w.1 * 2f64.powf(j as f64 - 0.5 * (states - 1) as f64 + g.random::<f64>() - 0.5)).max(*lo)).collect()).collect(),
            log_likelihood: f64::MIN, bic: 0.0, days: days.len(),
        };
        for _ in 0..ROUNDS {
            let before = m.clone();
            let l = m.improve(days, floor);
            if !l.is_finite() {
                return None;
            }
            if l - before.log_likelihood < TOL * days.len() as f64 {
                return Some(Model { log_likelihood: l, ..before });
            }
            m.log_likelihood = l;
        }
        None
    };
    let mut m = (0..STARTS).into_par_iter().filter_map(run).max_by(|a, b| a.log_likelihood.total_cmp(&b.log_likelihood)).ok_or("not converged")?;
    let free = (states * states - 1 + 2 * states * nf) as f64;
    m.bic = -2.0 * m.log_likelihood + free * (days.len() as f64).ln();
    m.order();
    Ok(m)
}

#[derive(Debug, Clone, Serialize)]
pub struct Choice {
    pub states: usize,
    /// For 1, 2, … states: BIC on all days, and the mean log likelihood of a day in years the fit had not seen.
    pub bic: Vec<Option<f64>>,
    pub unseen: Vec<Option<f64>>,
}

/// How many states: the best score on unseen blocks, never more than BIC allows.
pub fn choose(days: &[Day], laws: &[Law], floor: &[f64], most: usize, block: usize, seed: u64) -> Result<Choice, String> {
    let first = days.len() / 2;
    if block == 0 || days.len() - first < block || first < 100 * most {
        return Err("too few days to test the number of states".into());
    }
    let bic: Vec<Option<f64>> = (1..=most).map(|k| fit(days, laws, k, floor, seed).ok().map(|m| m.bic)).collect();
    let cap = (0..most).filter(|&i| bic[i].is_some()).min_by(|&a, &b| bic[a].unwrap().total_cmp(&bic[b].unwrap())).ok_or("not converged")? + 1;
    let unseen: Vec<Option<f64>> = (1..=most).map(|k| {
        if k > cap {
            return None;
        }
        let (mut sum, mut n, mut from) = (0.0, 0usize, first);
        while from < days.len() {
            let to = (from + block).min(days.len());
            let m = fit(&days[..from], laws, k, floor, seed).ok()?;
            sum += m.filter(&days[..to]).1 - m.filter(&days[..from]).1;
            n += to - from;
            from = to;
        }
        Some(sum / n as f64)
    }).collect();
    let states = (0..cap).filter(|&i| unseen[i].is_some()).max_by(|&a, &b| unseen[a].unwrap().total_cmp(&unseen[b].unwrap())).ok_or("not converged")? + 1;
    Ok(Choice { states, bic, unseen })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand_distr::{Distribution, StandardNormal};

    fn model(stay: f64, scales: &[f64]) -> Model {
        let k = scales.len();
        let off = (1.0 - stay) / (k - 1) as f64;
        Model {
            laws: vec![Law::Normal], start: vec![1.0 / k as f64; k],
            moves: (0..k).map(|i| (0..k).map(|j| if i == j { stay } else { off }).collect()).collect(),
            location: vec![vec![0.0]; k], scale: scales.iter().map(|s| vec![*s]).collect(), log_likelihood: 0.0, bic: 0.0, days: 0,
        }
    }

    fn simulate(m: &Model, n: usize, seed: u64) -> (Vec<Day>, Vec<usize>) {
        let mut g = StdRng::seed_from_u64(seed);
        let mut s = 0;
        (0..n).map(|_| {
            let u: f64 = g.random();
            let mut c = 0.0;
            s = m.moves[s].iter().position(|p| { c += p; u < c }).unwrap_or(s);
            let z: f64 = StandardNormal.sample(&mut g);
            (vec![Some(m.location[s][0] + m.scale[s][0] * z)], s)
        }).unzip()
    }

    #[test]
    fn the_filter_equals_counting_every_path() {
        let mut m = model(0.9, &[0.5, 1.0, 2.0]);
        m.laws = vec![Law::T5];
        let x = [0.3, -1.2, 2.5, 0.1, f64::NAN, -0.7];
        let days: Vec<Day> = x.iter().map(|v| vec![(!v.is_nan()).then_some(*v)]).collect();
        let (p, l) = m.filter(&days);
        for t in 0..6 {
            let mut each = vec![0.0; 3];
            for path in 0..3usize.pow(t as u32 + 1) {
                let s: Vec<usize> = (0..=t).map(|i| path / 3usize.pow(i as u32) % 3).collect();
                let mut q = m.start[s[0]] * m.ln_b(&days[0], s[0]).exp();
                for i in 1..=t {
                    q *= m.moves[s[i - 1]][s[i]] * m.ln_b(&days[i], s[i]).exp();
                }
                each[s[t]] += q;
            }
            let sum: f64 = each.iter().sum();
            for j in 0..3 {
                assert!((p[t][j] - each[j] / sum).abs() < 1e-12);
            }
            if t == 5 {
                assert!((l - sum.ln()).abs() < 1e-12);
            }
        }
    }

    #[test]
    fn the_likelihood_never_falls_in_the_fit() {
        let (days, _) = simulate(&model(0.97, &[0.5, 2.0]), 1500, 4);
        for laws in [Law::Normal, Law::T5] {
            let mut m = model(0.8, &[0.9, 1.1]);
            m.laws = vec![laws];
            let l: Vec<f64> = (0..80).map(|_| m.improve(&days, &[1e-3])).collect();
            assert!(l.windows(2).all(|w| w[1] >= w[0] - 1e-9), "{laws:?}");
        }
    }

    #[test]
    fn known_states_are_recovered() {
        let truth = model(0.97, &[0.5, 2.0]);
        let (days, states) = simulate(&truth, 20_000, 7);
        let m = fit(&days, &[Law::Normal], 2, &[1e-3], 1).unwrap();
        for j in 0..2 {
            assert!((m.moves[j][j] - 0.97).abs() < 0.03 && (m.scale[j][0] / truth.scale[j][0] - 1.0).abs() < 0.03, "{m:?}");
        }
        m.check().unwrap();
        // calibration: of the days it gives 60 to 80%, that share is right
        let (p, _) = m.filter(&days);
        let near: Vec<(f64, bool)> = p.iter().zip(&states).filter(|(p, _)| (0.6..0.8).contains(&p[1])).map(|(p, s)| (p[1], *s == 1)).collect();
        let (said, was) = (near.iter().map(|x| x.0).sum::<f64>() / near.len() as f64, near.iter().filter(|x| x.1).count() as f64 / near.len() as f64);
        assert!(near.len() > 300 && (said - was).abs() < 4.0 * (0.21 / near.len() as f64).sqrt(), "{said} {was} {}", near.len());
    }

    #[test]
    fn a_day_without_data_and_a_plain_use_of_bayes() {
        // prior 30%, true alarm 100%, false alarm 66% → 39.4%
        let m = model(0.9, &[0.5, 2.0]);
        let (p, l) = m.step(Some(&[0.7, 0.3]), &vec![None]);
        assert!((p[1] - (0.7 * 0.1 + 0.3 * 0.9)).abs() < 1e-12 && l.abs() < 1e-12);
        let mut b = model(1.0, &[1.0, 1.0]);
        // one observation whose densities stand as 66 to 100
        b.location = vec![vec![0.0], vec![1.0]];
        let x = 0.5 + (1.0f64 / 0.66).ln();
        assert!((b.step(Some(&[0.7, 0.3]), &vec![Some(x)]).0[1] - 0.3 / (0.3 + 0.7 * 0.66)).abs() < 1e-12);
    }

    #[test]
    fn noise_does_not_get_a_second_state() {
        // 200 series without states; a second one may be chosen in at most 5%
        let many: usize = (0..200u64).into_par_iter().filter(|s| {
            let mut g = StdRng::seed_from_u64(1000 + s);
            let days: Vec<Day> = (0..600).map(|_| { let z: f64 = StandardNormal.sample(&mut g); vec![Some(z)] }).collect();
            choose(&days, &[Law::Normal], &[1e-3], 2, 150, *s).unwrap().states > 1
        }).count();
        assert!(many <= 10, "{many}");
    }

    #[test]
    fn real_states_are_chosen_and_bad_data_refused() {
        let (days, _) = simulate(&model(0.97, &[0.5, 2.0]), 2000, 3);
        assert_eq!(choose(&days, &[Law::Normal], &[1e-3], 3, 250, 1).unwrap().states, 2);
        assert!(fit(&days[..50], &[Law::Normal], 2, &[1e-3], 1).is_err());
        assert!(fit(&vec![vec![Some(1.0)]; 500], &[Law::Normal], 2, &[1e-3], 1).is_err());
        assert!(fit(&vec![vec![Some(f64::NAN)]; 500], &[Law::Normal], 2, &[1e-3], 1).is_err());
    }
}
