//! Event contracts: one unit of money if a price stands above (up) or not above (down) a strike at the close.
//!
//! **Price.** A digital is −∂C/∂K, so with a smile σ(K) it is the Black-Scholes digital less vega times the slope:
//! D = e^(−rT)·[N(d₂) − √T·N′(d₂)·∂σ/∂k], k = ln(K/F), d₂ = [ln(S/K) + (r − q − σ²/2)T]/(σ√T). Baxter & Rennie, *Financial
//! Calculus*, exercise 3.17; Gatheral, *The Volatility Surface*, ch. 8. Up + down = e^(−rT). T in years on the clock that σ
//! is stated in: 31,536,000 seconds for a market that never closes.
//!
//! **Volatility of the next minutes.** Mean of the realised variances of all grids of `every` steps (Zhang, Mykland &
//! Aït-Sahalia 2005, "averaging over subsamples"): coarse enough that the jumping between bid and ask does not count as
//! movement, and no price is wasted. Error: σ/√(2n), n = returns that do not overlap (Hull 14.4).
//!
//! **Is there an edge?** If the prices paid were fair, the number of wins is a sum of independent 0/1 draws with those prices as
//! chances (Poisson binomial). The chance of at least the wins seen is computed exactly, so twenty wins at 0.97 prove nothing.
//! One bet for each window: contracts of the same window win and lose together.
//!
//! **Stake.** Binaries cannot be hedged near the close (Taleb, *Dynamic Hedging*, ch. 17): each one small, and many. Quarter
//! Kelly of (p − c)/(1 − c), capped for the contract and for everything on the same window.

use crate::black_scholes::{norm_cdf, norm_pdf};
use serde::{Deserialize, Serialize};

pub const SECONDS_PER_YEAR: f64 = 31_536_000.0;

fn up_value(spot: f64, strike: f64, years: f64, sigma: f64, rate: f64, dividend: f64, slope: f64) -> f64 {
    let root = sigma * years.sqrt();
    let d2 = ((spot / strike).ln() + (rate - dividend - 0.5 * sigma * sigma) * years) / root;
    (-rate * years).exp() * (norm_cdf(d2) - years.sqrt() * norm_pdf(d2) * slope)
}

