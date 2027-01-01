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

use super::open_orders::{worst_abs, OpenBook};
use super::stats::{delta_normal_var, historical_var_es, probable_split, simulated_var};
use super::topography::extremes;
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

/// From these rules on an option is priced with its own rate and dividends, or not at all.
pub const PRICED_RULES: u32 = 4;

/// The most an option with a price but no volatility can move: one share for each share.
///
/// Only lets an exit be weighed; `option_quote` refuses such an option as new risk.
fn bound_exposure(inst: &Instrument, quotes: &BTreeMap<String, Quote>) -> Option<Exposure> {
    let opt = inst.option.as_ref()?;
    let q = quotes.get(&inst.symbol)?;
    let s = q
        .underlying_price
        .or_else(|| quotes.get(&opt.underlying).map(|u| u.mid()))
        .filter(|x| positive(*x))?;
    let sign = if opt.right == super::types::Right::Call { 1.0 } else { -1.0 };
    positive(q.mid()).then(|| Exposure {
        price: q.mid(),
        dollar_delta: sign * s * inst.multiplier(),
        vega: 0.0,
        dollar_gamma: 0.0,
    })
}

/// The option as the pricing functions take it, or `None` when a price, its volatility or its rate is missing.
pub fn contract_of(inst: &Instrument, quotes: &BTreeMap<String, Quote>, today: i64) -> Option<crate::option::Contract> {
    let (opt, q) = (inst.option.as_ref()?, quotes.get(&inst.symbol)?);
    let p = q.pricing.as_ref()?;
    let spot = q
        .underlying_price
        .filter(|x| positive(*x))
        .or_else(|| quotes.get(&opt.underlying).map(|u| u.mid()))
        .filter(|x| positive(*x))?;
    let days = days_from_civil(&opt.expiry)? - today;
    let c = crate::option::Contract {
        spot,
        strike: opt.strike,
        tau: (days.max(0) as f64 / 365.0).max(1.0 / 365.0),
        rate: p.rate,
        sigma: q.implied_vol.filter(|x| positive(*x))?,
        right: opt.right,
        american: p.american,
        dividend_yield: q.dividend_yield.filter(|x| x.is_finite()).unwrap_or(0.0),
        dividends: p.dividends.clone(),
    };
    c.check().ok().map(|_| c)
}

/// Per-unit exposure, or `None` if a needed price is missing or invalid.
pub fn instrument_exposure(
    inst: &Instrument,
    quotes: &BTreeMap<String, Quote>,
    limits: &RiskLimits,
    today: i64,
    rules: u32,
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
    let days = days_from_civil(&opt.expiry)? - today;
    let tau = (days.max(0) as f64 / 365.0).max(1.0 / 365.0);
    if q.pricing.is_some() {
        // Rules 4: no volatility means no Greeks, and unknown Greeks stop new risk. Never a default.
        let g = crate::option::greeks(&contract_of(inst, quotes, today)?).ok()?;
        let m = inst.multiplier();
        return Some(Exposure {
            price: mid,
            dollar_delta: g.delta * s * m,
            vega: g.vega * m,
            dollar_gamma: 0.5 * g.gamma * (0.01 * s).powi(2) * m,
        });
    }
    if rules >= PRICED_RULES {
        return None;
    }
    let sigma = q
        .implied_vol
        .filter(|x| positive(*x))
        .unwrap_or(limits.default_option_iv);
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
    leg_reference_prices: Vec<f64>,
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
        leg_reference_prices,
    }
}

fn sector_of(inst: &Instrument) -> Option<&str> {
    inst.sector.as_deref().filter(|s| !s.is_empty())
}

/// From these rules on event contracts are kept small: for each contract, for each window, and not at the last moment.
pub const EVENT_RULES: u32 = 6;

#[allow(clippy::too_many_arguments)]
fn event_checks(
    c: &mut Checks,
    ctx: &MarketContext,
    package: &[&OrderProposal],
    refs: &[f64],
    quotes: &BTreeMap<String, Quote>,
    loss: &BTreeMap<String, f64>,
    limits: &RiskLimits,
    equity: f64,
    risk_reducing: bool,
    tag: &dyn Fn(&str, &OrderProposal) -> String,
) {
    for (o, price) in package.iter().zip(refs).filter(|(o, _)| o.instrument.asset_class == AssetClass::Event) {
        let sym = &o.instrument.symbol;
        let Some(w) = ctx.events.get(sym).filter(|w| !w.window.is_empty()) else {
            c.add(&tag("event_window", o), risk_reducing, format!("{sym}: what decides it, and when, is not known"), None, None);
            continue;
        };
        let late = crate::digital::closing(w.left, w.deviations);
        c.add(
            &tag("event_window", o),
            risk_reducing || !late,
            format!(
                "{:.0}% of its life left, the strike {} away{}",
                100.0 * w.left,
                w.deviations.map_or("an unknown distance".into(), |d| format!("{d:.1} standard deviations")),
                if late { ": too late for a new contract" } else { "" }
            ),
            Some(w.left),
            None,
        );
        // The book is valued at the middle; what is bought now is paid at the order's price.
        let extra = if o.side == Side::Buy { o.quantity * (price - quotes.get(sym).map_or(*price, |q| q.mid())).max(0.0) } else { 0.0 };
        let one = (loss.get(sym).copied().unwrap_or(0.0) + extra) / equity;
        c.add(
            &tag("event_stake", o),
            risk_reducing || one <= limits.max_event_contract_pct,
            format!("{:.2}% of equity at risk in this contract", 100.0 * one),
            Some(one),
            Some(limits.max_event_contract_pct),
        );
        // A held contract whose window is not known may hang on the same move, so it counts.
        let all = loss.iter().filter(|(s, _)| ctx.events.get(*s).is_none_or(|x| x.window == w.window)).map(|(_, l)| l).sum::<f64>() + extra;
        c.add(
            &tag("event_window_stake", o),
            risk_reducing || all / equity <= limits.max_event_window_pct,
            format!("{:.2}% of equity at risk on {}", 100.0 * all / equity, w.window),
            Some(all / equity),
            Some(limits.max_event_window_pct),
        );
    }
}

