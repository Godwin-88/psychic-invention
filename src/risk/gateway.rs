//! Pre-trade risk gateway: pure, deterministic checks every order must pass.
//!
//! No order reaches a broker without `evaluate` approving it, whoever sent it
//! (a person, a strategy or an LLM agent). It has no side effects and no I/O:
//! the same request always gives the same decision, with every check, its
//! measured value and its limit.
//!
//! Design rules
//! - Fail closed: missing, non-finite or stale prices reject the order.
//! - The kill switch blocks every new order.
//! - Loss breakers and exposure limits still allow orders that *reduce* risk,
//!   so a position can always be cut. Per-order checks (fat-finger notional,
//!   price collar, rate limit, stale quote, spread) apply to every order.

use std::collections::BTreeMap;

use super::stats::{delta_normal_var, historical_var_es};
use super::types::*;
use crate::greeks::GreeksCalculator;

/// Per-unit exposures of one instrument, in account currency.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Exposure {
    /// Price per unit (premium for options).
    pub price: f64,
    /// δ·S·multiplier: $ P&L per 100% move of the underlying.
    pub dollar_delta: f64,
    /// $ per vol point.
    pub vega: f64,
    /// ½·Γ·(1% of S)²·multiplier: gamma P&L of a 1% move.
    pub dollar_gamma: f64,
}

fn positive(x: f64) -> bool {
    x.is_finite() && x > 0.0
}

fn today_days(portfolio: &PortfolioSnapshot, now: f64) -> i64 {
    portfolio
        .today
        .as_deref()
        .and_then(days_from_civil)
        .unwrap_or_else(|| (now / SECONDS_PER_DAY).floor() as i64)
}

/// Per-unit exposure, or `None` if a needed price is missing or invalid.
pub fn instrument_exposure(
    inst: &Instrument,
    quotes: &BTreeMap<String, Quote>,
    limits: &RiskLimits,
    today: i64,
) -> Option<Exposure> {
    let q = quotes.get(&inst.symbol)?;
    let mid = q.mid();
    if !positive(mid) {
        return None;
    }
    let opt = match (&inst.option, inst.asset_class) {
        (Some(o), AssetClass::Option) => o,
        (_, AssetClass::Option) => return None,
        _ => {
            return Some(Exposure {
                price: mid,
                dollar_delta: mid,
                vega: 0.0,
                dollar_gamma: 0.0,
            })
        }
    };
    let s = q
        .underlying_price
        .filter(|x| positive(*x))
        .or_else(|| quotes.get(&opt.underlying).map(|u| u.mid()))
        .filter(|x| positive(*x))?;
    let sigma = q
        .implied_vol
        .filter(|x| positive(*x))
        .unwrap_or(limits.default_option_iv);
    let days = days_from_civil(&opt.expiry)? - today;
    let tau = (days.max(0) as f64 / 365.0).max(1.0 / 365.0);
    let g = GreeksCalculator::calculate_bs_analytical_greeks_q(
        s,
        opt.strike,
        tau,
        limits.risk_free_rate,
        sigma,
        q.dividend_yield.filter(|x| x.is_finite()).unwrap_or(0.0),
        opt.right == Right::Call,
    )
    .ok()?;
    let m = inst.multiplier();
    Some(Exposure {
        price: mid,
        dollar_delta: g.delta * s * m,
        vega: g.vega * m,
        dollar_gamma: 0.5 * g.gamma * (0.01 * s).powi(2) * m,
    })
}

fn bps(a: f64, b: f64) -> f64 {
    if b != 0.0 {
        (a - b).abs() / b * 1e4
    } else {
        f64::INFINITY
    }
}

fn money(x: f64) -> String {
    let neg = x < 0.0;
    let digits = format!("{:.0}", x.abs());
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    format!("{}${}", if neg { "-" } else { "" }, out)
}

struct Checks(Vec<CheckResult>);

impl Checks {
    fn add(
        &mut self,
        name: &str,
        passed: bool,
        detail: String,
        value: Option<f64>,
        limit: Option<f64>,
    ) {
        self.0.push(CheckResult {
            name: name.to_string(),
            passed,
            detail,
            value,
            limit,
        });
    }
}

