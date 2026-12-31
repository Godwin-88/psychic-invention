//! What the book is worth now: cash + Σ quantity × exit price × multiplier.
//!
//! The exit price is the side of the quote at which the position could be closed: the
//! bid for a long, the ask for a short (Hull, *Options, Futures and Other Derivatives*,
//! ch. 2, daily settlement; Taleb, *Dynamic Hedging* ch. 4, liquidity holes: a midpoint is
//! not a price anyone pays). A long option with no bid but an ask is worth 0.
//!
//! No good quote is never read as "no loss". In market hours a mark older than
//! `max_age_seconds` makes the value `unknown`; the last price is still used for display,
//! and the gateway refuses new risk. When the market is closed the last mark of the
//! session counts.
//!
//! One bad quote must not trip a breaker that only a person can reset: a move of more than
//! `jump` that also moves net worth by more than `min_effect` stays "in doubt", valued at
//! the last mark, until a later quote at least `confirm_seconds` newer agrees with it.

use super::types::{AssetClass, Quote};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Mark {
    pub price: f64,
    /// Quote (or fill) time, epoch seconds.
    pub ts: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookPosition {
    pub symbol: String,
    pub asset_class: AssetClass,
    /// Signed: negative is short.
    pub quantity: f64,
    pub multiplier: f64,
    #[serde(default)]
    pub quote: Option<Quote>,
    #[serde(default)]
    pub last: Option<Mark>,
    /// A reading that has not been confirmed yet.
    #[serde(default)]
    pub doubt: Option<Mark>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ValuationParams {
    pub max_age_seconds: f64,
    pub jump: f64,
    pub min_effect: f64,
    pub confirm_seconds: f64,
}

impl Default for ValuationParams {
    fn default() -> Self {
        ValuationParams {
            max_age_seconds: 900.0,
            jump: 0.20,
            min_effect: 0.005,
            confirm_seconds: 30.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ValuationRequest {
    pub cash: f64,
    pub positions: Vec<BookPosition>,
    pub now: f64,
    /// Whether the stock market is open; crypto and event contracts always are.
    pub market_open: bool,
    /// Close of the last finished session, epoch seconds.
    pub last_close: f64,
    #[serde(default)]
    pub params: ValuationParams,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MarkStatus {
    /// Priced from a new quote.
    Fresh,
    /// The last mark is still good.
    Held,
    /// A jump waiting for a second reading; valued at the last mark.
    Doubt,
    /// No good price: valued at the last one known, or at nothing.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MarkResult {
    pub symbol: String,
    pub price: Option<f64>,
    pub ts: Option<f64>,
    pub status: MarkStatus,
    pub doubt: Option<Mark>,
    pub value: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Valuation {
    pub equity: f64,
    /// Why the value cannot be relied on; None when it can.
    pub unknown: Option<String>,
    pub marks: Vec<MarkResult>,
}

/// The price at which `quantity` could be closed, or None if the quote is unusable.
pub fn exit_price(q: &Quote, quantity: f64, class: AssetClass) -> Option<f64> {
    if !(q.bid.is_finite() && q.ask.is_finite() && q.ts.is_finite()) || q.bid < 0.0 || q.ask < 0.0 {
        return None;
    }
    if q.bid > 0.0 && q.ask > 0.0 && q.bid > q.ask {
        return None;
    }
    let p = if quantity >= 0.0 { q.bid } else { q.ask };
    let worthless = quantity >= 0.0 && class == AssetClass::Option && q.bid == 0.0 && q.ask > 0.0;
    (p > 0.0 || worthless).then_some(p)
}

pub fn value(r: &ValuationRequest) -> Result<Valuation, String> {
    if !(r.cash.is_finite() && r.now.is_finite() && r.last_close.is_finite()) {
        return Err("cash and times must be finite".into());
    }
    if let Some(p) = r
        .positions
        .iter()
        .find(|p| !(p.quantity.is_finite() && p.multiplier.is_finite() && p.multiplier > 0.0))
    {
        return Err(format!(
            "{}: quantity or multiplier is not usable",
            p.symbol
        ));
    }
    let k = &r.params;
    let before: f64 = r.cash
        + r.positions
            .iter()
            .map(|p| p.quantity * p.multiplier * p.last.map_or(0.0, |m| m.price))
            .sum::<f64>();
    let mut why: Vec<String> = Vec::new();
    let mut marks = Vec::with_capacity(r.positions.len());
    let mut equity = r.cash;
    for p in &r.positions {
        let open = r.market_open || matches!(p.asset_class, AssetClass::Crypto | AssetClass::Event);
        let last = p.last.filter(|m| m.price.is_finite() && m.ts.is_finite());
        let good_until_open =
            !open && last.is_some_and(|m| m.ts >= r.last_close - k.max_age_seconds);
        let reading = p
            .quote
            .as_ref()
            .filter(|_| !good_until_open)
            .filter(|q| r.now - q.ts > -5.0 && (!open || r.now - q.ts <= k.max_age_seconds))
            .and_then(|q| {
                exit_price(q, p.quantity, p.asset_class).map(|x| Mark { price: x, ts: q.ts })
            });
        let units = p.quantity * p.multiplier;
        let far = |a: f64, b: f64| b == 0.0 || (a / b - 1.0).abs() > k.jump;
        let (price, status, doubt) = match (reading, last) {
            (Some(x), Some(l))
                if x.price != l.price
                    && far(x.price, l.price)
                    && (units * (x.price - l.price)).abs() > k.min_effect * before.abs() =>
            {
                match p
                    .doubt
                    .filter(|d| !(d.price != x.price && far(x.price, d.price)))
                {
                    Some(d) if x.ts - d.ts >= k.confirm_seconds => {
                        (Some(x), MarkStatus::Fresh, None)
                    }
                    Some(d) => (Some(l), MarkStatus::Doubt, Some(d)),
                    None => (Some(l), MarkStatus::Doubt, Some(x)),
                }
            }
            (Some(x), _) => (Some(x), MarkStatus::Fresh, None),
            (None, Some(l)) if good_until_open || r.now - l.ts <= k.max_age_seconds => {
                (Some(l), MarkStatus::Held, p.doubt)
            }
            (None, l) => (l, MarkStatus::Unknown, p.doubt),
        };
        match status {
            MarkStatus::Doubt => why.push(format!(
                "{} reads {:.4}, over {:.0}% from its last price {:.4}: waiting for a second reading",
                p.symbol,
                reading.map_or(0.0, |m| m.price),
                k.jump * 100.0,
                last.map_or(0.0, |m| m.price)
            )),
            MarkStatus::Unknown => why.push(match last {
                Some(l) => format!("{} has no good price for {:.0} minutes", p.symbol, (r.now - l.ts) / 60.0),
                None => format!("{} has no price", p.symbol),
            }),
            _ => {}
        }
        let value = units * price.map_or(0.0, |m| m.price);
        equity += value;
        marks.push(MarkResult {
            symbol: p.symbol.clone(),
            price: price.map(|m| m.price),
            ts: price.map(|m| m.ts),
            status,
            doubt,
            value,
        });
    }
    Ok(Valuation {
        equity,
        unknown: (!why.is_empty()).then(|| why.join("; ")),
        marks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: f64 = 1_795_014_000.0;

    fn q(bid: f64, ask: f64, age: f64) -> Option<Quote> {
        Some(Quote {
            bid,
            ask,
            last: 0.0,
            ts: NOW - age,
            implied_vol: None,
            underlying_price: None,
            dividend_yield: None,
            pricing: None,
        })
    }

    fn pos(qty: f64, quote: Option<Quote>, last: Option<(f64, f64)>) -> BookPosition {
        BookPosition {
            symbol: "AAPL".into(),
            asset_class: AssetClass::Equity,
            quantity: qty,
            multiplier: 1.0,
            quote,
            last: last.map(|(price, age)| Mark {
                price,
                ts: NOW - age,
            }),
            doubt: None,
        }
    }

    fn run(cash: f64, p: BookPosition, open: bool) -> Valuation {
        value(&ValuationRequest {
            cash,
            positions: vec![p],
            now: NOW,
            market_open: open,
            last_close: NOW - 3600.0,
            params: ValuationParams::default(),
        })
        .unwrap()
    }

    #[test]
    fn long_at_the_bid_short_at_the_ask_options_times_100() {
        let v = run(
            1000.0,
            pos(10.0, q(99.0, 101.0, 1.0), Some((100.0, 60.0))),
            true,
        );
        assert_eq!((v.equity, v.unknown), (1990.0, None));
        let v = run(
            1000.0,
            pos(-10.0, q(99.0, 101.0, 1.0), Some((100.0, 60.0))),
            true,
        );
        assert_eq!(v.equity, -10.0);
        let mut o = pos(-2.0, q(3.0, 3.2, 1.0), Some((3.1, 60.0)));
        o.asset_class = AssetClass::Option;
        o.multiplier = 100.0;
        assert!((run(1000.0, o, true).equity - 360.0).abs() < 1e-9);
    }

    #[test]
    fn a_crash_counts_after_the_second_reading_and_not_before() {
        // Plan J1: 240 AAPL bought at 200, now 20, cash 952,000.
        let first = run(
            952_000.0,
            pos(240.0, q(20.0, 20.01, 1.0), Some((200.0, 60.0))),
            true,
        );
        assert_eq!(first.equity, 1_000_000.0);
        assert!(first.unknown.is_some());
        let mut p = pos(240.0, q(20.0, 20.01, 1.0), Some((200.0, 90.0)));
        p.doubt = Some(Mark {
            price: 20.0,
            ts: NOW - 31.0,
        });
        let second = run(952_000.0, p.clone(), true);
        assert_eq!((second.equity, second.unknown), (956_800.0, None));
        // The same frozen quote read again is not a second reading.
        p.doubt = Some(Mark {
            price: 20.0,
            ts: NOW - 1.0,
        });
        assert!(run(952_000.0, p, true).unknown.is_some());
    }

    #[test]
    fn a_bad_quote_that_goes_away_leaves_no_trace() {
        let mut p = pos(240.0, q(199.0, 199.1, 1.0), Some((200.0, 90.0)));
        p.doubt = Some(Mark {
            price: 20.0,
            ts: NOW - 60.0,
        });
        let v = run(952_000.0, p, true);
        assert_eq!(
            (v.equity, v.marks[0].doubt),
            (952_000.0 + 240.0 * 199.0, None)
        );
    }

    #[test]
    fn small_positions_may_jump() {
        let v = run(1e6, pos(10.0, q(5.0, 5.1, 1.0), Some((10.0, 60.0))), true);
        assert_eq!((v.equity, v.unknown), (1_000_050.0, None));
    }

    #[test]
    fn no_quote_is_unknown_after_15_minutes_in_market_hours_only() {
        assert!(run(0.0, pos(1.0, None, Some((100.0, 899.0))), true)
            .unknown
            .is_none());
        let v = run(0.0, pos(1.0, None, Some((100.0, 960.0))), true);
        assert!(v.unknown.unwrap().contains("16 minutes"));
        assert_eq!(v.equity, 100.0);
        assert!(run(0.0, pos(1.0, None, Some((100.0, 4000.0))), false)
            .unknown
            .is_none());
        assert!(run(0.0, pos(1.0, None, Some((100.0, 90_000.0))), false)
            .unknown
            .is_some());
        assert!(run(0.0, pos(1.0, None, None), true).unknown.is_some());
        // A night-time quote does not replace the close.
        assert_eq!(
            run(
                0.0,
                pos(1.0, q(90.0, 99.0, 1.0), Some((100.0, 4000.0))),
                false
            )
            .equity,
            100.0
        );
    }

    #[test]
    fn unusable_quotes_are_not_prices() {
        for bad in [
            q(101.0, 100.0, 1.0),
            q(0.0, 100.0, 1.0),
            q(f64::NAN, 1.0, 1.0),
            q(99.0, 100.0, 901.0),
            q(99.0, 100.0, -60.0),
        ] {
            assert_eq!(
                run(0.0, pos(1.0, bad, Some((100.0, 1000.0))), true).marks[0].status,
                MarkStatus::Unknown
            );
        }
        let mut o = pos(1.0, q(0.0, 0.05, 1.0), Some((0.02, 60.0)));
        o.asset_class = AssetClass::Option;
        let v = run(1000.0, o, true);
        assert_eq!((v.equity, v.unknown), (1000.0, None));
    }

    #[test]
    fn homogeneous_and_signed() {
        for scale in [1.0, 7.0] {
            let v = run(
                scale * 100.0,
                pos(scale * 3.0, q(10.0, 10.0, 1.0), Some((10.0, 1.0))),
                true,
            );
            assert!((v.equity - scale * 130.0).abs() < 1e-9);
        }
    }
}
