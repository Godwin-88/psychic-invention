//! Searching for a strategy without fooling ourselves (plan CR2, JR2, JR3).
//!
//! What luck gives. With N attempts without skill the best annual Sharpe ratio over y years is about
//! E_N/√y, E_N = (1 − γ)Φ⁻¹(1 − 1/N) + γΦ⁻¹(1 − 1/(Ne)) (Bailey & López de Prado 2014; Jansen ch. 8).
//! So y = E_N² years carry N attempts at a Sharpe ratio of 1: 1.92 for 7, 5.00 for 45.
//!
//! Many paths. Combinatorial purged cross-validation (López de Prado 2018, ch. 12): the days are cut into
//! B blocks in time order, every choice of k blocks is a test, and the test results of each block are joined
//! into B-over-k · k/B complete histories. A training day whose holding period reaches into a test block is
//! removed, and so is one horizon after the block.
//!
//! Chance that the search was overfitted (Bailey et al. 2017): the share of splits in which the variant that is
//! best in training lies below the median in the test.
//!
//! Fragile. Chan (*Quantitative Trading*, ch. 3): a result that falls apart when a parameter moves 20% is luck.
//! The chosen value is the middle of the good region, not its best point.

use super::selection::{dsr, expected_max_sharpe, sharpe_stats};
use serde::{Deserialize, Serialize};

pub const MAX_PARAMS: usize = 5;
pub const OBS_PER_PARAM: f64 = 252.0;
pub const MAX_OVERFIT: f64 = 0.30;
pub const MAX_LUCK: f64 = 1.0;
pub const FRAGILE_SHARE: f64 = 1.0 / 3.0;

/// Best annual Sharpe ratio that `n` attempts without skill give over `years`; 0 for one attempt.
pub fn luck(n: usize, years: f64) -> Result<f64, String> {
    if !(years.is_finite() && years > 0.0) {
        return Err("the history must be longer than nothing".into());
    }
    Ok(expected_max_sharpe(1.0, n) / years.sqrt())
}

/// Years of history at which luck alone stays at an annual Sharpe ratio of `level`.
pub fn years_needed(n: usize, level: f64) -> f64 {
    (expected_max_sharpe(1.0, n) / level).powi(2)
}