fn decision(
    checks: Checks,
    reference_price: Option<f64>,
    order_notional: Option<f64>,
    risk_reducing: bool,
) -> RiskDecision {
    let checks = checks.0;
    let approved = checks.iter().all(|c| c.passed);
    let failures: Vec<String> = checks
        .iter()
        .filter(|c| !c.passed)
        .map(|c| format!("{}: {}", c.name, c.detail))
        .collect();
    RiskDecision {
        approved,
        reason: if failures.is_empty() {
            "approved".into()
        } else {
            failures.join("; ")
        },
        reference_price,
        order_notional,
        risk_reducing,
        checks,
    }
}

fn sector_of(inst: &Instrument) -> Option<&str> {
    inst.sector.as_deref().filter(|s| !s.is_empty())
}

/// Run every pre-trade check on one order.
pub fn evaluate(req: &EvaluateRequest) -> RiskDecision {
    let EvaluateRequest {
        order,
        portfolio,
        quotes,
        limits,
        now,
    } = req;
    let now = *now;
    let mut c = Checks(Vec::new());
    let inst = &order.instrument;
    let sym = inst.symbol.as_str();
    let today = today_days(portfolio, now);

    // 1. Kill switch: blocks everything.
    c.add(
        "kill_switch",
        !portfolio.kill_switch,
        if portfolio.kill_switch {
            format!(
                "trading halted: {}",
                portfolio
                    .kill_switch_reason
                    .as_deref()
                    .unwrap_or("kill switch on")
            )
        } else {
            "off".into()
        },
        None,
        None,
    );

    // 2. Static order validity.
    let mut valid = positive(order.quantity);
    if order.order_type == OrderType::Limit {
        valid = valid && order.limit_price.map(positive).unwrap_or(false);
    }
    if inst.asset_class == AssetClass::Option && inst.option.is_none() {
        valid = false;
    }
    c.add(
        "order_valid",
        valid,
        if valid {
            "ok".into()
        } else {
            "quantity must be > 0, limit orders need a positive limit price, options need an option spec".into()
        },
        None,
        None,
    );
    let class_ok = limits.allowed_asset_classes.contains(&inst.asset_class);
    c.add(
        "asset_class_allowed",
        class_ok,
        format!(
            "{} {}",
            inst.asset_class.as_str(),
            if class_ok { "allowed" } else { "not allowed" }
        ),
        None,
        None,
    );
    let restricted = limits
        .restricted_symbols
        .iter()
        .any(|r| r.eq_ignore_ascii_case(sym) || r.eq_ignore_ascii_case(inst.underlying()));
    c.add(
        "restricted_list",
        !restricted,
        if restricted {
            "restricted symbol"
        } else {
            "ok"
        }
        .into(),
        None,
        None,
    );

    // 3. Market data present, fresh and sane.
    let q = quotes.get(sym);
    let exp = instrument_exposure(inst, quotes, limits, today);
    let (q, exp) = match (q, exp) {
        (Some(q), Some(e)) if q.ts.is_finite() => (q, e),
        _ => {
            let extra = if inst.option.is_some() {
                format!(" / {}", inst.underlying())
            } else {
                String::new()
            };
            c.add(
                "market_data",
                false,
                format!("no usable quote for {sym}{extra}"),
                None,
                None,
            );
            return decision(c, None, None, false);
        }
    };
    let age = now - q.ts;
    c.add(
        "quote_fresh",
        age <= limits.max_quote_age_seconds && age > -5.0,
        format!("quote age {age:.0}s"),
        Some(age),
        Some(limits.max_quote_age_seconds),
    );
    let mid = q.mid();
    let spread_bps = q.spread() / mid * 1e4;
    c.add(
        "spread",
        spread_bps <= limits.max_spread_bps,
        format!("spread {spread_bps:.0} bps"),
        Some(spread_bps),
        Some(limits.max_spread_bps),
    );

    // Conservative execution price: buys at the ask, sells at the bid.
    let side_px = match order.side {
        Side::Buy => q.ask,
        Side::Sell => q.bid,
    };
    let mut reference = if positive(side_px) { side_px } else { mid };
    if let (OrderType::Limit, Some(lp)) = (order.order_type, order.limit_price) {
        if positive(lp) {
            let collar = bps(lp, mid);
            c.add(
                "price_collar",
                collar <= limits.price_collar_bps,
                format!("limit {lp:.4} is {collar:.0} bps from mid {mid:.4}"),
                Some(collar),
                Some(limits.price_collar_bps),
            );
            reference = match order.side {
                Side::Buy => reference.min(lp),
                Side::Sell => reference.max(lp),
            };
        }
    }
    let notional = order.quantity.abs() * reference * inst.multiplier();
    c.add(
        "order_notional",
        notional <= limits.max_order_notional,
        money(notional),
        Some(notional),
        Some(limits.max_order_notional),
    );

    // 4. Rate limit over the trailing minute.
    let window = portfolio
        .recent_order_times
        .iter()
        .filter(|t| now - **t <= 60.0 && now >= **t)
        .count();
    c.add(
        "order_rate",
        (window as u32) < limits.max_orders_per_minute,
        format!("{window} orders in the last minute"),
        Some(window as f64),
        Some(limits.max_orders_per_minute as f64),
    );

    // 5. Position and portfolio effects, pre vs post trade.
    let mut pre_qty = 0.0;
    for h in &portfolio.holdings {
        if h.instrument.symbol == sym {
            pre_qty += h.quantity;
        }
    }
    let post_qty = pre_qty + order.signed_qty();
    let risk_reducing = post_qty.abs() < pre_qty.abs() && pre_qty * post_qty >= 0.0;

    if !limits.allow_short && post_qty < 0.0 && inst.asset_class != AssetClass::Option {
        c.add(
            "no_short",
            false,
            "short selling disabled".into(),
            None,
            None,
        );
    }

    let pos_notional = post_qty.abs() * exp.price * inst.multiplier();
    c.add(
        "position_notional",
        risk_reducing || pos_notional <= limits.max_position_notional,
        format!("post-trade {}", money(pos_notional)),
        Some(pos_notional),
        Some(limits.max_position_notional),
    );

    let mut equity = portfolio.equity;
    if !positive(equity) {
        c.add(
            "equity_positive",
            risk_reducing,
            format!("equity {}", money(equity)),
            Some(equity),
            None,
        );
        equity = 1e-9;
    }

    // Net quantity by symbol, pre and post trade, keeping one instrument each.
    let mut book: BTreeMap<&str, (&Instrument, f64, f64)> = BTreeMap::new();
    for h in &portfolio.holdings {
        let e = book
            .entry(h.instrument.symbol.as_str())
            .or_insert((&h.instrument, 0.0, 0.0));
        e.1 += h.quantity;
        e.2 += h.quantity;
    }
    book.entry(sym).or_insert((inst, 0.0, 0.0)).2 += order.signed_qty();

    let mut gross = 0.0;
    let mut delta_post: BTreeMap<String, f64> = BTreeMap::new();
    let mut delta_pre: BTreeMap<String, f64> = BTreeMap::new();
    let mut gamma_post: BTreeMap<String, f64> = BTreeMap::new();
    let mut gamma_pre: BTreeMap<String, f64> = BTreeMap::new();
    let mut sector_gross: BTreeMap<String, f64> = BTreeMap::new();
    let (mut vega, mut gamma) = (0.0, 0.0);
    let mut missing: Vec<&str> = Vec::new();
    for (hsym, (hinst, pre, post)) in &book {
        let e = if *hsym == sym {
            Some(exp)
        } else {
            instrument_exposure(hinst, quotes, limits, today)
        };
        let Some(e) = e else {
            if *post != 0.0 || *pre != 0.0 {
                missing.push(hsym);
            }
            continue;
        };
        let g = post.abs() * e.price * hinst.multiplier();
        gross += g;
        if let Some(s) = sector_of(hinst) {
            *sector_gross.entry(s.to_string()).or_default() += g;
        }
        let und = hinst.underlying().to_string();
        *delta_post.entry(und.clone()).or_default() += post * e.dollar_delta;
        *delta_pre.entry(und.clone()).or_default() += pre * e.dollar_delta;
        *gamma_post.entry(und.clone()).or_default() += post * e.dollar_gamma;
        *gamma_pre.entry(und).or_default() += pre * e.dollar_gamma;
        vega += post * e.vega;
        gamma += post * e.dollar_gamma;
    }
    if !missing.is_empty() {
        c.add(
            "portfolio_prices",
            false,
            format!("no price for held {}", missing.join(", ")),
            None,
            None,
        );
    }

    let gross_pct = gross / equity;
    c.add(
        "gross_exposure",
        risk_reducing || gross_pct <= limits.max_gross_exposure_pct,
        format!("post-trade gross {gross_pct:.2}x equity"),
        Some(gross_pct),
        Some(limits.max_gross_exposure_pct),
    );
    let und = inst.underlying();
    let conc = delta_post.get(und).copied().unwrap_or(0.0).abs() / equity;
    c.add(
        "concentration",
        risk_reducing || conc <= limits.max_concentration_pct,
        format!("{und} exposure {:.1}% of equity", conc * 100.0),
        Some(conc),
        Some(limits.max_concentration_pct),
    );
    if let (Some(cap), Some(sector)) = (limits.max_sector_pct, sector_of(inst)) {
        let s = sector_gross.get(sector).copied().unwrap_or(0.0) / equity;
        c.add(
            "sector_exposure",
            risk_reducing || s <= cap,
            format!("sector {sector} gross {:.1}% of equity", s * 100.0),
            Some(s),
            Some(cap),
        );
    }
    let net_delta: f64 = delta_post.values().sum();
    c.add(
        "dollar_delta",
        risk_reducing || net_delta.abs() <= limits.max_abs_dollar_delta,
        format!("net {} delta", money(net_delta)),
        Some(net_delta.abs()),
        Some(limits.max_abs_dollar_delta),
    );
    c.add(
        "vega",
        risk_reducing || vega.abs() <= limits.max_abs_vega,
        format!("net {} per vol pt", money(vega)),
        Some(vega.abs()),
        Some(limits.max_abs_vega),
    );
    c.add(
        "dollar_gamma",
        risk_reducing || gamma.abs() <= limits.max_abs_dollar_gamma,
        format!("net {} gamma P&L per 1% move", money(gamma)),
        Some(gamma.abs()),
        Some(limits.max_abs_dollar_gamma),
    );

    // VaR: the larger of delta-normal (parametric) and delta-gamma historical
    // simulation, so fat tails and short convexity are both charged.
    let rh = &portfolio.returns_history;
    let conf = limits.var_confidence;
    let fb = limits.fallback_daily_vol;
    let hs_post = historical_var_es(&delta_post, &gamma_post, rh, conf);
    let hs_pre = historical_var_es(&delta_pre, &gamma_pre, rh, conf);
    let par_post = delta_normal_var(&delta_post, rh, fb, conf);
    let par_pre = delta_normal_var(&delta_pre, rh, fb, conf);
    let var_post = par_post.max(hs_post.map(|x| x.0).unwrap_or(0.0));
    let var_pre = par_pre.max(hs_pre.map(|x| x.0).unwrap_or(0.0));
    let var_pct = var_post / equity;
    let model = match hs_post {
        Some((hv, es)) => format!(
            "parametric {}, historical {}, ES {}",
            money(par_post),
            money(hv),
            money(es)
        ),
        None => format!(
            "parametric {} (history too short for simulation)",
            money(par_post)
        ),
    };
    c.add(
        "var_budget",
        var_post <= var_pre || var_pct <= limits.var_limit_pct,
        format!(
            "post-trade 1d {:.0}% VaR {} ({:.2}% of equity; {model})",
            conf * 100.0,
            money(var_post),
            var_pct * 100.0
        ),
        Some(var_pct),
        Some(limits.var_limit_pct),
    );

    // 6. Loss breakers.
    if let Some(peak) = portfolio.peak_equity.filter(|p| positive(*p)) {
        let dd = (1.0 - portfolio.equity / peak).max(0.0);
        c.add(
            "drawdown_breaker",
            risk_reducing || dd < limits.max_drawdown_pct,
            format!("drawdown {:.2}% from high-water mark", dd * 100.0),
            Some(dd),
            Some(limits.max_drawdown_pct),
        );
    }
    if let Some(start) = portfolio.day_start_equity.filter(|p| positive(*p)) {
        let dl = (1.0 - portfolio.equity / start).max(0.0);
        c.add(
            "daily_loss_breaker",
            risk_reducing || dl < limits.max_daily_loss_pct,
            format!("down {:.2}% today", dl * 100.0),
            Some(dl),
            Some(limits.max_daily_loss_pct),
        );
    }

    decision(c, Some(reference), Some(notional), risk_reducing)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub const NOW: f64 = 1_795_014_000.0; // 2026-11-18T15:00:00Z

    fn quote(bid: f64, ask: f64) -> Quote {
        Quote {
            bid,
            ask,
            last: 0.0,
            ts: NOW - 1.0,
            implied_vol: None,
            underlying_price: None,
            dividend_yield: None,
        }
    }

    fn eq(sym: &str) -> Instrument {
        Instrument {
            symbol: sym.into(),
            asset_class: AssetClass::Equity,
            multiplier: None,
            option: None,
            sector: None,
        }
    }

    fn qs() -> BTreeMap<String, Quote> {
        let mut m = BTreeMap::new();
        m.insert("AAPL".into(), quote(199.95, 200.05));
        m.insert("SPY".into(), quote(499.95, 500.05));
        m
    }

    fn snap() -> PortfolioSnapshot {
        PortfolioSnapshot {
            equity: 1e6,
            peak_equity: Some(1e6),
            day_start_equity: Some(1e6),
            ..Default::default()
        }
    }

    fn order(side: Side, qty: f64) -> OrderProposal {
        OrderProposal {
            instrument: eq("AAPL"),
            side,
            quantity: qty,
            order_type: OrderType::Market,
            limit_price: None,
            source: None,
        }
    }

    fn req(o: OrderProposal, p: PortfolioSnapshot, l: RiskLimits) -> EvaluateRequest {
        EvaluateRequest {
            order: o,
            portfolio: p,
            quotes: qs(),
            limits: l,
            now: NOW,
        }
    }

    fn failed(d: &RiskDecision) -> Vec<String> {
        d.checks
            .iter()
            .filter(|c| !c.passed)
            .map(|c| c.name.clone())
            .collect()
    }

    #[test]
    fn small_buy_is_approved_at_the_ask() {
        let d = evaluate(&req(order(Side::Buy, 100.0), snap(), RiskLimits::default()));
        assert!(d.approved, "{}", d.reason);
        assert_eq!(d.reference_price, Some(200.05));
    }

    #[test]
    fn kill_switch_blocks_risk_reducing_too() {
        let mut p = snap();
        p.holdings.push(Holding {
            instrument: eq("AAPL"),
            quantity: 100.0,
        });
        p.kill_switch = true;
        p.kill_switch_reason = Some("ops".into());
        let d = evaluate(&req(order(Side::Sell, 50.0), p, RiskLimits::default()));
        assert!(!d.approved && d.reason.contains("ops"));
    }

    #[test]
    fn nan_quantity_and_nan_price_fail_closed() {
        let d = evaluate(&req(
            order(Side::Buy, f64::NAN),
            snap(),
            RiskLimits::default(),
        ));
        assert!(failed(&d).contains(&"order_valid".to_string()));
        let mut r = req(order(Side::Buy, 10.0), snap(), RiskLimits::default());
        r.quotes.insert("AAPL".into(), quote(f64::NAN, f64::NAN));
        let d = evaluate(&r);
        assert!(!d.approved && failed(&d).contains(&"market_data".to_string()));
    }

    #[test]
    fn sector_cap() {
        let mut o = order(Side::Buy, 1000.0);
        o.instrument.sector = Some("tech".into());
        let l = RiskLimits {
            max_sector_pct: Some(0.1),
            max_order_notional: 1e9,
            max_position_notional: 1e9,
            max_concentration_pct: 1.0,
            ..Default::default()
        };
        let d = evaluate(&req(o, snap(), l));
        assert!(
            failed(&d).contains(&"sector_exposure".to_string()),
            "{}",
            d.reason
        );
    }

    #[test]
    fn money_format() {
        assert_eq!(money(1234567.4), "$1,234,567");
        assert_eq!(money(-999.0), "-$999");
        assert_eq!(money(0.0), "$0");
    }
}