/// Value of one contract. `slope` = ∂σ/∂ln K, 0 without an option chain. At the close it is the settled payoff.
#[allow(clippy::too_many_arguments)]
pub fn value(spot: f64, strike: f64, years: f64, sigma: f64, rate: f64, dividend: f64, slope: f64, up: bool) -> Result<f64, String> {
    if ![spot, strike, years, sigma, rate, dividend, slope].iter().all(|x| x.is_finite()) || spot <= 0.0 || strike <= 0.0 {
        return Err("spot and strike must be above 0 and every input a number".into());
    }
    if years <= 0.0 {
        return Ok(if (spot > strike) == up { 1.0 } else { 0.0 });
    }
    if sigma <= 0.0 {
        return Err("the volatility must be above 0".into());
    }
    let whole = (-rate * years).exp();
    let v = up_value(spot, strike, years, sigma, rate, dividend, slope);
    if !(-1e-12..=whole + 1e-12).contains(&v) {
        return Err(format!("the slope {slope} gives a price of {v:.4}: a smile like this allows riskless profit"));
    }
    let v = v.clamp(0.0, whole);
    Ok(if up { v } else { whole - v })
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Volatility {
    /// Per year of 365 days.
    pub sigma: f64,
    pub error: f64,
    /// Returns that do not overlap.
    pub returns: usize,
}

/// `prices` at equal steps of `seconds`, newest last; a return spans `every` steps.
pub fn volatility(prices: &[f64], seconds: f64, every: usize) -> Result<Volatility, String> {
    if !(seconds.is_finite() && seconds > 0.0) || every == 0 || prices.iter().any(|p| !p.is_finite() || *p <= 0.0) {
        return Err("prices above 0 at equal steps are needed".into());
    }
    let n = prices.len().saturating_sub(1) / every;
    if n < 20 {
        return Err(format!("{n} returns; 20 are needed"));
    }
    let (sum, count) = (every..prices.len()).fold((0.0, 0usize), |(s, c), i| {
        let r = (prices[i] / prices[i - every]).ln();
        (s + r * r, c + 1)
    });
    let sigma = (sum / count as f64 / (every as f64 * seconds) * SECONDS_PER_YEAR).sqrt();
    if sigma <= 0.0 {
        return Err("the price did not move: it is not a live price".into());
    }
    Ok(Volatility { sigma, error: sigma / (2.0 * n as f64).sqrt(), returns: n })
}

/// |ln(S/K)| in standard deviations of the time that is left.
pub fn deviations(spot: f64, strike: f64, years: f64, sigma: f64) -> Result<f64, String> {
    if [spot, strike, years, sigma].iter().all(|x| x.is_finite() && *x > 0.0) {
        Ok((spot / strike).ln().abs() / (sigma * years.sqrt()))
    } else {
        Err("spot, strike, time and volatility must be above 0".into())
    }
}

/// One resolved market: what we said, and what the bet that the rule would have made did.
#[derive(Debug, Clone, Deserialize)]
pub struct Resolved {
    /// Everything that is decided by the same move, e.g. "BTC 2027-01-01T00:05Z".
    pub window: String,
    /// Our chance of "up", undiscounted.
    pub fair: f64,
    pub up: bool,
    /// Price with all costs of the contract that the rule would have bought; none: no bet.
    #[serde(default)]
    pub paid: Option<f64>,
    #[serde(default)]
    pub bought_up: bool,
    /// Edge that was expected; of two bets on one window only the better one counts.
    #[serde(default)]
    pub edge: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Bucket {
    pub from: f64,
    pub to: f64,
    pub windows: usize,
    pub said: f64,
    pub came: f64,
    /// Width of the 5th to 95th percentile of the pricing error, and of 0.
    pub band: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Record {
    pub windows: usize,
    pub bets: usize,
    pub wins: usize,
    /// Wins that the prices paid would give.
    pub expected_wins: f64,
    /// Mean profit of one contract after costs.
    pub mean: Option<f64>,
    /// Chance of at least these wins if the prices paid were fair.
    pub luck: Option<f64>,
    pub band: Option<f64>,
    pub buckets: Vec<Bucket>,
}

const NEEDED: usize = 20;

/// 5th to 95th percentile of the mean pricing error, widened to contain 0: a lasting error on one side counts in full.
fn band(rows: &[(f64, f64)]) -> Option<f64> {
    let n = rows.len() as f64;
    if rows.len() < NEEDED {
        return None;
    }
    let gap = rows.iter().map(|(f, y)| y - f).sum::<f64>() / n;
    // The larger of the scatter that was seen and the one that the forecasts themselves imply: a run of equal outcomes is no proof of precision.
    let seen = rows.iter().map(|(f, y)| (y - f - gap).powi(2)).sum::<f64>() / (n - 1.0);
    let implied = rows.iter().map(|(f, _)| f * (1.0 - f)).sum::<f64>() / n;
    let reach = 1.644_853_627 * (seen.max(implied) / n).sqrt();
    Some((gap + reach).max(0.0) - (gap - reach).min(0.0))
}

/// What resolved markets say about our prices and about the bets.
pub fn record(rows: &[Resolved]) -> Result<Record, String> {
    if rows.iter().any(|r| !(0.0..=1.0).contains(&r.fair) || r.paid.is_some_and(|p| !(p > 0.0 && p < 1.0)) || !r.edge.is_finite()) {
        return Err("chances lie in [0, 1] and prices between 0 and 1".into());
    }
    let mut by: std::collections::BTreeMap<&str, Vec<&Resolved>> = Default::default();
    for r in rows {
        by.entry(&r.window).or_default().push(r);
    }
    // Each window speaks once for a price: the mean of its markets in the bucket.
    let errors = |from: f64, to: f64| -> Vec<(f64, f64)> {
        by.values()
            .filter_map(|m| {
                let m: Vec<_> = m.iter().filter(|r| r.fair >= from && (r.fair < to || to >= 1.0)).collect();
                let n = m.len() as f64;
                (!m.is_empty()).then(|| (m.iter().map(|r| r.fair).sum::<f64>() / n, m.iter().filter(|r| r.up).count() as f64 / n))
            })
            .collect()
    };
    let whole = band(&errors(0.0, 1.0));
    let buckets = (0..5)
        .filter_map(|i| {
            let (from, to) = (i as f64 / 5.0, (i + 1) as f64 / 5.0);
            let e = errors(from, to);
            let n = e.len() as f64;
            (!e.is_empty()).then(|| Bucket { from, to, windows: e.len(), said: e.iter().map(|x| x.0).sum::<f64>() / n, came: e.iter().map(|x| x.1).sum::<f64>() / n, band: band(&e) })
        })
        .collect();
    let bets: Vec<&Resolved> = by.values().filter_map(|m| m.iter().copied().filter(|r| r.paid.is_some()).max_by(|a, b| a.edge.total_cmp(&b.edge))).collect();
    let paid: Vec<f64> = bets.iter().filter_map(|r| r.paid).collect();
    let wins = bets.iter().filter(|r| r.up == r.bought_up).count();
    let n = bets.len();
    Ok(Record {
        windows: by.len(),
        bets: n,
        wins,
        expected_wins: paid.iter().sum(),
        mean: (n > 0).then(|| (wins as f64 - paid.iter().sum::<f64>()) / n as f64),
        luck: (n > 0).then(|| at_least(&paid, wins)),
        band: whole,
        buckets,
    })
}

/// P(at least `wins` successes) of independent draws with these chances: exact, O(n²).
pub fn at_least(chances: &[f64], wins: usize) -> f64 {
    let mut p = vec![0.0; chances.len() + 1];
    p[0] = 1.0;
    for (n, c) in chances.iter().enumerate() {
        for k in (0..=n + 1).rev() {
            p[k] = p[k] * (1.0 - c) + if k > 0 { p[k - 1] * c } else { 0.0 };
        }
    }
    p.iter().skip(wins).sum::<f64>().min(1.0)
}

/// Chance that `n` equal bets at `price` are not behind, when each wins with chance `p`.
pub fn not_behind(n: usize, p: f64, price: f64) -> Result<f64, String> {
    if n == 0 || n > 20_000 || !(0.0..=1.0).contains(&p) || !(price > 0.0 && price < 1.0) {
        return Err("1 to 20,000 bets, a chance in [0, 1] and a price between 0 and 1".into());
    }
    Ok(at_least(&vec![p; n], (n as f64 * price - 1e-9).ceil().max(0.0) as usize))
}

#[derive(Debug, Clone, Deserialize)]
pub struct Offer {
    pub ask: f64,
    /// Fees and other costs of one contract.
    pub cost: f64,
    /// Our value of this contract, and the error band of our prices.
    pub fair: f64,
    pub band: f64,
    pub equity: f64,
    /// At risk already in this contract, and in everything on its window.
    pub held: f64,
    pub window_held: f64,
    pub contract_limit: f64,
    pub window_limit: f64,
    /// Share of the contract's life that is left, and the distance of the strike in remaining standard deviations.
    pub left: f64,
    pub deviations: f64,
    pub kelly_fraction: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Stake {
    pub contracts: u64,
    pub stake: f64,
    /// Value less price and costs, and the same less the band.
    pub edge: f64,
    pub sure_edge: f64,
    pub kelly: f64,
    pub reason: String,
}

/// No new contract in the last fifth of its life while the strike is within one remaining standard deviation.
pub fn closing(left: f64, deviations: Option<f64>) -> bool {
    !left.is_finite() || left <= 0.0 || (left < 0.2 && deviations.is_none_or(|d| !d.is_finite() || d < 1.0))
}

pub fn stake(o: &Offer) -> Result<Stake, String> {
    let all = [o.ask, o.cost, o.fair, o.band, o.equity, o.held, o.window_held, o.contract_limit, o.window_limit, o.left, o.deviations, o.kelly_fraction];
    if all.iter().any(|x| !x.is_finite() || *x < 0.0) || !(o.ask > 0.0 && o.ask < 1.0) || o.fair > 1.0 || o.equity <= 0.0 || o.kelly_fraction > 1.0 {
        return Err("a price between 0 and 1, a value in [0, 1], an account above 0 and no negative input".into());
    }
    let paid = o.ask + o.cost;
    let edge = o.fair - paid;
    let sure = edge - o.band;
    let none = |reason: &str| Stake { contracts: 0, stake: 0.0, edge, sure_edge: sure, kelly: 0.0, reason: reason.into() };
    if edge <= 0.0 || paid >= 1.0 {
        return Ok(none("the price and its costs are not below our value"));
    }
    if sure <= 0.0 {
        return Ok(none("the edge is smaller than the error of our prices"));
    }
    if closing(o.left, Some(o.deviations)) {
        return Ok(none("close to its end with the strike within one standard deviation"));
    }
    let kelly = sure / (1.0 - paid);
    let room = (o.contract_limit * o.equity - o.held).min(o.window_limit * o.equity - o.window_held).max(0.0);
    let money = (o.kelly_fraction * kelly * o.equity).min(room);
    let contracts = (money / paid + 1e-9).floor() as u64;
    Ok(Stake {
        contracts,
        stake: contracts as f64 * paid,
        edge,
        sure_edge: sure,
        kelly,
        reason: if contracts > 0 { "ok" } else if room < paid { "the limit for this contract or window is used" } else { "the stake is below one contract" }.into(),
    })
}

/// Riskless profit of one up and one down contract bought together; below 0 there is none.
pub fn pair_profit(up_paid: f64, down_paid: f64, rate: f64, years: f64) -> Result<f64, String> {
    if [up_paid, down_paid, rate, years].iter().all(|x| x.is_finite()) && up_paid > 0.0 && down_paid > 0.0 && years >= 0.0 {
        Ok((-rate * years).exp() - up_paid - down_paid)
    } else {
        Err("two prices above 0 and a time are needed".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::black_scholes::price_call_internal;
    use rand::prelude::*;
    use rand_distr::StandardNormal;

    fn up(s: f64, k: f64, t: f64, v: f64, r: f64, slope: f64) -> f64 {
        value(s, k, t, v, r, 0.0, slope, true).unwrap()
    }

    #[test]
    fn baxter_rennie_exercise_3_17_and_the_five_minute_example() {
        assert!((up(10.0, 10.0, 1.0, 0.2, 0.05, 0.0) - 0.532).abs() < 5e-4);
        // 20 basis points above the strike with 5 minutes left at 50% volatility: the old clock said 0.50.
        assert!((up(100.2, 100.0, 300.0 / SECONDS_PER_YEAR, 0.5, 0.0, 0.0) - 0.90).abs() < 5e-3);
    }

    /// Gatheral ch. 8: at the money, one year, 25% volatility, slope −0.3.
    #[test]
    fn gatheral_450_becomes_569_with_the_skew() {
        assert!((up(1.0, 1.0, 1.0, 0.25, 0.0, 0.0) - 0.450).abs() < 5e-4);
        assert!((up(1.0, 1.0, 1.0, 0.25, 0.0, -0.3) - 0.569).abs() < 5e-4);
    }

    /// D = −∂C/∂K of the calls priced on the smile, O(h²) = 1e-8 times a third derivative below 10.
    #[test]
    fn it_is_the_limit_of_a_call_spread_on_the_smile() {
        let (s, t, r) = (100.0f64, 0.4f64, 0.03f64);
        for k in [85.0f64, 100.0, 118.0] {
            for slope in [-0.25, 0.0, 0.1] {
                let f = s * (r * t).exp();
                let vol = |x: f64| 0.3 + slope * (x / f).ln();
                let call = |x: f64| price_call_internal(s, x, t, r, vol(x));
                let h = k * 1e-3;
                let spread = (call(k - h) - call(k + h)) / (2.0 * h);
                let got = value(s, k, t, vol(k), r, 0.0, slope, true).unwrap();
                assert!((got - spread).abs() < 2e-5, "{k} {slope}: {got} {spread}");
            }
        }
    }

    #[test]
    fn up_and_down_make_one_discounted_dollar_and_bounds_hold() {
        for k in [60.0, 99.9, 100.0, 140.0] {
            for slope in [-0.2, 0.0, 0.05] {
                let (a, b) = (value(100.0, k, 0.3, 0.4, 0.05, 0.01, slope, true).unwrap(), value(100.0, k, 0.3, 0.4, 0.05, 0.01, slope, false).unwrap());
                assert!((a + b - (-0.05f64 * 0.3).exp()).abs() < 1e-15 && a >= 0.0 && b >= 0.0);
            }
        }
        assert!(value(100.0, 100.0, 1.0, 0.2, 0.0, 0.0, 3.0, true).is_err());
        assert_eq!(value(101.0, 100.0, 0.0, 0.0, 0.0, 0.0, 0.0, true).unwrap(), 1.0);
        assert_eq!(value(100.0, 100.0, -1.0, 0.0, 0.0, 0.0, 0.0, true).unwrap(), 0.0);
        for bad in [(0.0, 0.2), (100.0, 0.0), (f64::NAN, 0.2)] {
            assert!(value(bad.0, 100.0, 1.0, bad.1, 0.0, 0.0, 0.0, true).is_err());
        }
    }

    /// Minute prices at 60% volatility with a bid-ask bounce of 2 basis points: steps of one minute count it as movement.
    #[test]
    fn volatility_of_minutes_without_the_bounce() {
        let mut g = StdRng::seed_from_u64(7);
        let (sigma, step) = (0.6f64, (60.0 / SECONDS_PER_YEAR).sqrt());
        let (mut x, mut clean, mut seen) = (0.0f64, vec![], vec![]);
        for _ in 0..=40_000 {
            clean.push(x.exp());
            seen.push((x + if g.gen::<bool>() { 2e-4 } else { -2e-4 }).exp());
            x += sigma * step * g.sample::<f64, _>(StandardNormal);
        }
        let v = volatility(&clean, 60.0, 5).unwrap();
        assert_eq!(v.returns, 8_000);
        // Averaging over grids leaves about 2/3 of the variance of one grid; 4 errors of the single grid.
        assert!((v.sigma - sigma).abs() < 4.0 * v.error, "{v:?}");
        let (one, five) = (volatility(&seen, 60.0, 1).unwrap().sigma, volatility(&seen, 60.0, 5).unwrap().sigma);
        assert!(one - sigma > 2.0 * (five - sigma) && one > 0.6 * 1.03, "{one} {five}");
        assert!(volatility(&[1.0; 200], 60.0, 5).is_err() && volatility(&clean[..90], 60.0, 5).is_err());
    }

    /// Taleb, *Dynamic Hedging*: 30 bets at even money with 45% are not behind in 35.5% of cases, 300 bets in 4.6%.
    #[test]
    fn many_small_bets_only_help_a_positive_edge() {
        assert!((not_behind(30, 0.45, 0.5).unwrap() - 0.355).abs() < 5e-4);
        assert!((not_behind(300, 0.45, 0.5).unwrap() - 0.046).abs() < 5e-4);
        assert!(not_behind(300, 0.55, 0.5).unwrap() > not_behind(30, 0.55, 0.5).unwrap());
        assert!((at_least(&[0.2, 0.7], 1) - (1.0 - 0.8 * 0.3)).abs() < 1e-15 && (at_least(&[0.2, 0.7], 2) - 0.14).abs() < 1e-15);
    }

    fn market(window: usize, fair: f64, up: bool, paid: Option<f64>, bought_up: bool) -> Resolved {
        Resolved { window: format!("w{window}"), fair, up, paid, bought_up, edge: 0.1 }
    }

    #[test]
    fn twenty_wins_at_97_prove_nothing_and_twenty_at_half_do() {
        let dear = record(&(0..20).map(|i| market(i, 0.99, true, Some(0.97), true)).collect::<Vec<_>>()).unwrap();
        assert!(dear.mean.unwrap() > 0.0 && dear.luck.unwrap() > 0.5);
        let even = record(&(0..20).map(|i| market(i, 0.7, true, Some(0.5), true)).collect::<Vec<_>>()).unwrap();
        assert!(even.luck.unwrap() < 1e-5);
    }

    #[test]
    fn a_window_counts_once() {
        let rows: Vec<_> = (0..40).map(|i| market(i / 2, 0.6, i / 2 % 2 == 0, Some(0.5), true)).collect();
        let r = record(&rows).unwrap();
        assert_eq!((r.windows, r.bets, r.wins), (20, 20, 10));
        assert!(record(&rows[..38]).unwrap().band.is_none(), "19 windows are too few");
    }

    /// Without skill the test speaks in at most 5% of records; with fair prices that are right, the band shrinks with 1/√n.
    #[test]
    fn false_alarms_and_band() {
        let mut g = StdRng::seed_from_u64(11);
        let mut alarms = 0;
        for _ in 0..2_000 {
            let rows: Vec<_> = (0..60).map(|i| { let p = g.gen_range(0.2..0.8); market(i, 0.5, g.gen::<f64>() < p, Some(p), true) }).collect();
            alarms += (record(&rows).unwrap().luck.unwrap() <= 0.05) as usize;
        }
        // At most 5% of 2,000, plus 3 standard errors of √(.05·.95/2000) = .0049.
        assert!(alarms as f64 / 2_000.0 <= 0.065, "{alarms}");
        let mut of = |n: usize, shift: f64| record(&(0..n).map(|i| { let p = g.gen_range(0.2..0.8); market(i, p, g.gen::<f64>() < p + shift, None, false) }).collect::<Vec<_>>()).unwrap().band.unwrap();
        let (few, many, wrong) = (of(100, 0.0), of(10_000, 0.0), of(10_000, 0.15));
        assert!(few > 0.14 && many < 0.03 && wrong > 0.14, "{few} {many} {wrong}");
    }

    fn offer() -> Offer {
        Offer { ask: 0.50, cost: 0.01, fair: 0.60, band: 0.04, equity: 100_000.0, held: 0.0, window_held: 0.0, contract_limit: 0.0025, window_limit: 0.01, left: 0.9, deviations: 0.3, kelly_fraction: 0.25 }
    }

    #[test]
    fn stakes_keep_their_limits_and_need_more_edge_than_error() {
        let s = stake(&offer()).unwrap();
        assert_eq!(s.contracts, 490, "0.25% of 100,000 at 0.51");
        assert!((s.kelly - 0.05 / 0.49).abs() < 1e-12);
        assert_eq!(stake(&Offer { window_held: 900.0, ..offer() }).unwrap().contracts, 196);
        for no in [Offer { band: 0.09, ..offer() }, Offer { fair: 0.51, ..offer() }, Offer { left: 0.19, ..offer() }, Offer { held: 250.0, ..offer() }, Offer { window_held: 1_000.0, ..offer() }] {
            assert_eq!(stake(&no).unwrap().contracts, 0, "{no:?}");
        }
        assert!(stake(&Offer { left: 0.19, deviations: 1.2, ..offer() }).unwrap().contracts > 0);
        assert!(stake(&Offer { ask: 1.0, ..offer() }).is_err() && stake(&Offer { fair: f64::NAN, ..offer() }).is_err());
        assert!(closing(0.1, None) && closing(0.0, Some(5.0)) && !closing(0.5, None));
    }

    #[test]
    fn a_pair_below_one_dollar_is_riskless() {
        assert!((pair_profit(0.48, 0.49, 0.0, 1e-5).unwrap() - 0.03).abs() < 1e-12);
        assert!(pair_profit(0.54, 0.48, 0.04, 1e-5).unwrap() < 0.0);
    }
}
