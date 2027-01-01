//! Data types of the risk engine. Every type (de)serialises to JSON, which is
//! the engine's interface to Python: one request in, one decision out.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const SECONDS_PER_DAY: f64 = 86_400.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssetClass {
    Equity,
    Option,
    Crypto,
    /// A binary event contract: pays 1 per contract if the outcome happens, else 0.
    Event,
}

impl AssetClass {
    pub fn as_str(&self) -> &'static str {
        match self {
            AssetClass::Equity => "equity",
            AssetClass::Option => "option",
            AssetClass::Crypto => "crypto",
            AssetClass::Event => "event",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Right {
    Call,
    Put,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OptionSpec {
    pub underlying: String,
    pub strike: f64,
    /// Expiry date, `YYYY-MM-DD`.
    pub expiry: String,
    pub right: Right,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Instrument {
    pub symbol: String,
    #[serde(default = "default_asset_class")]
    pub asset_class: AssetClass,
    /// Units per contract. Options default to 100 when omitted.
    #[serde(default)]
    pub multiplier: Option<f64>,
    #[serde(default)]
    pub option: Option<OptionSpec>,
    #[serde(default)]
    pub sector: Option<String>,
}

fn default_asset_class() -> AssetClass {
    AssetClass::Equity
}

impl Instrument {
    pub fn underlying(&self) -> &str {
        self.option
            .as_ref()
            .map(|o| o.underlying.as_str())
            .unwrap_or(&self.symbol)
    }

    pub fn multiplier(&self) -> f64 {
        match (self.multiplier, self.asset_class) {
            (Some(m), _) if m > 0.0 => m,
            (_, AssetClass::Option) => 100.0,
            _ => 1.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Buy,
    Sell,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OrderType {
    Market,
    Limit,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderProposal {
    pub instrument: Instrument,
    pub side: Side,
    pub quantity: f64,
    #[serde(default = "default_order_type")]
    pub order_type: OrderType,
    #[serde(default)]
    pub limit_price: Option<f64>,
    #[serde(default)]
    pub source: Option<String>,
}

fn default_order_type() -> OrderType {
    OrderType::Market
}

impl OrderProposal {
    pub fn signed_qty(&self) -> f64 {
        match self.side {
            Side::Buy => self.quantity,
            Side::Sell => -self.quantity,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Holding {
    pub instrument: Instrument,
    /// Signed quantity: negative is short.
    pub quantity: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Quote {
    pub bid: f64,
    pub ask: f64,
    #[serde(default)]
    pub last: f64,
    /// Quote time, seconds since the Unix epoch (UTC).
    pub ts: f64,
    #[serde(default)]
    pub implied_vol: Option<f64>,
    #[serde(default)]
    pub underlying_price: Option<f64>,
    /// Continuous dividend yield of the underlying, for option Greeks.
    #[serde(default)]
    pub dividend_yield: Option<f64>,
    /// How the option is priced (rules 4). Without it: the formula and defaults of rules 1 to 3.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing: Option<OptionPricing>,
}

/// The market data an option is priced with, the same for the gate, the chain and every screen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OptionPricing {
    /// Continuous rate for the option's own maturity.
    pub rate: f64,
    /// (years from the decision to the ex-date, cash per share).
    #[serde(default)]
    pub dividends: Vec<(f64, f64)>,
    #[serde(default)]
    pub american: bool,
}

impl Quote {
    pub fn mid(&self) -> f64 {
        if self.bid > 0.0 && self.ask > 0.0 {
            0.5 * (self.bid + self.ask)
        } else {
            self.last
        }
    }

    pub fn spread(&self) -> f64 {
        if self.bid > 0.0 && self.ask > 0.0 {
            (self.ask - self.bid).max(0.0)
        } else {
            0.0
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PortfolioSnapshot {
    pub equity: f64,
    #[serde(default)]
    pub holdings: Vec<Holding>,
    #[serde(default)]
    pub peak_equity: Option<f64>,
    #[serde(default)]
    pub day_start_equity: Option<f64>,
    /// Times of recently submitted orders, epoch seconds.
    #[serde(default)]
    pub recent_order_times: Vec<f64>,
    /// Daily returns per underlying, oldest first, for the VaR check.
    #[serde(default)]
    pub returns_history: BTreeMap<String, Vec<f64>>,
    #[serde(default)]
    pub kill_switch: bool,
    #[serde(default)]
    pub kill_switch_reason: Option<String>,
    /// Trading date `YYYY-MM-DD` for option expiries; defaults to the UTC date of `now`.
    #[serde(default)]
    pub today: Option<String>,
    /// Orders on their way: accepted, submitted, part-filled or of unknown outcome.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_orders: Vec<OpenOrder>,
    /// Why `equity` cannot be relied on (`valuation`); None when it can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_unknown: Option<String>,
}

/// The unfilled part of an order the book may still have to keep.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenOrder {
    pub client_order_id: String,
    /// Legs with the same package fill together.
    #[serde(default)]
    pub package: Option<String>,
    pub instrument: Instrument,
    pub side: Side,
    pub quantity: f64,
    #[serde(default)]
    pub limit_price: Option<f64>,
}

impl OpenOrder {
    pub fn signed_qty(&self) -> f64 {
        match self.side {
            Side::Buy => self.quantity,
            Side::Sell => -self.quantity,
        }
    }
}

/// Limits. Monetary limits are in account currency; `*_pct` are fractions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RiskLimits {
    pub max_order_notional: f64,
    pub max_position_notional: f64,
    /// Gross exposure / equity.
    pub max_gross_exposure_pct: f64,
    /// |$ delta of one underlying| / equity.
    pub max_concentration_pct: f64,
    /// Gross exposure of one sector / equity; `None` disables the check.
    pub max_sector_pct: Option<f64>,
    pub max_orders_per_minute: u32,
    /// Limit price vs mid.
    pub price_collar_bps: f64,
    pub max_spread_bps: f64,
    pub max_quote_age_seconds: f64,
    /// From the equity high-water mark.
    pub max_drawdown_pct: f64,
    pub max_daily_loss_pct: f64,
    /// Post-trade 1-day VaR / equity at `var_confidence`.
    pub var_limit_pct: f64,
    pub var_confidence: f64,
    pub max_abs_dollar_delta: f64,
    /// $ per vol point.
    pub max_abs_vega: f64,
    /// ½·Γ·(1% of spot)²·multiplier, summed.
    pub max_abs_dollar_gamma: f64,
    pub allow_short: bool,
    pub allowed_asset_classes: Vec<AssetClass>,
    pub restricted_symbols: Vec<String>,
    pub risk_free_rate: f64,
    pub default_option_iv: f64,
    /// Daily vol assumed for an underlying with under 20 returns.
    pub fallback_daily_vol: f64,
    /// Daily returns an underlying needs to be simulated on its own history.
    pub min_history: usize,
    /// Allow a position that is net short calls beyond the shares held.
    pub allow_uncovered_calls: bool,
    /// No new short option closer than this to expiry, in sessions.
    pub min_sessions_short_option: f64,
    /// Sessions to unwind a position while trading `exit_participation` of the volume.
    pub max_exit_days: f64,
    pub exit_participation: f64,
    /// Option position / open interest of its contract.
    pub max_open_interest_pct: f64,
    /// Worst cell of the scenario grid / equity (rules 5); also for correlations that fail.
    pub scenario_limit_pct: f64,
    /// |vega| weighted by maturity / equity, per point of 3-month volatility.
    pub max_vega_pct: f64,
    /// Largest possible loss of all options together / equity, without a model.
    pub max_option_loss_pct: f64,
    /// At risk in one event contract, and in all contracts of one underlying and window / equity (rules 6).
    pub max_event_contract_pct: f64,
    pub max_event_window_pct: f64,
}

impl Default for RiskLimits {
    fn default() -> Self {
        RiskLimits {
            max_order_notional: 100_000.0,
            max_position_notional: 250_000.0,
            max_gross_exposure_pct: 2.0,
            max_concentration_pct: 0.25,
            max_sector_pct: None,
            max_orders_per_minute: 30,
            price_collar_bps: 200.0,
            max_spread_bps: 500.0,
            max_quote_age_seconds: 60.0,
            max_drawdown_pct: 0.10,
            max_daily_loss_pct: 0.03,
            var_limit_pct: 0.05,
            var_confidence: 0.99,
            max_abs_dollar_delta: 500_000.0,
            max_abs_vega: 20_000.0,
            max_abs_dollar_gamma: 50_000.0,
            allow_short: true,
            allowed_asset_classes: vec![
                AssetClass::Equity,
                AssetClass::Option,
                AssetClass::Crypto,
                AssetClass::Event,
            ],
            restricted_symbols: vec![],
            risk_free_rate: 0.04,
            default_option_iv: 0.30,
            fallback_daily_vol: 0.03,
            min_history: 250,
            allow_uncovered_calls: false,
            min_sessions_short_option: 5.0,
            max_exit_days: 1.0,
            exit_participation: 0.10,
            max_open_interest_pct: 0.05,
            scenario_limit_pct: 0.10,
            max_vega_pct: 0.005,
            max_option_loss_pct: 0.10,
            max_event_contract_pct: 0.0025,
            max_event_window_pct: 0.01,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckResult {
    pub name: String,
    pub passed: bool,
    pub detail: String,
    pub value: Option<f64>,
    pub limit: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RiskDecision {
    pub approved: bool,
    pub reason: String,
    pub reference_price: Option<f64>,
    pub order_notional: Option<f64>,
    pub risk_reducing: bool,
    pub checks: Vec<CheckResult>,
    /// Reference price of each leg of a package, in leg order; empty for one order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub leg_reference_prices: Vec<f64>,
}

/// What the gate itself found out about the market, and the version of its rules.
///
/// A request without a context is evaluated by the rules in force before it existed,
/// so older stored decisions replay unchanged. With one, `returns_history` holds only
/// names with a full history, joined by date, and everything missing is named here
/// rather than left out.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MarketContext {
    pub rules: u32,
    /// Underlyings with a short history → the returns of a stand-in on the same dates.
    pub proxies: BTreeMap<String, Vec<f64>>,
    /// Underlyings with no usable history → why.
    pub no_history: BTreeMap<String, String>,
    /// Median daily volume over 20 sessions, in units, by symbol.
    pub volume: BTreeMap<String, f64>,
    /// Open interest in contracts, by option symbol.
    pub open_interest: BTreeMap<String, f64>,
    pub sessions_to_expiry: BTreeMap<String, f64>,
    /// Option quotes that failed a test (`quotes::check`) → why. From rules 4 on they stop new risk.
    pub quote_problems: BTreeMap<String, String>,
    /// Underlyings that are funds: they are not tested for the ±30% and −50% of a single company.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub funds: Vec<String>,
    /// The market fund, whose volatility the volatility moves were measured against.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub market_vol: Option<f64>,
    /// What a failed score of past forecasts multiplies VaR by (`backtest`), at least 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub charge: Option<f64>,
    /// Event contracts, held, on their way or ordered → what decides them and how close that is (rules 6).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub events: BTreeMap<String, EventWindow>,
}

/// Contracts of the same `window` win and lose together.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EventWindow {
    pub window: String,
    /// Share of its life that is left.
    pub left: f64,
    /// Distance of the price from the strike in standard deviations of the time left; none: not known.
    pub deviations: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvaluateRequest {
    pub order: OrderProposal,
    /// Further legs sent with `order` as one package (a spread); see `gateway::evaluate`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub legs: Vec<OrderProposal>,
    pub portfolio: PortfolioSnapshot,
    pub quotes: BTreeMap<String, Quote>,
    #[serde(default)]
    pub limits: RiskLimits,
    /// Decision time, epoch seconds. Explicit so decisions replay exactly.
    pub now: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<MarketContext>,
}

/// Days since 1970-01-01 of a `YYYY-MM-DD` date (proleptic Gregorian).
pub fn days_from_civil(date: &str) -> Option<i64> {
    let mut it = date.trim().splitn(3, '-');
    let y: i64 = it.next()?.parse().ok()?;
    let m: i64 = it.next()?.parse().ok()?;
    let d: i64 = it.next()?.get(0..2).unwrap_or("").parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates() {
        assert_eq!(days_from_civil("1970-01-01"), Some(0));
        assert_eq!(days_from_civil("2000-03-01"), Some(11_017));
        assert_eq!(
            days_from_civil("2026-12-18").unwrap() - days_from_civil("2026-11-18").unwrap(),
            30
        );
        assert_eq!(days_from_civil("2026-13-01"), None);
        assert_eq!(days_from_civil("garbage"), None);
    }
}