type Book<'a> = BTreeMap<&'a str, (&'a Instrument, f64, f64)>;

/// Checks that need the market context (rules 2): a loss nobody can simulate, an
/// unlimited loss, a short option in its expiry week, and a position nobody can exit.
/// Anything missing counts as zero or unknown, so it refuses.
#[allow(clippy::too_many_arguments)]
fn market_checks(
    c: &mut Checks,
    ctx: &MarketContext,
    package: &[&OrderProposal],
    post_qtys: &[f64],
    open: &OpenBook,
    book: &Book,
    quotes: &BTreeMap<String, Quote>,
    limits: &RiskLimits,
    delta: &BTreeMap<String, f64>,
    gamma: &BTreeMap<String, f64>,
    history: &BTreeMap<String, Vec<f64>>,
    risk_reducing: bool,
    today: i64,
    unpriced: &[&str],
    tag: &dyn Fn(&str, &OrderProposal) -> String,
) {
    // The whole book is simulated; one unknown name must not switch that off.
    let usable = |r: &Vec<f64>| r.len() >= limits.min_history && r.iter().all(|x| x.is_finite());
    let unknown: Vec<String> = delta
        .iter()
        .filter(|(u, d)| **d != 0.0 || gamma.get(*u).copied().unwrap_or(0.0) != 0.0)
        .filter(|(u, _)| {
            !history.get(*u).is_some_and(usable) && !ctx.proxies.get(*u).is_some_and(usable)
        })
        .map(|(u, _)| match ctx.no_history.get(u) {
            Some(why) => format!("{u} ({why})"),
            None => format!("{u} (fewer than {} returns)", limits.min_history),
        })
        .collect();
    c.add(
        "risk_history",
        risk_reducing || unknown.is_empty(),
        if unknown.is_empty() {
            format!("{} name(s) simulated on their stand-in", ctx.proxies.len())
        } else {
            format!("cannot simulate the book without {}", unknown.join(", "))
        },
        None,
        None,
    );

    // Net short calls beyond the shares held: an unlimited loss.
    let pre = extremes(book.values().map(|(i, pre, _)| (*i, *pre)), quotes);
    let post = extremes(book.values().map(|(i, _, post)| (*i, *post)), quotes);
    let mut unds: Vec<&str> = package.iter().map(|o| o.instrument.underlying()).collect();
    unds.sort_unstable();
    unds.dedup();
    for und in unds {
        let Some(e) = post.get(und) else { continue };
        // Open sales of the cover, and open short calls, count as filled.
        let (mut calls, mut up) = (0.0, 0.0);
        for u in &open.units {
            let legs = u.parts.iter().map(|p| (p.inst, p.qty));
            if let Some(x) = extremes(legs, quotes).get(und) {
                calls += x.calls.min(0.0);
                up += x.up.min(0.0);
            }
        }
        let e = &super::topography::Extremes {
            calls: e.calls + calls,
            up: e.up + up,
            ..e.clone()
        };
        let before = pre.get(und).map(|p| p.up).unwrap_or(0.0) + up;
        let uncovered = e.calls < 0.0 && e.up < -1e-9 && e.up < before;
        c.add(
            if package.iter().any(|o| o.instrument.underlying() != und) {
                format!("uncovered_calls:{und}")
            } else {
                "uncovered_calls".to_string()
            }
            .as_str(),
            limits.allow_uncovered_calls || !uncovered,
            format!(
                "{und}: {:+.0} shares after a large rise, {:+.0} after a large fall{}",
                e.up,
                e.down,
                if uncovered {
                    "; the loss on a rise is unlimited"
                } else {
                    ""
                }
            ),
            Some(e.up),
            None,
        );
    }

    // A short or long option past its expiry may have become shares we do not know of yet.
    for (sym, (inst, pre, _)) in book {
        let expired = inst
            .option
            .as_ref()
            .is_some_and(|o| days_from_civil(&o.expiry).is_none_or(|e| e < today));
        if expired
            && *pre != 0.0
            && package
                .iter()
                .any(|o| o.instrument.underlying() == inst.underlying())
        {
            c.add(
                "assignment_pending",
                risk_reducing,
                format!(
                    "{sym} has expired and is not settled: shares of {} are possible",
                    inst.underlying()
                ),
                None,
                None,
            );
        }
    }

    if ctx.rules >= PRICED_RULES {
        for o in package.iter().filter(|o| o.instrument.asset_class == AssetClass::Option) {
            let sym = o.instrument.symbol.as_str();
            let why = ctx.quote_problems.get(sym).cloned().or_else(|| {
                unpriced.contains(&sym).then(|| "it has no volatility or no interest rate, so its risk is unknown".to_string())
            });
            c.add(
                &tag("option_quote", o),
                risk_reducing || why.is_none(),
                match &why {
                    Some(w) => format!("{}: {w}", o.instrument.symbol),
                    None => format!("{} passed the quote tests", o.instrument.symbol),
                },
                None,
                None,
            );
        }
    }

    for (o, &after) in package.iter().zip(post_qtys) {
        let sym = o.instrument.symbol.as_str();
        let held = after - o.signed_qty();
        let reduces = after.abs() < held.abs() && held * after >= 0.0;
        let left = ctx.sessions_to_expiry.get(sym).copied();
        let size = worst_abs(after, open.quantity(sym));
        if o.instrument.asset_class == AssetClass::Option
            && !reduces
            && left.is_some_and(|n| n < 0.0)
        {
            c.add(
                &tag("expired", o),
                false,
                "the option has expired".into(),
                left,
                Some(0.0),
            );
        } else if o.instrument.asset_class == AssetClass::Option && after < 0.0 && after < held {
            c.add(
                &tag("short_expiry", o),
                left.is_some_and(|n| n >= limits.min_sessions_short_option),
                match left {
                    Some(n) => format!("new short option with {n:.0} session(s) to expiry"),
                    None => "sessions to expiry unknown".into(),
                },
                left,
                Some(limits.min_sessions_short_option),
            );
        }
        let (name, value, limit, detail) = match o.instrument.asset_class {
            AssetClass::Event => continue, // sized against its own order book by the venue
            AssetClass::Option => {
                let oi = ctx.open_interest.get(sym).copied().filter(|x| positive(*x));
                let share = oi.map_or(f64::INFINITY, |x| size / x);
                (
                    "open_interest",
                    share,
                    limits.max_open_interest_pct,
                    match oi {
                        Some(x) => format!("{:.1}% of {x:.0} open contracts", share * 100.0),
                        None => "open interest unknown, counted as zero".into(),
                    },
                )
            }
            _ => {
                let v = ctx.volume.get(sym).copied().filter(|x| positive(*x));
                let days = v.map_or(f64::INFINITY, |x| size / (limits.exit_participation * x));
                (
                    "exit_days",
                    days,
                    limits.max_exit_days,
                    match v {
                        Some(_) => format!(
                            "{days:.2} session(s) to exit at {:.0}% of volume",
                            limits.exit_participation * 100.0
                        ),
                        None => "volume unknown, counted as zero".into(),
                    },
                )
            }
        };
        c.add(
            &tag(name, o),
            risk_reducing || reduces || value <= limit,
            detail,
            Some(value).filter(|x| x.is_finite()),
            Some(limit),
        );
    }
}

/// Evaluate an order, or a package of legs sent as one order (a spread), against
/// every pre-trade check.
///
/// A package is charged as one book change: every leg is applied before the
/// exposure, Greek, VaR and breaker checks, so a vertical is charged as a
/// spread, not as a naked short plus a long. Per-leg checks (validity, market
/// data, freshness, crossed or wide quotes, collar, short rules, position
/// size) carry the leg's symbol in their name (`quote_fresh:SPY…`); a
/// single-leg request has the plain names. The order notional of a package is
/// the gross premium Σ|qᵢ|·pxᵢ·mᵢ (conservative: a spread's net debit is less).
/// It is risk-reducing only if every leg reduces its position.
///
/// Orders on their way (`portfolio.open_orders`) count in every limit at their worst
/// combination (`open_orders`), and two exits together cannot sell more than is held.
/// When the value of the book is unknown (`valuation`), only exits pass.
///
/// Event (binary) contracts pay 1 per contract or nothing. Their price must be
/// in (0, 1); they are charged at their worst-case loss (p·q for a long,
/// (1 − p)·|q| for a short) in the VaR budget and in concentration, because
/// a 1-day volatility model cannot see a jump to 0 or 1 at resolution.
pub fn evaluate(req: &EvaluateRequest) -> RiskDecision {
    let EvaluateRequest {
        order,
        legs,
        portfolio,
        quotes,
        limits,
        now,
        context,
    } = req;
    let now = *now;
    let mut c = Checks(Vec::new());
    let today = today_days(portfolio, now);
    let package: Vec<&OrderProposal> = std::iter::once(order).chain(legs.iter()).collect();
    let rules = context.as_ref().map_or(0, |x| x.rules);
    let open = OpenBook::new(&portfolio.open_orders, quotes, limits, today, rules);
    let mut unpriced: Vec<&str> = Vec::new();
    let multi = package.len() > 1;
    let tag = |name: &str, o: &OrderProposal| {
        if multi {
            format!("{name}:{}", o.instrument.symbol)
        } else {
            name.to_string()
        }
    };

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
    if multi {
        let mut seen: Vec<&str> = package
            .iter()
            .map(|o| o.instrument.symbol.as_str())
            .collect();
        seen.sort_unstable();
        seen.dedup();
        let distinct = seen.len() == package.len();
        c.add(
            "package_valid",
            distinct,
            if distinct {
                format!("{} legs", package.len())
            } else {
                "a package must not repeat a symbol".into()
            },
            None,
            None,
        );
    }

    // 2–3. Per leg: static validity, then market data present, fresh, sane.
    let mut exps: Vec<Exposure> = Vec::with_capacity(package.len());
    let mut leg_refs: Vec<f64> = Vec::with_capacity(package.len());
    let mut notional = 0.0;
    for o in &package {
        let inst = &o.instrument;
        let sym = inst.symbol.as_str();
        let mut valid = positive(o.quantity);
        if o.order_type == OrderType::Limit {
            valid = valid && o.limit_price.map(positive).unwrap_or(false);
        }
        if inst.asset_class == AssetClass::Option && inst.option.is_none() {
            valid = false;
        }
        c.add(
            &tag("order_valid", o),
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
            &tag("asset_class_allowed", o),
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
            &tag("restricted_list", o),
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

        let q = quotes.get(sym);
        let exp = instrument_exposure(inst, quotes, limits, today, rules).or_else(|| {
            let b = (rules >= PRICED_RULES).then(|| bound_exposure(inst, quotes)).flatten();
            if b.is_some() {
                unpriced.push(sym);
            }
            b
        });
        let (q, exp) = match (q, exp) {
            (Some(q), Some(e)) if q.ts.is_finite() => (q, e),
            _ => {
                let extra = if inst.option.is_some() {
                    format!(" / {}", inst.underlying())
                } else {
                    String::new()
                };
                c.add(
                    &tag("market_data", o),
                    false,
                    format!("no usable quote for {sym}{extra}"),
                    None,
                    None,
                );
                return decision(c, None, None, false, Vec::new());
            }
        };
        // A crossed market (bid > ask) is bad data, not a zero spread.
        let crossed = q.bid > 0.0 && q.ask > 0.0 && q.bid > q.ask;
        c.add(
            &tag("quote_crossed", o),
            !crossed,
            if crossed {
                format!("crossed quote: bid {:.4} > ask {:.4}", q.bid, q.ask)
            } else {
                "ok".into()
            },
            None,
            None,
        );
        let age = now - q.ts;
        c.add(
            &tag("quote_fresh", o),
            age <= limits.max_quote_age_seconds && age > -5.0,
            format!("quote age {age:.0}s"),
            Some(age),
            Some(limits.max_quote_age_seconds),
        );
        let mid = q.mid();
        let spread_bps = q.spread() / mid * 1e4;
        c.add(
            &tag("spread", o),
            spread_bps <= limits.max_spread_bps,
            format!("spread {spread_bps:.0} bps"),
            Some(spread_bps),
            Some(limits.max_spread_bps),
        );
        if inst.asset_class == AssetClass::Event {
            let ok = mid > 0.0 && mid < 1.0;
            c.add(
                &tag("event_price", o),
                ok,
                format!("event contract price {mid:.4} (must be in (0, 1))"),
                Some(mid),
                Some(1.0),
            );
        }

        // Conservative execution price: buys at the ask, sells at the bid.
        let side_px = match o.side {
            Side::Buy => q.ask,
            Side::Sell => q.bid,
        };
        let mut reference = if positive(side_px) { side_px } else { mid };
        if let (OrderType::Limit, Some(lp)) = (o.order_type, o.limit_price) {
            if positive(lp) {
                let collar = bps(lp, mid);
                c.add(
                    &tag("price_collar", o),
                    collar <= limits.price_collar_bps,
                    format!("limit {lp:.4} is {collar:.0} bps from mid {mid:.4}"),
                    Some(collar),
                    Some(limits.price_collar_bps),
                );
                reference = match o.side {
                    Side::Buy => reference.min(lp),
                    Side::Sell => reference.max(lp),
                };
            }
        }
        notional += o.quantity.abs() * reference * inst.multiplier();
        exps.push(exp);
        leg_refs.push(reference);
    }
    c.add(
        "order_notional",
        notional <= limits.max_order_notional,
        money(notional),
        Some(notional),
        Some(limits.max_order_notional),
    );

    // 4. Rate limit over the trailing minute (a package is one order).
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
    let mut risk_reducing = true;
    let mut post_qtys = Vec::with_capacity(package.len());
    for o in &package {
        let sym = o.instrument.symbol.as_str();
        let pre: f64 = portfolio
            .holdings
            .iter()
            .filter(|h| h.instrument.symbol == sym)
            .map(|h| h.quantity)
            .sum();
        let post = pre + o.signed_qty();
        let exit = post.abs() < pre.abs() && pre * post >= 0.0;
        // Orders already closing this position have first claim on it.
        let (sells, buys) = open.quantity(sym);
        let closing = if pre > 0.0 { sells } else { buys };
        let over = exit && (post + closing) * pre.signum() < -1e-9;
        if over {
            c.add(
                &tag("exit_quantity", o),
                false,
                format!(
                    "{:.4} of {:.4} held are already being closed by open orders",
                    closing.abs(),
                    pre.abs()
                ),
                Some(closing.abs() + o.quantity),
                Some(pre.abs()),
            );
        }
        risk_reducing &= exit && !over;
        post_qtys.push(post);
    }
    if let Some(why) = &portfolio.value_unknown {
        c.add(
            "book_value",
            risk_reducing,
            format!("the value of the book is not known: {why}"),
            None,
            None,
        );
    }
    if !open.missing.is_empty() {
        c.add(
            "open_order_prices",
            risk_reducing,
            format!("no price for open orders in {}", open.missing.join(", ")),
            None,
            None,
        );
    }
    for (i, o) in package.iter().enumerate() {
        let inst = &o.instrument;
        let (sells, _) = open.quantity(&inst.symbol);
        let post = post_qtys[i];
        let low = if o.side == Side::Sell && !risk_reducing {
            post + sells
        } else {
            post
        };
        if inst.asset_class == AssetClass::Event && low < 0.0 {
            c.add(
                &tag("no_short", o),
                false,
                "event contracts cannot be sold short: buy the other outcome".into(),
                None,
                None,
            );
        } else if !limits.allow_short && low < 0.0 && inst.asset_class != AssetClass::Option {
            c.add(
                &tag("no_short", o),
                false,
                "short selling disabled".into(),
                None,
                None,
            );
        }
        let pos_notional = open.notional(&inst.symbol, post * exps[i].price * inst.multiplier());
        c.add(
            &tag("position_notional", o),
            risk_reducing || pos_notional <= limits.max_position_notional,
            format!("post-trade {}", money(pos_notional)),
            Some(pos_notional),
            Some(limits.max_position_notional),
        );
    }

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
    for o in &package {
        book.entry(o.instrument.symbol.as_str())
            .or_insert((&o.instrument, 0.0, 0.0))
            .2 += o.signed_qty();
    }
    let coming = open.instruments();
    for (sym, (inst, _)) in &coming {
        book.entry(sym).or_insert((inst, 0.0, 0.0));
    }

    let mut gross = 0.0;
    let mut delta_post: BTreeMap<String, f64> = BTreeMap::new();
    let mut delta_pre: BTreeMap<String, f64> = BTreeMap::new();
    let mut gamma_post: BTreeMap<String, f64> = BTreeMap::new();
    let mut gamma_pre: BTreeMap<String, f64> = BTreeMap::new();
    let mut sector_gross: BTreeMap<String, f64> = BTreeMap::new();
    let mut event_loss: BTreeMap<String, f64> = BTreeMap::new();
    let (mut event_loss_pre, mut event_loss_post) = (0.0, 0.0);
    let (mut vega, mut gamma) = (0.0, 0.0);
    let mut vega_each: BTreeMap<&str, f64> = BTreeMap::new();
    let mut missing: Vec<&str> = Vec::new();
    for (hsym, (hinst, pre, post)) in &book {
        let e = match package.iter().position(|o| o.instrument.symbol == *hsym) {
            Some(i) => Some(exps[i]),
            None => instrument_exposure(hinst, quotes, limits, today, rules)
                .or_else(|| coming.get(hsym).map(|x| x.1)),
        };
        let Some(e) = e else {
            if *post != 0.0 || *pre != 0.0 {
                missing.push(hsym);
            }
            continue;
        };
        let m = hinst.multiplier();
        let g = open.notional(hsym, post * e.price * m);
        gross += g;
        if let Some(s) = sector_of(hinst) {
            *sector_gross.entry(s.to_string()).or_default() += g;
        }
        if hinst.asset_class == AssetClass::Event {
            let worst = |q: f64| {
                if q >= 0.0 {
                    q * e.price * m
                } else {
                    -q * (1.0 - e.price) * m
                }
            };
            let (sells, buys) = open.quantity(hsym);
            let most = |q: f64| worst(q).max(worst(q + sells)).max(worst(q + buys));
            event_loss_pre += most(*pre);
            event_loss_post += most(*post);
            event_loss.insert(hsym.to_string(), most(*post));
            continue;
        }
        let und = hinst.underlying().to_string();
        *delta_post.entry(und.clone()).or_default() += post * e.dollar_delta;
        *delta_pre.entry(und.clone()).or_default() += pre * e.dollar_delta;
        *gamma_post.entry(und.clone()).or_default() += post * e.dollar_gamma;
        *gamma_pre.entry(und).or_default() += pre * e.dollar_gamma;
        vega += post * e.vega;
        vega_each.insert(hsym, e.vega);
        gamma += post * e.dollar_gamma;
    }
    if !missing.is_empty() {
        c.add(
            "portfolio_prices",
            // From rules 3 on, a missing price of another holding does not stop an exit.
            risk_reducing && context.as_ref().is_some_and(|x| x.rules >= 3),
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
    let mut unds: Vec<(&str, bool)> = package
        .iter()
        .map(|o| {
            (
                o.instrument.underlying(),
                o.instrument.asset_class == AssetClass::Event,
            )
        })
        .collect();
    unds.sort_unstable();
    unds.dedup();
    for (und, event) in unds {
        let exposure = if event {
            event_loss.get(und).copied().unwrap_or(0.0)
        } else {
            worst_abs(
                delta_post.get(und).copied().unwrap_or(0.0),
                open.push(|p| {
                    if p.inst.underlying() == und {
                        p.qty * p.exp.dollar_delta
                    } else {
                        0.0
                    }
                }),
            )
        };
        let conc = exposure / equity;
        let name = if multi && package.iter().any(|o| o.instrument.underlying() != und) {
            format!("concentration:{und}")
        } else {
            "concentration".to_string()
        };
        c.add(
            &name,
            risk_reducing || conc <= limits.max_concentration_pct,
            format!(
                "{und} {} {:.1}% of equity",
                if event { "worst-case loss" } else { "exposure" },
                conc * 100.0
            ),
            Some(conc),
            Some(limits.max_concentration_pct),
        );
    }
    if let Some(ctx) = context.as_ref().filter(|x| x.rules >= EVENT_RULES) {
        event_checks(&mut c, ctx, &package, &leg_refs, quotes, &event_loss, limits, equity, risk_reducing, &tag);
    }
    if let Some(cap) = limits.max_sector_pct {
        let mut sectors: Vec<&str> = package
            .iter()
            .filter_map(|o| sector_of(&o.instrument))
            .collect();
        sectors.sort_unstable();
        sectors.dedup();
        for sector in sectors {
            let s = sector_gross.get(sector).copied().unwrap_or(0.0) / equity;
            c.add(
                "sector_exposure",
                risk_reducing || s <= cap,
                format!("sector {sector} gross {:.1}% of equity", s * 100.0),
                Some(s),
                Some(cap),
            );
        }
    }
    let additive = |f: &dyn Fn(&super::open_orders::Part) -> f64| {
        open.push(|p| match p.inst.asset_class {
            AssetClass::Event => 0.0,
            _ => p.qty * f(p),
        })
    };
    // The signed figure furthest from zero; without open orders, the figure itself.
    let furthest = |x: f64, (down, up): (f64, f64)| {
        if (x + down).abs() > (x + up).abs() {
            x + down
        } else {
            x + up
        }
    };
    let net_delta = furthest(delta_post.values().sum(), additive(&|p| p.exp.dollar_delta));
    let vega = furthest(vega, additive(&|p| p.exp.vega));
    let gamma = furthest(gamma, additive(&|p| p.exp.dollar_gamma));
    // Rules 5: the whole book revalued (`book`). An exit is never refused for it, so it is not calculated for one.
    let model = context.as_ref().filter(|x| x.rules >= super::book::RULES && !risk_reducing).map(|x| {
        let all = book.values().map(|b| b.0).chain(coming.values().map(|x| x.0));
        super::book::Model::new(all, quotes, &portfolio.returns_history, x, limits, today)
    });
    let post_book: BTreeMap<&str, f64> = book.iter().map(|(k, b)| (*k, b.2)).collect();
    let pre_book: BTreeMap<&str, f64> = book.iter().map(|(k, b)| (*k, b.1)).collect();
    // The side on which the position is more convex, with the volatility moving (TDR2).
    let gamma = match model.as_ref().map(|m| m.side_gamma(&post_book, &open)) {
        Some(w) if w > gamma.abs() => w.copysign(gamma),
        _ => gamma,
    };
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

    // History the VaR model will use must not contain a probable unadjusted
    // split: a 2:1 split read as a −50% day overstates historical VaR, and a
    // reverse split as a +100% day hides short risk.
    let rh = &portfolio.returns_history;
    // Every name that can be in the book, with its largest possible size.
    let (mut delta_all, mut gamma_all) = (delta_post.clone(), gamma_post.clone());
    for p in open.units.iter().flat_map(|u| &u.parts) {
        if p.inst.asset_class != AssetClass::Event {
            let u = p.inst.underlying().to_string();
            let d = delta_all.entry(u.clone()).or_default();
            *d = d.abs() + (p.qty * p.exp.dollar_delta).abs();
            let g = gamma_all.entry(u).or_default();
            *g = g.abs() + (p.qty * p.exp.dollar_gamma).abs();
        }
    }
    let bad: Vec<String> = delta_all
        .keys()
        .filter_map(|u| {
            rh.get(u)
                .and_then(|r| probable_split(r))
                .map(|(i, r)| format!("{u} day {i}: {:+.1}%", r * 100.0))
        })
        .collect();
    if !bad.is_empty() {
        c.add(
            "history_quality",
            risk_reducing,
            format!(
                "probable unadjusted corporate action in returns ({})",
                bad.join("; ")
            ),
            None,
            None,
        );
    }

    // VaR: the larger of delta-normal (parametric) and delta-gamma historical
    // simulation, so fat tails and short convexity are both charged; event
    // contracts add their worst-case loss.
    let conf = limits.var_confidence;
    let fb = limits.fallback_daily_vol;
    if let Some(ctx) = context {
        market_checks(
            &mut c,
            ctx,
            &package,
            &post_qtys,
            &open,
            &book,
            quotes,
            limits,
            &delta_all,
            &gamma_all,
            rh,
            risk_reducing,
            today,
            &unpriced,
            &tag,
        );
    }
    let var = |d: &BTreeMap<String, f64>, g: &BTreeMap<String, f64>| {
        let (hs, par) = match context {
            None => (
                historical_var_es(d, g, rh, conf),
                delta_normal_var(d, rh, fb, conf),
            ),
            Some(ctx) => simulated_var(d, g, rh, &ctx.proxies, fb, conf),
        };
        (par.max(hs.map(|x| x.0).unwrap_or(0.0)), (hs, par))
    };
    let (mut worst_post, (hs_post, par_post)) = open.worst(&delta_post, &gamma_post, var);
    let (mut worst_pre, _) = open.worst(&delta_pre, &gamma_pre, var);
    let mut because = None;
    if let (Some(m), Some(ctx)) = (&model, context) {
        let all = |d: &BTreeMap<String, f64>, g: &BTreeMap<String, f64>| {
            let v = m.var(d, g);
            (v.charged(), v)
        };
        let (post, v) = open.worst(&delta_post, &gamma_post, all);
        let (pre, _) = open.worst(&delta_pre, &gamma_pre, all);
        let why = v.because();
        let mut text = format!("charged for {why}: {}, of which ES {}", money(post), money(v.shortfall));
        (worst_post, worst_pre) = (worst_post.max(post), worst_pre.max(pre));
        match m.simulate(&post_book, &open) {
            Some(Ok(t)) => {
                text.push_str(&format!(", simulated with volatility moving {}", money(t.var.max(t.es))));
                worst_post = worst_post.max(t.var.max(t.es));
                // The book as it was matters only when the limit is passed.
                if (worst_post + event_loss_post) / equity > limits.var_limit_pct {
                    if let Some(Ok(t)) = m.simulate(&pre_book, &open) {
                        worst_pre = worst_pre.max(t.var.max(t.es));
                    }
                }
            }
            Some(Err(e)) => c.add("simulation", false, e, None, None),
            None => {}
        }
        if let Some(k) = ctx.charge.filter(|k| *k > 1.0) {
            (worst_post, worst_pre) = (worst_post * k, worst_pre * k);
            text.push_str(&format!(", × {k} because past forecasts were too low"));
        }
        because = Some(text);
        let now = |k: &str| BTreeMap::from_iter(book.iter().map(|(s, b)| (*s, (b.0, if k == "pre" { b.1 } else { b.2 }))));
        // Every limit below is passed by a book that is no worse than before.
        let mut limit = |name: &str, post: Option<f64>, pre: Option<f64>, cap: f64, detail: String| {
            let share = post.map(|x| x / equity);
            let ok = match (post, pre) {
                (Some(a), Some(b)) => a <= b + 1e-9 * b.abs() || a / equity <= cap,
                (Some(a), None) => a / equity <= cap,
                _ => false,
            };
            c.add(name, ok, detail, share, Some(cap));
        };
        let (a, b) = (m.worst(&post_book, &open), m.worst(&pre_book, &open));
        let known = m.unknown.is_empty();
        limit("scenario", known.then_some(a.loss + event_loss_post), Some(b.loss + event_loss_pre), limits.scenario_limit_pct,
            if known { format!("worst case {} ({:.1}% of equity): {}", money(a.loss + event_loss_post), (a.loss + event_loss_post) / equity * 100.0, a.what) }
            else { format!("cannot revalue {}", m.unknown.join(", ")) });
        let fail = |d, g| open.worst(d, g, |d: &BTreeMap<String, f64>, _: &BTreeMap<String, f64>| {
            let f = m.failing(d);
            (f.0.max(f.1), f)
        });
        let ((a, f), (b, _)) = (fail(&delta_post, &gamma_post), fail(&delta_pre, &gamma_pre));
        limit("correlation_stress", Some(a), Some(b), limits.scenario_limit_pct,
            format!("volatility × 1.5: {} if all holdings move together, {} if hedges come loose", money(f.0), money(f.1)));
        let wv = |q| m.weighted_vega(q, &vega_each, &open);
        let (a, b) = (wv(&post_book), wv(&pre_book));
        limit("vega_by_maturity", Some(a), Some(b), limits.max_vega_pct, format!("{} per point of 3-month volatility", money(a)));
        let (a, b) = (super::book::option_loss(&now("post"), &open, quotes), super::book::option_loss(&now("pre"), &open, quotes));
        limit("option_loss", a, b, limits.max_option_loss_pct,
            a.map_or("an option has no price".into(), |x| format!("the options can lose {} at expiry, without a model", money(x))));
    }
    let var_post = worst_post + event_loss_post;
    let var_pre = worst_pre + event_loss_pre;
    let var_pct = var_post / equity;
    let mut words = match hs_post {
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
    if let Some(t) = because {
        words.push_str(&format!("; {t}"));
    }
    if event_loss_post > 0.0 {
        words.push_str(&format!(
            ", event contracts at worst case {}",
            money(event_loss_post)
        ));
    }
    c.add(
        "var_budget",
        var_post <= var_pre || var_pct <= limits.var_limit_pct,
        format!(
            "post-trade 1d {:.0}% VaR {} ({:.2}% of equity; {words})",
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
            risk_reducing || dd < limits.max_drawdown_pct - super::breakers::LIMIT_EPS,
            format!("drawdown {:.2}% from high-water mark", dd * 100.0),
            Some(dd),
            Some(limits.max_drawdown_pct),
        );
    }
    if let Some(start) = portfolio.day_start_equity.filter(|p| positive(*p)) {
        let dl = (1.0 - portfolio.equity / start).max(0.0);
        c.add(
            "daily_loss_breaker",
            risk_reducing || dl < limits.max_daily_loss_pct - super::breakers::LIMIT_EPS,
            format!("down {:.2}% today", dl * 100.0),
            Some(dl),
            Some(limits.max_daily_loss_pct),
        );
    }

    let reference = leg_refs[0];
    let leg_refs = if multi { leg_refs } else { Vec::new() };
    decision(c, Some(reference), Some(notional), risk_reducing, leg_refs)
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
            pricing: None,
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
            legs: vec![],
            portfolio: p,
            quotes: qs(),
            limits: l,
            now: NOW,
            context: None,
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

    fn call(sym: &str, strike: f64) -> Instrument {
        Instrument {
            symbol: sym.into(),
            asset_class: AssetClass::Option,
            multiplier: None,
            option: Some(OptionSpec {
                underlying: "SPY".into(),
                strike,
                expiry: "2026-12-18".into(),
                right: Right::Call,
            }),
            sector: None,
        }
    }

    fn event(sym: &str) -> Instrument {
        Instrument {
            symbol: sym.into(),
            asset_class: AssetClass::Event,
            multiplier: None,
            option: None,
            sector: None,
        }
    }

    fn leg(inst: Instrument, side: Side, qty: f64) -> OrderProposal {
        OrderProposal {
            instrument: inst,
            side,
            quantity: qty,
            order_type: OrderType::Market,
            limit_price: None,
            source: None,
        }
    }

    fn spread_quotes() -> BTreeMap<String, Quote> {
        let mut m = qs();
        let mut c500 = quote(14.90, 15.10);
        c500.implied_vol = Some(0.20);
        let mut c510 = quote(9.90, 10.10);
        c510.implied_vol = Some(0.20);
        m.insert("SPY261218C00500000".into(), c500);
        m.insert("SPY261218C00510000".into(), c510);
        m
    }

    /// Vega cap between the spread's vega and the naked short's: the short leg
    /// alone fails, the vertical (long 500C / short 510C) passes, because the
    /// package is charged as one book change.
    #[test]
    fn vertical_spread_is_charged_as_a_package_not_leg_by_leg() {
        let long = leg(call("SPY261218C00500000", 500.0), Side::Buy, 10.0);
        let short = leg(call("SPY261218C00510000", 510.0), Side::Sell, 10.0);
        let mut l = RiskLimits::default();
        // Net vega of the vertical is small; each leg alone carries ~10x that.
        let single = |o: OrderProposal, l: &RiskLimits| {
            evaluate(&EvaluateRequest {
                order: o,
                legs: vec![],
                portfolio: snap(),
                quotes: spread_quotes(),
                limits: l.clone(),
                now: NOW,
                context: None,
            })
        };
        let v_short = single(short.clone(), &l)
            .checks
            .iter()
            .find(|c| c.name == "vega")
            .unwrap()
            .value
            .unwrap();
        let pkg = |l: &RiskLimits| {
            evaluate(&EvaluateRequest {
                order: long.clone(),
                legs: vec![short.clone()],
                portfolio: snap(),
                quotes: spread_quotes(),
                limits: l.clone(),
                now: NOW,
                context: None,
            })
        };
        let v_pkg = pkg(&l)
            .checks
            .iter()
            .find(|c| c.name == "vega")
            .unwrap()
            .value
            .unwrap();
        assert!(
            v_pkg < 0.5 * v_short,
            "spread vega {v_pkg} vs naked short {v_short}"
        );
        l.max_abs_vega = 0.5 * (v_pkg + v_short);
        assert!(!single(short.clone(), &l).approved);
        let d = pkg(&l);
        assert!(d.approved, "{}", d.reason);
        // Per-leg checks are named by leg; the package notional is the gross premium.
        assert!(d
            .checks
            .iter()
            .any(|c| c.name == "quote_fresh:SPY261218C00510000"));
        assert_eq!(d.leg_reference_prices, vec![15.10, 9.90]);
        let gross = 10.0 * 15.10 * 100.0 + 10.0 * 9.90 * 100.0;
        assert!((d.order_notional.unwrap() - gross).abs() < 1e-9);
    }

    #[test]
    fn package_repeating_a_symbol_is_rejected() {
        let a = leg(call("SPY261218C00500000", 500.0), Side::Buy, 1.0);
        let d = evaluate(&EvaluateRequest {
            order: a.clone(),
            legs: vec![a],
            portfolio: snap(),
            quotes: spread_quotes(),
            limits: RiskLimits::default(),
            now: NOW,
            context: None,
        });
        assert!(!d.approved && d.reason.contains("package_valid"));
    }

    /// Regression: `Quote::spread` clamps ask − bid at 0, so a crossed market
    /// passed the spread check as a 0 bps spread.
    #[test]
    fn crossed_quote_is_rejected_not_read_as_zero_spread() {
        let mut q = qs();
        q.insert("AAPL".into(), quote(200.10, 199.90));
        let mut r = req(order(Side::Buy, 10.0), snap(), RiskLimits::default());
        r.quotes = q;
        let d = evaluate(&r);
        assert!(!d.approved);
        assert!(
            failed(&d).contains(&"quote_crossed".to_string()),
            "{}",
            d.reason
        );
    }

    /// A long binary loses at most its value: 1000 contracts marked at 0.395 put
    /// $395 at risk, all of it charged to VaR whatever the 1-day volatility.
    /// (A 0.38/0.40 market is a 513 bps spread and fails the default spread cap.)
    #[test]
    fn event_contract_is_charged_at_worst_case_loss() {
        let mut q = qs();
        q.insert("EC:42:UP".into(), quote(0.39, 0.40));
        let mut l = RiskLimits::default();
        l.var_limit_pct = 0.0005; // $500 on $1m
        let mk = |qty: f64, l: &RiskLimits| {
            evaluate(&EvaluateRequest {
                order: leg(event("EC:42:UP"), Side::Buy, qty),
                legs: vec![],
                portfolio: snap(),
                quotes: q.clone(),
                limits: l.clone(),
                now: NOW,
                context: None,
            })
        };
        let d = mk(1000.0, &l);
        assert!(d.approved, "{}", d.reason);
        let var = d.checks.iter().find(|c| c.name == "var_budget").unwrap();
        // Worst case at the mid (0.395): 1000·0.395 = $395 = 0.0395% of equity.
        assert!(
            (var.value.unwrap() - 395.0 / 1e6).abs() < 1e-12,
            "{:?}",
            var
        );
        assert!(!mk(2000.0, &l).approved); // $790 > $500
    }

    #[test]
    fn event_contract_cannot_be_shorted_and_needs_a_probability_price() {
        let mut q = qs();
        q.insert("EC:42:UP".into(), quote(0.38, 0.40));
        q.insert("EC:43:UP".into(), quote(1.00, 1.02));
        let run = |o: OrderProposal| {
            evaluate(&EvaluateRequest {
                order: o,
                legs: vec![],
                portfolio: snap(),
                quotes: q.clone(),
                limits: RiskLimits::default(),
                now: NOW,
                context: None,
            })
        };
        assert!(failed(&run(leg(event("EC:42:UP"), Side::Sell, 10.0)))
            .contains(&"no_short".to_string()));
        assert!(failed(&run(leg(event("EC:43:UP"), Side::Buy, 10.0)))
            .contains(&"event_price".to_string()));
    }

    #[test]
    fn probable_split_flags_split_ratios_not_ordinary_crashes() {
        assert_eq!(probable_split(&[0.01, -0.50, 0.0]), Some((1, -0.50))); // 2:1
        assert_eq!(probable_split(&[-0.6667]).map(|x| x.0), Some(0)); // 3:1
        assert_eq!(probable_split(&[9.0]).map(|x| x.0), Some(0)); // 1:10 reverse
        assert_eq!(probable_split(&[-0.35, 0.29, -0.20]), None); // a crash, not a split
        assert_eq!(probable_split(&[f64::NAN]).map(|x| x.0), Some(0));
    }

    #[test]
    fn unadjusted_split_in_history_blocks_new_risk_but_not_reductions() {
        let mut hist: Vec<f64> = (0..60)
            .map(|i| 0.01 * ((i % 7) as f64 - 3.0) / 3.0)
            .collect();
        hist[30] = -0.50;
        let mut p = snap();
        p.returns_history.insert("AAPL".into(), hist);
        p.holdings.push(Holding {
            instrument: eq("AAPL"),
            quantity: 100.0,
        });
        let d = evaluate(&req(
            order(Side::Buy, 10.0),
            p.clone(),
            RiskLimits::default(),
        ));
        assert!(
            failed(&d).contains(&"history_quality".to_string()),
            "{}",
            d.reason
        );
        let d = evaluate(&req(order(Side::Sell, 50.0), p, RiskLimits::default()));
        assert!(d.approved, "{}", d.reason);
    }

    #[test]
    fn money_format() {
        assert_eq!(money(1234567.4), "$1,234,567");
        assert_eq!(money(-999.0), "-$999");
        assert_eq!(money(0.0), "$0");
    }

    fn ctx_req(o: OrderProposal, p: PortfolioSnapshot) -> EvaluateRequest {
        let rets: Vec<f64> = (0..300)
            .map(|i| 0.012 * ((i * 37 % 101) as f64 / 50.0 - 1.0))
            .collect();
        let sym = o.instrument.symbol.clone();
        let mut r = req(o, p, RiskLimits::default());
        r.portfolio.returns_history = BTreeMap::from([("AAPL".to_string(), rets)]);
        r.context = Some(MarketContext {
            rules: 2,
            volume: BTreeMap::from([("AAPL".to_string(), 1e6)]),
            open_interest: BTreeMap::from([(sym.clone(), 1e4)]),
            sessions_to_expiry: BTreeMap::from([(sym, 20.0)]),
            ..Default::default()
        });
        r
    }

    #[test]
    fn unknown_history_volume_and_twenty_percent_of_volume_are_refused_but_exits_are_not() {
        let mut r = ctx_req(order(Side::Buy, 10.0), snap());
        assert!(evaluate(&r).approved, "{}", evaluate(&r).reason);
        r.context
            .as_mut()
            .unwrap()
            .volume
            .insert("AAPL".into(), 50.0);
        assert_eq!(failed(&evaluate(&r)), ["exit_days"]);
        r.context.as_mut().unwrap().volume.clear();
        assert_eq!(failed(&evaluate(&r)), ["exit_days"]);
        r.portfolio.returns_history.clear();
        assert!(failed(&evaluate(&r)).contains(&"risk_history".to_string()));
        r.order.side = Side::Sell;
        r.portfolio.holdings.push(Holding {
            instrument: eq("AAPL"),
            quantity: 100.0,
        });
        assert!(evaluate(&r).approved, "{}", evaluate(&r).reason);
    }

    fn open(id: &str, sym: &str, side: Side, qty: f64) -> OpenOrder {
        OpenOrder {
            client_order_id: id.into(),
            package: None,
            instrument: eq(sym),
            side,
            quantity: qty,
            limit_price: None,
        }
    }

    fn held(sym: &str, qty: f64) -> Holding {
        Holding {
            instrument: eq(sym),
            quantity: qty,
        }
    }

    fn check<'a>(d: &'a RiskDecision, name: &str) -> &'a CheckResult {
        d.checks.iter().find(|c| c.name == name).unwrap()
    }

    fn wide() -> RiskLimits {
        RiskLimits {
            max_concentration_pct: 10.0,
            var_limit_pct: 1.0,
            ..Default::default()
        }
    }

    #[test]
    fn resting_buys_use_up_the_position_limit() {
        // Plan PGR2: six buys of $96,000 against $250,000; the third is refused at $288,000.
        let mut p = snap();
        for n in 0..6 {
            let d = evaluate(&req(order(Side::Buy, 480.0), p.clone(), wide()));
            assert_eq!(d.approved, n < 2, "order {n}: {}", d.reason);
            if n == 2 {
                let v = check(&d, "position_notional").value.unwrap();
                assert!((v - 288_000.0).abs() < 100.0, "{v}");
                break;
            }
            p.open_orders
                .push(open(&format!("o{n}"), "AAPL", Side::Buy, 480.0));
        }
    }

    #[test]
    fn a_resting_sale_gives_no_room_for_a_purchase() {
        let mut p = snap();
        p.holdings = vec![held("AAPL", 1200.0)];
        p.open_orders = vec![open("s", "AAPL", Side::Sell, 1000.0)];
        let d = evaluate(&req(order(Side::Buy, 100.0), p.clone(), wide()));
        assert_eq!(failed(&d), ["position_notional"]);
        p.holdings = vec![held("AAPL", 200.0)];
        assert!(evaluate(&req(order(Side::Buy, 100.0), p, wide())).approved);
    }

    #[test]
    fn exits_pass_open_orders_but_cannot_oversell_together() {
        let mut p = snap();
        p.holdings = vec![held("AAPL", 100.0)];
        p.open_orders = vec![
            open("b", "SPY", Side::Buy, 1e6),
            open("s", "AAPL", Side::Sell, 60.0),
        ];
        let d = evaluate(&req(
            order(Side::Sell, 40.0),
            p.clone(),
            RiskLimits::default(),
        ));
        assert!(d.approved && d.risk_reducing, "{}", d.reason);
        let d = evaluate(&req(order(Side::Sell, 41.0), p.clone(), wide()));
        assert!(failed(&d).contains(&"exit_quantity".to_string()));
        // The same for a short being bought back.
        p.holdings = vec![held("AAPL", -100.0)];
        p.open_orders = vec![open("b", "AAPL", Side::Buy, 60.0)];
        assert!(evaluate(&req(order(Side::Buy, 40.0), p.clone(), wide())).approved);
        assert!(!evaluate(&req(order(Side::Buy, 41.0), p, wide())).approved);
    }

    #[test]
    fn an_unknown_value_stops_new_risk_only() {
        let mut p = snap();
        p.holdings = vec![held("AAPL", 100.0)];
        p.value_unknown = Some("SPY has no good price for 16 minutes".into());
        assert_eq!(
            failed(&evaluate(&req(order(Side::Buy, 1.0), p.clone(), wide()))),
            ["book_value"]
        );
        assert!(evaluate(&req(order(Side::Sell, 1.0), p, wide())).approved);
    }

    #[test]
    fn an_open_order_without_a_price_stops_new_risk_only() {
        let mut p = snap();
        p.holdings = vec![held("AAPL", 100.0)];
        p.open_orders = vec![open("x", "NOPE", Side::Buy, 1.0)];
        assert_eq!(
            failed(&evaluate(&req(order(Side::Buy, 1.0), p.clone(), wide()))),
            ["open_order_prices"]
        );
        assert!(evaluate(&req(order(Side::Sell, 1.0), p, wide())).approved);
    }

    #[test]
    fn no_open_orders_changes_nothing() {
        let mut p = snap();
        p.holdings = vec![held("AAPL", 100.0), held("SPY", -50.0)];
        let text = serde_json::to_string(&p).unwrap();
        assert!(!text.contains("open_orders") && !text.contains("value_unknown"));
        let a = evaluate(&req(
            order(Side::Buy, 10.0),
            p.clone(),
            RiskLimits::default(),
        ));
        p.open_orders = vec![open("z", "AAPL", Side::Buy, 0.0)];
        let b = evaluate(&req(order(Side::Buy, 10.0), p, RiskLimits::default()));
        assert_eq!(a, b);
    }

    #[test]
    fn worst_var_is_the_worst_over_every_combination() {
        // Seven open orders in two correlated names: the search equals full enumeration.
        let mut x = 42u64;
        let mut rnd = || {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (x >> 33) as f64 / (1u64 << 31) as f64 - 0.5
        };
        for _ in 0..40 {
            let r1: Vec<f64> = (0..300).map(|_| 0.04 * rnd()).collect();
            let r2: Vec<f64> = r1.iter().map(|a| 0.7 * a + 0.02 * rnd()).collect();
            let rh = BTreeMap::from([("AAPL".to_string(), r1), ("SPY".to_string(), r2)]);
            let orders: Vec<OpenOrder> = (0..7)
                .map(|i| {
                    let side = if rnd() > 0.0 { Side::Buy } else { Side::Sell };
                    open(
                        &i.to_string(),
                        if i % 2 == 0 { "AAPL" } else { "SPY" },
                        side,
                        1.0 + 300.0 * rnd().abs(),
                    )
                })
                .collect();
            let l = RiskLimits::default();
            let quotes = qs();
            let book = OpenBook::new(&orders, &quotes, &l, 0, 0);
            let base = BTreeMap::from([
                ("AAPL".to_string(), 1e5 * rnd()),
                ("SPY".to_string(), 1e5 * rnd()),
            ]);
            let none = BTreeMap::new();
            let var = |d: &BTreeMap<String, f64>, g: &BTreeMap<String, f64>| {
                let h = historical_var_es(d, g, &rh, 0.99).map_or(0.0, |v| v.0);
                (h.max(delta_normal_var(d, &rh, 0.03, 0.99)), ())
            };
            let mut full = 0.0f64;
            for mask in 0..(1 << 7) {
                let mut d = base.clone();
                for (i, u) in book
                    .units
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| mask >> i & 1 == 1)
                {
                    let _ = i;
                    *d.get_mut(u.parts[0].inst.underlying()).unwrap() +=
                        u.parts[0].qty * u.parts[0].exp.dollar_delta;
                }
                full = full.max(var(&d, &none).0);
            }
            let found = book.worst(&base, &none, var).0;
            assert!((found - full).abs() < 1e-6 * full, "{found} against {full}");
        }
    }

    #[test]
    fn the_legs_of_a_package_fill_together() {
        // A long and a short leg in one package cancel; as two orders each counts alone.
        let mut a = open("p1", "AAPL", Side::Buy, 1000.0);
        let mut b = open("p2", "AAPL", Side::Sell, 1000.0);
        let (q, l) = (qs(), RiskLimits::default());
        let up = |o: &[OpenOrder]| {
            OpenBook::new(o, &q, &l, 0, 0)
                .push(|p| p.qty * p.exp.dollar_delta)
                .1
        };
        assert!(up(&[a.clone(), b.clone()]) > 199_000.0);
        a.package = Some("p".into());
        b.package = Some("p".into());
        assert!(up(&[a, b]) < 200.0);
    }

    #[test]
    fn selling_the_cover_leaves_the_calls_uncovered() {
        let call = Instrument {
            symbol: "AAPL270115C00220000".into(),
            asset_class: AssetClass::Option,
            multiplier: None,
            option: Some(OptionSpec {
                underlying: "AAPL".into(),
                strike: 220.0,
                expiry: "2027-01-15".into(),
                right: Right::Call,
            }),
            sector: None,
        };
        let mut p = snap();
        p.holdings = vec![held("AAPL", 100.0)];
        let mut r = req(order(Side::Sell, 1.0), p, wide());
        r.order.instrument = call;
        r.quotes
            .insert("AAPL270115C00220000".into(), quote(5.0, 5.1));
        r.context = Some(MarketContext {
            rules: 3,
            proxies: BTreeMap::from([(
                "AAPL".to_string(),
                (0..300).map(|i| 0.01 * (i as f64).sin()).collect(),
            )]),
            open_interest: BTreeMap::from([("AAPL270115C00220000".to_string(), 1e5)]),
            sessions_to_expiry: BTreeMap::from([("AAPL270115C00220000".to_string(), 40.0)]),
            ..Default::default()
        });
        assert!(evaluate(&r).approved, "{}", evaluate(&r).reason);
        r.portfolio.open_orders = vec![open("s", "AAPL", Side::Sell, 100.0)];
        assert_eq!(failed(&evaluate(&r)), ["uncovered_calls"]);
    }
}
