//! What moves the names together: principal components, exposures, and the risk of a book by cause (plan PCR2, FPR2, FPR3).
//!
//! Every series is joined by date before it comes here: a missing value is an error and never a zero.

use serde::{Deserialize, Serialize};

fn complete(series: &[Vec<f64>]) -> Result<usize, String> {
    let t = series.first().map_or(0, Vec::len);
    if series.iter().any(|s| s.len() != t || s.iter().any(|x| !x.is_finite())) {
        return Err("the series must cover the same days without gaps".into());
    }
    Ok(t)
}

fn centred(x: &[f64]) -> Vec<f64> {
    let m = x.iter().sum::<f64>() / x.len() as f64;
    x.iter().map(|v| v - m).collect()
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

#[derive(Debug, Clone, Serialize)]
pub struct Components {
    /// loadings[k][name], each of length 1; the largest entry is positive
    pub loadings: Vec<Vec<f64>>,
    /// Variance along each component, divisor n − 1, largest first; the eigenvalues of the covariance matrix.
    pub variances: Vec<f64>,
    /// scores[k][day]
    pub scores: Vec<Vec<f64>>,
}

/// Principal components by the singular value decomposition of the centred data, one-sided Jacobi (Hestenes 1958; Golub &
/// Van Loan § 8.6.3): columns are turned in pairs until all are at right angles. The covariance matrix is never formed, so
/// small components keep their digits. series[name][day].
pub fn pca(series: &[Vec<f64>]) -> Result<Components, String> {
    let (n, t) = (series.len(), complete(series)?);
    if n < 2 || t < 2 {
        return Err("principal components need two names and two days".into());
    }
    let mut u: Vec<Vec<f64>> = series.iter().map(|s| centred(s)).collect();
    if let Some(i) = u.iter().zip(series).position(|(c, s)| dot(c, c).sqrt() <= 1e-14 * dot(s, s).sqrt()) {
        return Err(format!("series {i} never moves"));
    }
    let mut v: Vec<Vec<f64>> = (0..n).map(|i| (0..n).map(|j| f64::from(i == j)).collect()).collect();
    // With more names than days some directions are empty: what is left in them is rounding, and turning it never ends.
    let empty = 1e-28 * u.iter().map(|c| dot(c, c)).sum::<f64>();
    let mut still = false;
    for _ in 0..60 {
        still = true;
        for i in 0..n {
            for j in i + 1..n {
                let (a, b, g) = (dot(&u[i], &u[i]), dot(&u[j], &u[j]), dot(&u[i], &u[j]));
                if g.abs() <= 1e-15 * (a * b).sqrt() || a.min(b) <= empty {
                    continue;
                }
                still = false;
                let z = (b - a) / (2.0 * g);
                let tan = z.signum() / (z.abs() + (1.0 + z * z).sqrt());
                let c = 1.0 / (1.0 + tan * tan).sqrt();
                let s = c * tan;
                for m in [&mut u, &mut v] {
                    let (left, right) = m.split_at_mut(j);
                    for (x, y) in left[i].iter_mut().zip(right[0].iter_mut()) {
                        (*x, *y) = (c * *x - s * *y, s * *x + c * *y);
                    }
                }
            }
        }
        if still {
            break;
        }
    }
    if !still {
        return Err("the components did not settle in 60 rounds".into());
    }
    let mut order: Vec<(f64, usize)> = u.iter().enumerate().map(|(i, c)| (dot(c, c) / (t as f64 - 1.0), i)).collect();
    order.sort_by(|a, b| b.0.total_cmp(&a.0));
    order.truncate(n.min(t - 1));
    let sign = |i: usize| v[i].iter().copied().max_by(|a, b| a.abs().total_cmp(&b.abs())).unwrap().signum();
    Ok(Components {
        variances: order.iter().map(|o| o.0).collect(),
        loadings: order.iter().map(|o| v[o.1].iter().map(|x| x * sign(o.1)).collect()).collect(),
        scores: order.iter().map(|o| u[o.1].iter().map(|x| x * sign(o.1)).collect()).collect(),
    })
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExposureRequest {
    pub returns: Vec<Vec<f64>>,
    pub market: Vec<f64>,
    /// Returns of each sector's fund; `sector[i]` is the fund of name i, none for a name without one (a fund, a coin).
    #[serde(default)]
    pub funds: Vec<Vec<f64>>,
    #[serde(default)]
    pub sector: Vec<Option<usize>>,
    /// Style figures (size, momentum, volatility), styles[k][name]; none: not known for that name.
    #[serde(default)]
    pub styles: Vec<Vec<Option<f64>>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Exposures {
    pub market: Vec<f64>,
    /// γ on the part of the sector fund that the market does not explain
    pub sector: Vec<Option<f64>>,
    pub styles: Vec<Vec<Option<f64>>>,
    /// Daily variance that neither market nor sector explains.
    pub own_variance: Vec<f64>,
}

/// β by least squares, moved one third of the way to 1 (Vasicek 1973 with a fixed weight; Blume 1971).
fn towards_one(slope: f64) -> f64 {
    slope * 2.0 / 3.0 + 1.0 / 3.0
}

/// r = a + β·r_market + γ·(r_sector − β_sector·r_market) + own. The sector leg is at right angles to the market, so the two
/// slopes may be measured one after the other. Styles are ranked among the names that have one and scaled to mean 0, spread 1.
pub fn exposures(r: &ExposureRequest) -> Result<Exposures, String> {
    let n = r.returns.len();
    let t = complete(&r.returns)?;
    if n == 0 || t < 60 || r.market.len() != t || r.funds.iter().any(|f| f.len() != t) || r.market.iter().chain(r.funds.iter().flatten()).any(|x| !x.is_finite()) {
        return Err("exposures need 60 shared days of every name, the market and the sector funds".into());
    }
    if !(r.sector.is_empty() || r.sector.len() == n) || r.sector.iter().flatten().any(|k| *k >= r.funds.len()) || r.styles.iter().any(|s| s.len() != n) {
        return Err("a sector or a style does not fit the names".into());
    }
    let m = centred(&r.market);
    let mm = dot(&m, &m);
    if mm <= 0.0 {
        return Err("the market never moves".into());
    }
    let legs: Vec<Vec<f64>> = r.funds.iter().map(|f| { let f = centred(f); let b = dot(&f, &m) / mm; f.iter().zip(&m).map(|(x, y)| x - b * y).collect() }).collect();
    let mut out = Exposures { market: vec![], sector: vec![], styles: vec![], own_variance: vec![] };
    for (i, x) in r.returns.iter().enumerate() {
        let x = centred(x);
        let beta = dot(&x, &m) / mm;
        let leg = r.sector.get(i).copied().flatten().map(|k| &legs[k]).filter(|l| dot(l, l) > 1e-12 * mm);
        let gamma = leg.map(|l| dot(&x, l) / dot(l, l));
        let own: f64 = (0..t).map(|d| (x[d] - beta * m[d] - gamma.map_or(0.0, |g| g * leg.unwrap()[d])).powi(2)).sum();
        out.market.push(towards_one(beta));
        out.sector.push(gamma.map(towards_one));
        out.own_variance.push(own / (t as f64 - 2.0 - f64::from(u8::from(gamma.is_some()))));
    }
    out.styles = r.styles.iter().map(|s| ranked(s)).collect();
    Ok(out)
}

/// Ranks of the known values (ties share theirs), scaled to mean 0 and spread 1.
fn ranked(x: &[Option<f64>]) -> Vec<Option<f64>> {
    let known: Vec<f64> = x.iter().flatten().copied().filter(|v| v.is_finite()).collect();
    let rank = |v: f64| known.iter().filter(|k| **k < v).count() as f64 + 0.5 * known.iter().filter(|k| **k == v).count() as f64;
    let ranks: Vec<f64> = known.iter().map(|v| rank(*v)).collect();
    let mean = ranks.iter().sum::<f64>() / ranks.len().max(1) as f64;
    let sd = (ranks.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / ranks.len().max(1) as f64).sqrt();
    x.iter().map(|v| v.filter(|v| v.is_finite() && sd > 0.0).map(|v| (rank(v) - mean) / sd)).collect()
}

#[derive(Debug, Clone, Deserialize)]
pub struct CauseRequest {
    pub weights: Vec<f64>,
    pub covariance: Vec<Vec<f64>>,
    /// loads[factor][name]: how far the name moves with one unit of the factor
    pub loads: Vec<Vec<f64>>,
    pub factor_covariance: Vec<Vec<f64>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Causes {
    /// Share of the variance that each factor carries; the last one is the names' own risk. They add up to 1.
    pub shares: Vec<f64>,
    /// Share of the variance that each name carries: wᵢ(Σw)ᵢ/σ².
    pub names: Vec<f64>,
    /// 1/Σ share² over the principal components of the book: how many separate bets it is.
    pub bets: f64,
    pub volatility: f64,
}

/// shareₖ = xₖ·(Σ_F x)ₖ/σ² with x = Bᵀw (Euler: variance is homogeneous of degree two, so the parts add up).
pub fn causes(r: &CauseRequest) -> Result<Causes, String> {
    let (n, k) = (r.weights.len(), r.loads.len());
    super::portfolio::cholesky(&r.covariance)?;
    if r.covariance.len() != n || r.factor_covariance.len() != k || r.loads.iter().any(|l| l.len() != n) || r.factor_covariance.iter().any(|f| f.len() != k) {
        return Err("weights, covariance and factors do not fit together".into());
    }
    let times = |m: &[Vec<f64>], x: &[f64]| m.iter().map(|row| dot(row, x)).collect::<Vec<f64>>();
    let sw = times(&r.covariance, &r.weights);
    let total = dot(&sw, &r.weights);
    if !(total.is_finite() && total > 0.0) {
        return Err("an empty book has no risk to divide".into());
    }
    let x: Vec<f64> = r.loads.iter().map(|l| dot(l, &r.weights)).collect();
    let mut shares: Vec<f64> = times(&r.factor_covariance, &x).iter().zip(&x).map(|(a, b)| a * b / total).collect();
    shares.push(1.0 - shares.iter().sum::<f64>());
    // wᵀΣw = Σ λₖ(vₖᵀw)²: eigenvectors of Σ by Jacobi on L's columns, since Σ = LLᵀ.
    let l = super::portfolio::cholesky(&r.covariance)?;
    let parts = if n < 2 { vec![1.0] } else { directions(&l).iter().map(|c| dot(c, &r.weights).powi(2) / total).collect() };
    Ok(Causes { shares, names: sw.iter().zip(&r.weights).map(|(a, b)| a * b / total).collect(), bets: 1.0 / parts.iter().map(|p| p * p).sum::<f64>(), volatility: total.sqrt() })
}

/// √λₖ·vₖ of Σ = LLᵀ: the columns of L turned until they stand at right angles.
fn directions(l: &[Vec<f64>]) -> Vec<Vec<f64>> {
    let n = l.len();
    let mut c: Vec<Vec<f64>> = (0..n).map(|k| (0..n).map(|i| l[i][k]).collect()).collect();
    for _ in 0..60 {
        let mut still = true;
        for i in 0..n {
            for j in i + 1..n {
                let (a, b, g) = (dot(&c[i], &c[i]), dot(&c[j], &c[j]), dot(&c[i], &c[j]));
                if g == 0.0 || g.abs() <= 1e-14 * (a * b).sqrt() {
                    continue;
                }
                still = false;
                let z = (b - a) / (2.0 * g);
                let tan = z.signum() / (z.abs() + (1.0 + z * z).sqrt());
                let cos = 1.0 / (1.0 + tan * tan).sqrt();
                let (left, right) = c.split_at_mut(j);
                for (x, y) in left[i].iter_mut().zip(right[0].iter_mut()) {
                    (*x, *y) = (cos * *x - cos * tan * *y, cos * tan * *x + cos * *y);
                }
            }
        }
        if still {
            break;
        }
    }
    c
}

/// Components of a new fit with the names of the last one (GraphAlpha plan PCR1).
#[derive(Debug, Clone, Serialize)]
pub struct Matched {
    /// new[k] is the last fit's factor that component k of the new fit continues; none: there was no such factor.
    pub continues: Vec<Option<usize>>,
    /// +1, or −1 where the new component has to be turned round.
    pub sign: Vec<f64>,
    /// |cosine| with the factor it continues. Under .9 it is another factor, and its history starts again.
    pub likeness: Vec<f64>,
    pub changed: Vec<bool>,
    /// Neighbours whose variances differ by less than 10%: only the plane they span is known, not the two directions.
    pub pairs: Vec<(usize, usize)>,
}

pub const SAME_FACTOR: f64 = 0.9;
pub const PAIR: f64 = 0.10;

/// Both fits over the same names in the same order. One-to-one, with the largest sum of |cosine|.
pub fn matched(last: &[Vec<f64>], new: &[Vec<f64>], variances: &[f64]) -> Result<Matched, String> {
    let m = new.first().map_or(0, Vec::len);
    if m == 0 || variances.len() != new.len() || last.iter().chain(new).any(|v| v.len() != m || v.iter().any(|x| !x.is_finite()) || dot(v, v) <= 0.0) {
        return Err("two sets of loadings over the same names are needed".into());
    }
    let cos = |a: &[f64], b: &[f64]| (dot(a, b) / (dot(a, a) * dot(b, b)).sqrt()).clamp(-1.0, 1.0);
    let c: Vec<Vec<f64>> = new.iter().map(|n| last.iter().map(|l| cos(n, l)).collect()).collect();
    let to = assign(&c.iter().map(|r| r.iter().map(|v| v.abs()).collect()).collect::<Vec<Vec<f64>>>());
    let likeness: Vec<f64> = to.iter().enumerate().map(|(i, j)| j.map_or(0.0, |j| c[i][j].abs())).collect();
    let largest = |v: &[f64]| v.iter().fold(0.0f64, |a, b| if b.abs() > a.abs() { *b } else { a });
    let sign = to.iter().enumerate().map(|(i, j)| match j {
        Some(j) if c[i][*j] != 0.0 => c[i][*j].signum(),
        _ => largest(&new[i]).signum(),
    }).collect();
    let pairs = (1..new.len()).filter(|k| variances[k - 1] > 0.0 && (variances[k - 1] - variances[*k]) / variances[k - 1] < PAIR).map(|k| (k - 1, k)).collect();
    Ok(Matched { changed: likeness.iter().map(|v| *v < SAME_FACTOR).collect(), continues: to, sign, likeness, pairs })
}

/// One column for each row with the largest sum (Kuhn 1955; shortest augmenting paths with potentials). Rows beyond the
/// number of columns get none.
fn assign(gain: &[Vec<f64>]) -> Vec<Option<usize>> {
    let (rows, cols) = (gain.len(), gain.first().map_or(0, Vec::len));
    let n = rows.max(cols);
    let cost = |i: usize, j: usize| if i < rows && j < cols { -gain[i][j] } else { 0.0 };
    let (mut u, mut v, mut row, mut way) = (vec![0.0; n + 1], vec![0.0; n + 1], vec![0usize; n + 1], vec![0usize; n + 1]);
    for i in 1..=n {
        row[0] = i;
        let (mut at, mut least, mut used) = (0, vec![f64::INFINITY; n + 1], vec![false; n + 1]);
        while row[at] != 0 {
            used[at] = true;
            let (mut step, mut next) = (f64::INFINITY, 0);
            for j in 1..=n {
                if used[j] {
                    continue;
                }
                let d = cost(row[at] - 1, j - 1) - u[row[at]] - v[j];
                if d < least[j] {
                    (least[j], way[j]) = (d, at);
                }
                if least[j] < step {
                    (step, next) = (least[j], j);
                }
            }
            for j in 0..=n {
                if used[j] {
                    u[row[j]] += step;
                    v[j] -= step;
                } else {
                    least[j] -= step;
                }
            }
            at = next;
        }
        while at != 0 {
            row[at] = row[way[at]];
            at = way[at];
        }
    }
    let mut out = vec![None; rows];
    (1..=cols).filter(|j| row[*j] <= rows).for_each(|j| out[row[j] - 1] = Some(j - 1));
    out
}

/// What is left of a return when market and sector are taken out (GraphAlpha plan QMR1):
/// r − β·r_SPY − γ·(r_sector − β_sector·r_SPY), all over the same days.
pub fn relative(own: f64, market: f64, sector: Option<f64>, beta: f64, gamma: Option<f64>, beta_sector: Option<f64>) -> Result<f64, String> {
    let leg = match (sector, gamma, beta_sector) {
        (Some(s), Some(g), Some(b)) => g * (s - b * market),
        (None, None, None) => 0.0,
        _ => return Err("a sector needs its return, its slope and its own beta".into()),
    };
    let v = own - beta * market - leg;
    if v.is_finite() { Ok(v) } else { Err("a return or slope is not a number".into()) }
}

/// Weights in SPY and in each sector's fund that take market and sector out of a book: what the bets on relative returns hold
/// beside the names. `sector[i]` is the fund of name i. Returns (SPY, fund of each sector).
pub fn offsets(weight: &[f64], beta: &[f64], sector: &[Option<usize>], gamma: &[Option<f64>], beta_sector: &[f64]) -> Result<(f64, Vec<f64>), String> {
    let n = weight.len();
    if beta.len() != n || sector.len() != n || gamma.len() != n || sector.iter().flatten().any(|s| *s >= beta_sector.len()) {
        return Err("a slope and a sector for each name are needed".into());
    }
    let mut fund = vec![0.0; beta_sector.len()];
    let mut spy = 0.0;
    for i in 0..n {
        spy -= weight[i] * beta[i];
        if let (Some(s), Some(g)) = (sector[i], gamma[i]) {
            fund[s] -= weight[i] * g;
            spy += weight[i] * g * beta_sector[s]; // the fund brings market with it
        }
    }
    if spy.is_finite() && fund.iter().all(|f| f.is_finite()) { Ok((spy, fund)) } else { Err("a weight or slope is not a number".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{rngs::StdRng, SeedableRng};
    use rand_distr::{Distribution, StandardNormal};

    fn noise(seed: u64, n: usize) -> Vec<f64> {
        let mut g = StdRng::seed_from_u64(seed);
        (0..n).map(|_| StandardNormal.sample(&mut g)).collect()
    }

    #[test]
    fn components_rebuild_the_covariance_and_stand_at_right_angles() {
        let base: Vec<Vec<f64>> = (0..8).map(|i| noise(i, 300)).collect();
        let x: Vec<Vec<f64>> = (0..8).map(|i| (0..300).map(|d| base[i][d] * (1.0 + i as f64) + 2.0 * base[0][d]).collect()).collect();
        let p = pca(&x).unwrap();
        let c: Vec<Vec<f64>> = x.iter().map(|s| centred(s)).collect();
        for i in 0..8 {
            for j in 0..8 {
                let cov = dot(&c[i], &c[j]) / 299.0;
                let back: f64 = (0..8).map(|k| p.variances[k] * p.loadings[k][i] * p.loadings[k][j]).sum();
                assert!((cov - back).abs() < 1e-10 * p.variances[0]);
                assert!((dot(&p.loadings[i], &p.loadings[j]) - f64::from(u8::from(i == j))).abs() < 1e-12);
            }
        }
        assert!(p.variances.windows(2).all(|w| w[0] >= w[1]));
        // Any rotation gives the same covariance, but its scores are no longer uncorrelated (Plaut, 17.3).
        let turned: Vec<f64> = (0..300).map(|d| 0.6 * p.scores[0][d] + 0.8 * p.scores[1][d]).collect();
        let other: Vec<f64> = (0..300).map(|d| -0.8 * p.scores[0][d] + 0.6 * p.scores[1][d]).collect();
        assert!((dot(&turned, &other) / (dot(&turned, &turned) * dot(&other, &other)).sqrt()).abs() > 0.05);
        assert!((dot(&p.scores[0], &p.scores[1]) / dot(&p.scores[0], &p.scores[0])).abs() < 1e-12);
    }

    #[test]
    fn unusable_series_are_refused() {
        assert!(pca(&[vec![1.0, 2.0, 3.0]]).is_err());
        assert!(pca(&[vec![1.0, 2.0, 3.0], vec![5.0, 5.0, 5.0]]).unwrap_err().contains("never moves"));
        assert!(pca(&[vec![1.0, 2.0, 3.0], vec![1.0, f64::NAN, 2.0]]).is_err());
        assert!(pca(&[vec![1.0, 2.0, 3.0], vec![1.0, 2.0]]).is_err());
    }

    #[test]
    fn exposures_find_the_slopes_they_were_built_from() {
        let t = 20_000;
        let (m, s, e) = (noise(1, t), noise(2, t), noise(3, t));
        let fund: Vec<f64> = (0..t).map(|d| 1.1 * m[d] + s[d]).collect();
        let x: Vec<f64> = (0..t).map(|d| 1.5 * m[d] + 0.4 * s[d] + 0.5 * e[d]).collect();
        let r = exposures(&ExposureRequest { returns: vec![x, m.clone()], market: m, funds: vec![fund], sector: vec![Some(0), None], styles: vec![vec![Some(3.0), None]] }).unwrap();
        // The error of a slope is about 1/√20000 = .007; four of them, times two thirds.
        assert!((r.market[0] - (1.5 * 2.0 / 3.0 + 1.0 / 3.0)).abs() < 0.02 && (r.sector[0].unwrap() - 0.6).abs() < 0.02, "{r:?}");
        assert!((r.own_variance[0] - 0.25).abs() < 0.01 && (r.market[1] - 1.0).abs() < 1e-12 && r.sector[1].is_none());
        assert_eq!(r.styles[0], vec![None, None]); // one name alone has no rank
        let z = ranked(&[Some(5.0), None, Some(1.0), Some(9.0)]);
        assert!((z[0].unwrap()).abs() < 1e-12 && (z[3].unwrap() - 1.5f64.sqrt()).abs() < 1e-12 && z[1].is_none());
    }

    #[test]
    fn causes_add_up() {
        let (b, f) = (vec![1.0, 1.2, 0.8], 1e-4);
        let cov: Vec<Vec<f64>> = (0..3).map(|i| (0..3).map(|j| b[i] * b[j] * f + if i == j { 5e-5 } else { 0.0 }).collect()).collect();
        let r = causes(&CauseRequest { weights: vec![1.0 / 3.0; 3], covariance: cov, loads: vec![b], factor_covariance: vec![vec![f]] }).unwrap();
        let own = 5e-5 / 3.0;
        assert!((r.shares[0] - f / (f + own)).abs() < 1e-10 && (r.shares.iter().sum::<f64>() - 1.0).abs() < 1e-10);
        assert!((r.names.iter().sum::<f64>() - 1.0).abs() < 1e-10 && r.bets >= 1.0);
        // Equal stakes in n separate names of the same risk are n bets.
        let id: Vec<Vec<f64>> = (0..4).map(|i| (0..4).map(|j| if i == j { 1e-4 * (1.0 + 1e-3 * i as f64) } else { 0.0 }).collect()).collect();
        let r = causes(&CauseRequest { weights: vec![0.25; 4], covariance: id, loads: vec![], factor_covariance: vec![] }).unwrap();
        assert!((r.bets - 4.0).abs() < 1e-3, "{r:?}");
    }

    #[test]
    fn factors_keep_their_names_and_signs() {
        // Three factors of 20 names; the second fit has them in another order, one turned round.
        let base: Vec<Vec<f64>> = (0..3).map(|i| noise(40 + i, 20)).collect();
        let same = matched(&base, &base, &[3.0, 2.0, 1.0]).unwrap();
        assert!(same.sign == [1.0; 3] && same.continues == [Some(0), Some(1), Some(2)] && same.changed == [false; 3] && same.pairs.is_empty());
        let new = vec![base[1].iter().map(|v| -v).collect(), base[0].clone(), noise(99, 20)];
        let m = matched(&base, &new, &[2.0, 1.9, 1.0]).unwrap();
        assert!(m.continues == [Some(1), Some(0), Some(2)] && m.sign[0] == -1.0 && m.sign[1] == 1.0 && m.changed == [false, false, true] && m.pairs == [(0, 1)], "{m:?}");
        // More components than before: one has nothing to continue.
        let m = matched(&base[..2], &new, &[2.0, 1.5, 1.0]).unwrap();
        assert!(m.continues[2].is_none() && m.changed[2] && m.likeness[2] == 0.0);
    }

    #[test]
    fn the_assignment_is_the_best_of_all() {
        // Against all 120 orders of 5; taking the largest first would be wrong for many of these.
        fn all(k: usize, used: &mut Vec<usize>, g: &[Vec<f64>]) -> f64 {
            if k == g.len() { return 0.0; }
            (0..g.len()).filter(|j| !used.contains(j)).collect::<Vec<_>>().into_iter().map(|j| { used.push(j); let v = g[k][j] + all(k + 1, used, g); used.pop(); v }).fold(f64::NEG_INFINITY, f64::max)
        }
        for s in 0..200 {
            let v = noise(s, 25);
            let g: Vec<Vec<f64>> = (0..5).map(|i| v[5 * i..5 * i + 5].iter().map(|x| x.abs()).collect()).collect();
            let a = assign(&g);
            let sum: f64 = a.iter().enumerate().map(|(i, j)| g[i][j.unwrap()]).sum();
            assert!((sum - all(0, &mut vec![], &g)).abs() < 1e-12);
        }
    }

    #[test]
    fn offsets_take_market_and_sector_out() {
        // Two names in one sector, one in none: book plus offsets has no market and no sector return, whatever these are.
        let (w, b, g) = ([0.4, -0.1, 0.2], [1.2, 0.8, 1.5], [Some(0.9), Some(1.1), None]);
        let (sector, bs) = ([Some(0), Some(0), None], [1.3]);
        let (spy, fund) = offsets(&w, &b, &sector, &g, &bs).unwrap();
        for (m, s) in [(0.02, 0.05), (-0.03, 0.01), (0.0, -0.04)] {
            let own = [0.003, -0.002, 0.001];
            let r: Vec<f64> = (0..3).map(|i| b[i] * m + g[i].map_or(0.0, |g| g * (s - bs[0] * m)) + own[i]).collect();
            let book = dot(&w, &r) + spy * m + fund[0] * s;
            assert!((book - dot(&w, &own)).abs() < 1e-15);
            for i in 0..3 {
                let left = relative(r[i], m, g[i].map(|_| s), b[i], g[i], g[i].map(|_| bs[0])).unwrap();
                assert!((left - own[i]).abs() < 1e-15);
            }
        }
        assert!(relative(0.1, 0.0, Some(0.1), 1.0, None, None).is_err());
    }
}