/// Variants that move together are fewer attempts: ρ̄ + (1 − ρ̄)·N with ρ̄ their mean correlation
/// (López de Prado 2018, ch. 8), never below the number of families.
pub fn effective_trials(returns: &[&[f64]], families: usize) -> usize {
    let n = returns.len();
    if n < 2 {
        return n.max(families).max(1);
    }
    // Σᵢⱼρᵢⱼ is the squared length of the sum of the standardised series.
    let t = returns.iter().map(|r| r.len()).min().unwrap_or(0);
    let mut total = vec![0.0; t];
    let mut used = 0usize;
    for r in returns {
        let m = r[..t].iter().sum::<f64>() / t as f64;
        let s = r[..t].iter().map(|x| (x - m).powi(2)).sum::<f64>().sqrt();
        if s > 0.0 {
            used += 1;
            total.iter_mut().zip(*r).for_each(|(a, x)| *a += (x - m) / s);
        }
    }
    if used < 2 {
        return families.max(1);
    }
    let u = used as f64;
    let rho = ((total.iter().map(|x| x * x).sum::<f64>() - u) / (u * (u - 1.0))).clamp(0.0, 1.0);
    ((rho + (1.0 - rho) * u - 1e-9).ceil() as usize).max(families).max(1)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Split {
    pub test_blocks: Vec<usize>,
    pub train: Vec<usize>,
    pub test: Vec<usize>,
}

/// Every choice of `k` of `blocks` time blocks as test, with overlap removed and a gap of one horizon.
pub fn splits(n: usize, blocks: usize, k: usize, horizon: usize) -> Result<Vec<Split>, String> {
    if !(2..=12).contains(&blocks) || k == 0 || k >= blocks || n < blocks * (horizon + 2) {
        return Err(format!("{n} days cannot be cut into {blocks} blocks with a horizon of {horizon}"));
    }
    let edge = |b: usize| b * n / blocks;
    let mut out = vec![];
    for mask in 0u32..(1 << blocks) {
        if mask.count_ones() as usize != k {
            continue;
        }
        let chosen: Vec<usize> = (0..blocks).filter(|b| mask & (1 << b) != 0).collect();
        let in_test = |i: usize| chosen.iter().any(|&b| i >= edge(b) && i < edge(b + 1));
        // The holding period of day i is i..=i+horizon.
        let touches = |i: usize| {
            chosen.iter().any(|&b| {
                let (lo, hi) = (edge(b), edge(b + 1));
                i < hi + horizon && i + horizon >= lo
            })
        };
        out.push(Split {
            train: (0..n).filter(|&i| !touches(i)).collect(),
            test: (0..n).filter(|&i| in_test(i)).collect(),
            test_blocks: chosen,
        });
    }
    out.sort_by(|a, b| a.test_blocks.cmp(&b.test_blocks));
    Ok(out)
}

fn sharpe_at(r: &[f64], idx: &[usize]) -> f64 {
    let n = idx.len() as f64;
    if n < 2.0 {
        return 0.0;
    }
    let m = idx.iter().map(|&i| r[i]).sum::<f64>() / n;
    let v = idx.iter().map(|&i| (r[i] - m).powi(2)).sum::<f64>() / (n - 1.0);
    if v > 0.0 {
        m / v.sqrt()
    } else {
        0.0
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Variant {
    #[serde(default)]
    pub params: Vec<f64>,
    /// Net result of each period; the same periods for every variant.
    pub returns: Vec<f64>,
}

fn six() -> usize {
    6
}
fn two() -> usize {
    2
}
fn one() -> usize {
    1
}

#[derive(Debug, Clone, Deserialize)]
pub struct SearchRequest {
    pub variants: Vec<Variant>,
    pub periods_per_year: f64,
    /// Periods one position is held.
    #[serde(default = "one")]
    pub horizon: usize,
    /// Attempts on this data logged by earlier searches.
    #[serde(default)]
    pub earlier_trials: usize,
    #[serde(default = "one")]
    pub families: usize,
    /// The annual Sharpe ratio the search hopes for.
    #[serde(default)]
    pub target: Option<f64>,
    /// Independent observations behind the record (its effective count, not its days).
    #[serde(default)]
    pub independent: Option<f64>,
    #[serde(default = "six")]
    pub blocks: usize,
    #[serde(default = "two")]
    pub test_blocks: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Neighbours {
    pub count: usize,
    pub weak: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchResult {
    pub trials: usize,
    pub effective_trials: usize,
    pub years: f64,
    /// The best annual Sharpe ratio that luck alone gives.
    pub luck: f64,
    pub years_needed: f64,
    pub sharpe: Vec<f64>,
    pub best: usize,
    /// The middle of the good region.
    pub chosen: usize,
    pub neighbours: Neighbours,
    pub overfit: Option<f64>,
    pub paths: Vec<f64>,
    pub path_median: Option<f64>,
    pub path_worst: Option<f64>,
    /// Probability that the chosen variant's Sharpe ratio beats what luck gives.
    pub dsr: f64,
    /// Half of the tested Sharpe ratio, until the live record is long enough.
    pub expected_live: f64,
    pub refused: Vec<String>,
}

/// Before a search starts: may it start at all?
pub fn allowed(n: usize, years: f64, target: Option<f64>, params: usize, independent: f64) -> Result<Vec<String>, String> {
    let l = luck(n, years)?;
    let mut no = vec![];
    if params > MAX_PARAMS {
        no.push(format!("{params} free parameters; at most {MAX_PARAMS}"));
    }
    if params > 0 && independent < OBS_PER_PARAM * params as f64 {
        no.push(format!("{independent:.0} independent observations for {params} parameters; {:.0} are needed", OBS_PER_PARAM * params as f64));
    }
    if l > MAX_LUCK {
        no.push(format!("{n} attempts on {years:.1} years: luck alone gives a Sharpe ratio of {l:.2}; {:.1} years are needed", years_needed(n, MAX_LUCK)));
    } else if let Some(t) = target.filter(|t| l > 0.5 * t) {
        no.push(format!("luck alone gives a Sharpe ratio of {l:.2}, more than half of the {t:.2} hoped for"));
    }
    Ok(no)
}

/// Variants whose every parameter is within 20% of `at`, or the next value on the grid if none is.
fn neighbours(v: &[Variant], at: usize) -> Vec<usize> {
    let p = &v[at].params;
    let axis = |d: usize| -> Vec<f64> {
        let mut a: Vec<f64> = v.iter().map(|x| x.params[d]).collect();
        a.sort_by(f64::total_cmp);
        a.dedup();
        a
    };
    let near: Vec<(f64, f64)> = (0..p.len())
        .map(|d| {
            let a = axis(d);
            let i = a.iter().position(|x| *x == p[d]).unwrap();
            let (lo, hi) = (a[i.saturating_sub(1)], a[(i + 1).min(a.len() - 1)]);
            let w = 0.2 * p[d].abs() + 1e-12;
            (lo.min(p[d] - w), hi.max(p[d] + w))
        })
        .collect();
    (0..v.len())
        .filter(|&j| j != at && (0..p.len()).all(|d| v[j].params[d] >= near[d].0 && v[j].params[d] <= near[d].1))
        .collect()
}

pub fn judge(r: &SearchRequest) -> Result<SearchResult, String> {
    let n = r.variants.first().map(|v| v.returns.len()).unwrap_or(0);
    let np = r.variants.first().map(|v| v.params.len()).unwrap_or(0);
    if n < 3 || r.variants.iter().any(|v| v.returns.len() != n || v.params.len() != np) {
        return Err("every variant needs the same periods (3 at least) and the same parameters".into());
    }
    if r.variants.iter().any(|v| v.returns.iter().chain(&v.params).any(|x| !x.is_finite())) {
        return Err("a result or a parameter is not a number".into());
    }
    if !(r.periods_per_year.is_finite() && r.periods_per_year > 0.0) {
        return Err("periods_per_year must be positive".into());
    }
    let years = n as f64 / r.periods_per_year;
    let series: Vec<&[f64]> = r.variants.iter().map(|v| &v.returns[..]).collect();
    let trials = r.variants.len() + r.earlier_trials;
    let effective = effective_trials(&series, r.families) + r.earlier_trials;
    let all: Vec<usize> = (0..n).collect();
    let sr: Vec<f64> = series.iter().map(|x| sharpe_at(x, &all)).collect();
    let annual = r.periods_per_year.sqrt();
    let best = (0..sr.len()).max_by(|a, b| sr[*a].total_cmp(&sr[*b])).unwrap();

    // The middle of the good region: of the variants at half the best or more, the one whose own
    // neighbourhood is best on average.
    let around: Vec<Vec<usize>> = (0..sr.len()).map(|i| if np == 0 { vec![] } else { neighbours(&r.variants, i) }).collect();
    let mean_around = |i: usize| (sr[i] + around[i].iter().map(|&j| sr[j]).sum::<f64>()) / (1 + around[i].len()) as f64;
    let chosen = (0..sr.len())
        .filter(|&i| sr[best] <= 0.0 || sr[i] >= 0.5 * sr[best])
        .max_by(|a, b| mean_around(*a).total_cmp(&mean_around(*b)))
        .unwrap_or(best);
    let weak = around[chosen].iter().filter(|&&j| sr[j] < 0.5 * sr[chosen]).count();

    let mut refused = allowed(effective, years, r.target, np, r.independent.unwrap_or(n as f64 / r.horizon.max(1) as f64))?;
    if !around[chosen].is_empty() && weak as f64 > FRAGILE_SHARE * around[chosen].len() as f64 {
        refused.push(format!("fragile: {weak} of {} neighbours lose more than half of the result", around[chosen].len()));
    }

    let (mut overfit, mut paths) = (None, vec![]);
    if r.variants.len() > 1 {
        let cut = splits(n, r.blocks, r.test_blocks, r.horizon)?;
        let mut below = 0.0;
        // results[b][i]: the i-th time block b was tested, with the variant chosen without it
        let mut joined: Vec<Vec<(usize, usize)>> = vec![vec![]; r.blocks];
        for s in &cut {
            let pick = (0..sr.len())
                .max_by(|a, b| sharpe_at(series[*a], &s.train).total_cmp(&sharpe_at(series[*b], &s.train)))
                .unwrap();
            let out: Vec<f64> = series.iter().map(|x| sharpe_at(x, &s.test)).collect();
            let lower = out.iter().filter(|x| **x < out[pick]).count() as f64;
            let same = out.iter().filter(|x| **x == out[pick]).count() as f64;
            let rank = (lower + 0.5 * (same + 1.0)) / (out.len() as f64 + 1.0);
            below += if rank < 0.5 { 1.0 } else if rank == 0.5 { 0.5 } else { 0.0 };
            s.test_blocks.iter().for_each(|&b| joined[b].push((b, pick)));
        }
        let share = below / cut.len() as f64;
        if share > MAX_OVERFIT {
            refused.push(format!("in {:.0}% of the splits the best variant in training was below the middle in the test", 100.0 * share));
        }
        overfit = Some(share);
        for p in 0..joined[0].len() {
            let whole: Vec<f64> = (0..r.blocks)
                .flat_map(|b| {
                    let pick = joined[b][p].1;
                    (b * n / r.blocks..(b + 1) * n / r.blocks).map(move |i| (pick, i)).collect::<Vec<_>>()
                })
                .map(|(v, i)| series[v][i])
                .collect();
            paths.push(sharpe_at(&whole, &all) * annual);
        }
    }
    let mut sorted = paths.clone();
    sorted.sort_by(f64::total_cmp);
    let m = sorted.len();
    let d = sharpe_stats(series[chosen]).map(|s| dsr(&s, effective, None).0).unwrap_or(0.0);
    Ok(SearchResult {
        trials,
        effective_trials: effective,
        years,
        luck: luck(effective, years)?,
        years_needed: years_needed(effective, MAX_LUCK),
        sharpe: sr.iter().map(|x| x * annual).collect(),
        best,
        chosen,
        neighbours: Neighbours { count: around[chosen].len(), weak },
        overfit,
        path_median: (m > 0).then(|| 0.5 * (sorted[(m - 1) / 2] + sorted[m / 2])),
        path_worst: sorted.first().copied(),
        paths,
        dsr: d,
        expected_live: 0.5 * sr[chosen] * annual,
        refused,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{rngs::StdRng, Rng, SeedableRng};
    use rand_distr::StandardNormal;

    fn noise(rng: &mut StdRng, n: usize, sharpe: f64) -> Vec<f64> {
        (0..n).map(|_| 0.01 * (rng.sample::<f64, _>(StandardNormal) + sharpe / 252f64.sqrt())).collect()
    }
    fn req(v: Vec<Variant>) -> SearchRequest {
        SearchRequest { variants: v, periods_per_year: 252.0, horizon: 1, earlier_trials: 0, families: 1, target: None, independent: None, blocks: 6, test_blocks: 2 }
    }

    #[test]
    fn jansen_ch8_two_years_carry_seven_attempts_and_five_years_forty_five() {
        assert!((years_needed(7, 1.0) - 1.92).abs() < 0.005, "{}", years_needed(7, 1.0));
        assert!((years_needed(45, 1.0) - 5.00).abs() < 0.005, "{}", years_needed(45, 1.0));
        assert_eq!(years_needed(1, 1.0), 0.0);
        assert!(allowed(1, 0.1, None, 0, 0.0).unwrap().is_empty());
        assert_eq!(allowed(45, 2.0, None, 1, 504.0).unwrap().len(), 1);
        assert!(allowed(45, 5.1, None, 1, 1285.0).unwrap().is_empty());
        assert_eq!(allowed(7, 10.0, Some(0.5), 1, 2520.0).unwrap().len(), 1, "half the target");
        assert!(allowed(7, f64::NAN, None, 0, 0.0).is_err());
    }

    #[test]
    fn a_sixth_parameter_and_too_few_observations_are_refused() {
        assert_eq!(allowed(1, 20.0, None, 6, 5040.0).unwrap().len(), 1);
        assert_eq!(allowed(1, 20.0, None, 5, 1259.0).unwrap().len(), 1);
        assert!(allowed(1, 20.0, None, 5, 1260.0).unwrap().is_empty());
    }

    #[test]
    fn six_blocks_give_fifteen_splits_and_five_paths_without_overlap() {
        for h in [1usize, 5, 21] {
            let n = 2520;
            let s = splits(n, 6, 2, h).unwrap();
            assert_eq!(s.len(), 15);
            for x in &s {
                let t: std::collections::HashSet<usize> = x.test.iter().copied().collect();
                // neither the holding period of a training day nor that of a test day reaches into the other
                assert!(x.train.iter().all(|&i| (i..=i + h).all(|j| !t.contains(&j)) && (i.saturating_sub(h - 1)..=i).all(|j| !t.contains(&j))));
            }
            for b in 0..6 {
                assert_eq!(s.iter().filter(|x| x.test_blocks.contains(&b)).count(), 5);
            }
        }
        let mut rng = StdRng::seed_from_u64(1);
        let v = (0..4).map(|i| Variant { params: vec![i as f64], returns: noise(&mut rng, 1260, 0.0) }).collect();
        assert_eq!(judge(&req(v)).unwrap().paths.len(), 5);
        assert!(splits(20, 6, 2, 5).is_err());
    }

    #[test]
    fn on_noise_the_share_is_a_half_and_skill_is_rarely_reported() {
        // 400 searches of 16 rules over 5 years. The 15 splits of one search are dependent; the standard error
        // of the mean share over searches is measured, about .012, so ±.05 is 4 of them.
        let mut rng = StdRng::seed_from_u64(11);
        let (mut share, mut skill) = (0.0, 0);
        for _ in 0..400 {
            let v = (0..16).map(|_| Variant { params: vec![], returns: noise(&mut rng, 1260, 0.0) }).collect();
            let r = judge(&req(v)).unwrap();
            share += r.overfit.unwrap() / 400.0;
            skill += (r.dsr > 0.95) as usize;
        }
        assert!((share - 0.5).abs() < 0.05, "{share}");
        assert!(skill <= 20, "{skill} of 400 (5% at most)");
    }

    /// Share of 200 searches over `years` that pass: one rule with this true Sharpe ratio among 15 without skill.
    fn passes(sharpe: f64, years: usize) -> f64 {
        let mut rng = StdRng::seed_from_u64(5);
        (0..200)
            .filter(|_| {
                let v = (0..16).map(|i| Variant { params: vec![], returns: noise(&mut rng, 252 * years, if i == 3 { sharpe } else { 0.0 }) }).collect();
                judge(&req(v)).unwrap().overfit.unwrap() <= MAX_OVERFIT
            })
            .count() as f64
            / 200.0
    }

    #[test]
    fn a_real_rule_is_mostly_let_through() {
        // The price of the 30% rule: in 6.7 years of training a true ratio of 1 (z = 2.6) is beaten by the best of 15
        // noises (1.7 on average) one time in five. Standard error of each share: 3% at most.
        let (one, more) = (passes(1.0, 10), passes(1.5, 10));
        println!("passes: {one} at 1.0, {more} at 1.5; on noise {}", passes(0.0, 10));
        assert!(one > 0.68 && more > 0.92 && passes(0.0, 10) < 0.35);
    }

    #[test]
    fn the_middle_of_the_good_region_is_chosen_and_a_lonely_peak_is_fragile() {
        // The same noise for all; only the mean differs, so the order of the Sharpe ratios is exact.
        let mut rng = StdRng::seed_from_u64(3);
        let base = noise(&mut rng, 2520, 0.0);
        let m = base.iter().sum::<f64>() / 2520.0;
        let with = |sr: &[f64]| -> Vec<Variant> {
            sr.iter().enumerate().map(|(i, s)| Variant { params: vec![10.0 + i as f64 * 10.0], returns: base.iter().map(|x| x - m + s * 0.01 / 252f64.sqrt()).collect() }).collect()
        };
        let plateau = judge(&req(with(&[0.0, 0.9, 1.0, 1.05, 0.9, 0.1]))).unwrap();
        assert_eq!((plateau.best, plateau.chosen), (3, 2));
        assert!(!plateau.refused.iter().any(|x| x.starts_with("fragile")));
        let peak = judge(&req(with(&[0.0, 0.1, 1.5, 0.1, 0.0, 0.0]))).unwrap();
        assert_eq!(peak.chosen, 2);
        assert!(peak.refused.iter().any(|x| x.starts_with("fragile")), "{:?}", peak.refused);
    }

    #[test]
    fn copies_of_one_rule_are_one_attempt() {
        let mut rng = StdRng::seed_from_u64(9);
        let a = noise(&mut rng, 1000, 0.0);
        assert_eq!(effective_trials(&[&a, &a, &a], 1), 1);
        assert_eq!(effective_trials(&[&a, &a, &a], 2), 2);
        let b: Vec<Vec<f64>> = (0..10).map(|_| noise(&mut rng, 5000, 0.0)).collect();
        let refs: Vec<&[f64]> = b.iter().map(|x| &x[..]).collect();
        assert!(effective_trials(&refs, 1) >= 9);
    }
}
