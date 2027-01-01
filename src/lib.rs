// `least_squares` asks which rows belong together; one group of all rows is meant as it stands.
#![allow(clippy::single_range_in_vec_init)]

use pyo3::prelude::*;

pub mod black_scholes;
pub mod digital;
pub mod monte_carlo;
pub mod american;
pub mod option;
pub mod quotes;
pub mod fft_pricing;
pub mod fft_pricing_enhanced;
pub mod heston;
pub mod svj;
pub mod greeks;
pub mod performance_monitor;
pub mod risk;
pub mod alpha;
pub mod formula;
pub mod graph;
pub mod rl;
pub mod vol;

#[cfg(test)]
mod fft_pricing_tests;

#[cfg(test)]
mod greeks_tests;

#[cfg(test)]
mod greeks_core_tests;

#[pymodule]
#[pyo3(name = "_core")]
pub fn pricing_engine(m: &Bound<'_, PyModule>) -> PyResult<()> {
    // Phase 1 - Black-Scholes (Optimized)
    m.add_function(wrap_pyfunction!(black_scholes::price_call, m)?)?;
    m.add_function(wrap_pyfunction!(black_scholes::price_put, m)?)?;
    
    // Phase 1 - Batch Processing (Performance Optimized)
    m.add_function(wrap_pyfunction!(black_scholes::price_calls_batch, m)?)?;
    m.add_function(wrap_pyfunction!(black_scholes::price_puts_batch, m)?)?;
    m.add_function(wrap_pyfunction!(black_scholes::price_option_chain, m)?)?;
    
    // Phase 2 - Monte Carlo
    m.add_function(wrap_pyfunction!(monte_carlo::price_call_mc, m)?)?;
    m.add_function(wrap_pyfunction!(monte_carlo::price_put_mc, m)?)?;
    m.add_function(wrap_pyfunction!(monte_carlo::price_mc_with_error, m)?)?;
    m.add_function(wrap_pyfunction!(monte_carlo::price_even, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_run_chance, m)?)?;

    // One contract: Greeks, implied volatility, assignment, profit; and tests of quotes
    m.add_function(wrap_pyfunction!(option::option_greeks_json, m)?)?;
    m.add_function(wrap_pyfunction!(option::option_curve_rate, m)?)?;
    m.add_function(wrap_pyfunction!(option::option_implied_vol_json, m)?)?;
    m.add_function(wrap_pyfunction!(option::option_assignment_json, m)?)?;
    m.add_function(wrap_pyfunction!(option::option_profit_grid_json, m)?)?;
    m.add_function(wrap_pyfunction!(quotes::option_check_chain_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::risk_option_cost_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::risk_min_eigenvalue, m)?)?;

    // Volatility: forecast, cone, event, implied variance, surface; and the state of the market
    m.add_function(wrap_pyfunction!(vol::vol_forecast_json, m)?)?;
    m.add_function(wrap_pyfunction!(vol::vol_cone, m)?)?;
    m.add_function(wrap_pyfunction!(vol::vol_event, m)?)?;
    m.add_function(wrap_pyfunction!(vol::vol_index_json, m)?)?;
    m.add_function(wrap_pyfunction!(vol::vol_surface_json, m)?)?;
    m.add_function(wrap_pyfunction!(vol::vol_surface_at_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::regime_fit_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::regime_states_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::regime_filter_json, m)?)?;

    // American options (Leisen-Reimer binomial)
    m.add_function(wrap_pyfunction!(american::price_american_py, m)?)?;
    
    // Phase 3 - FFT Pricing (Original)
    m.add_function(wrap_pyfunction!(fft_pricing::price_call_fft, m)?)?;
    m.add_function(wrap_pyfunction!(fft_pricing::price_put_fft, m)?)?;
    
    // Phase 3 - FFT Pricing (Enhanced)
    m.add_function(wrap_pyfunction!(fft_pricing_enhanced::price_call_fft_optimized, m)?)?;
    m.add_function(wrap_pyfunction!(fft_pricing_enhanced::price_put_fft_optimized, m)?)?;
    m.add_function(wrap_pyfunction!(fft_pricing_enhanced::price_call_fft_enhanced, m)?)?;
    m.add_function(wrap_pyfunction!(fft_pricing_enhanced::price_put_fft_enhanced, m)?)?;
    
    // Phase 4 - Heston Model
    m.add_function(wrap_pyfunction!(heston::cf_heston, m)?)?;
    m.add_function(wrap_pyfunction!(heston::price_heston_call, m)?)?;
    m.add_function(wrap_pyfunction!(heston::price_heston_put, m)?)?;
    m.add_function(wrap_pyfunction!(heston::price_heston_calls_batch, m)?)?;
    m.add_function(wrap_pyfunction!(heston::validate_feller_condition_py, m)?)?;
    
    // Phase 5 - Greeks Calculator (Optimized)
    m.add_function(wrap_pyfunction!(greeks::calculate_bs_call_greeks, m)?)?;
    m.add_function(wrap_pyfunction!(greeks::calculate_bs_put_greeks, m)?)?;
    m.add_function(wrap_pyfunction!(greeks::calculate_bs_call_greeks_batch, m)?)?;
    m.add_function(wrap_pyfunction!(greeks::calculate_bs_put_greeks_batch, m)?)?;
    m.add_function(wrap_pyfunction!(greeks::calculate_numerical_call_greeks, m)?)?;
    m.add_function(wrap_pyfunction!(greeks::calculate_numerical_put_greeks, m)?)?;
    m.add_function(wrap_pyfunction!(greeks::calculate_fft_call_greeks, m)?)?;
    m.add_function(wrap_pyfunction!(greeks::calculate_fft_put_greeks, m)?)?;
    m.add_function(wrap_pyfunction!(greeks::calculate_heston_call_greeks, m)?)?;
    m.add_function(wrap_pyfunction!(greeks::calculate_heston_put_greeks, m)?)?;
    
    // Phase 6 - Performance Monitoring
    // Risk engine (pre-trade gateway, sizing, reconciliation)
    m.add_function(wrap_pyfunction!(risk::risk_evaluate_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::risk_report_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::risk_backtest_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::risk_size_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::risk_reconcile_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::risk_hedge_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::risk_payoff_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::risk_extremes_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::risk_cost_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::risk_portfolio_breaker_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::risk_value_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::risk_strategy_breaker_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::risk_probable_split, m)?)?;
    m.add_function(wrap_pyfunction!(risk::risk_default_limits_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::risk_portfolio_var_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::risk_historical_var_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::norm_ppf, m)?)?;

    // Alpha layer (forecast combination, skill, calibration, promotion)
    m.add_function(wrap_pyfunction!(alpha::alpha_combine_json, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_rare_loss_json, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_skill_update_json, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_skill_posterior_json, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_calibrate_json, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_calibration_metrics_json, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_bin_of, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_sharpe_json, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_purged_kfold_json, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_promotion_json, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_evidence_json, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_skill_weight_json, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_edge_json, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_record_json, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_search_json, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_search_allowed_json, m)?)?;

    // Other histories, tails, and the yardsticks of learning
    m.add_function(wrap_pyfunction!(risk::scenario_days, m)?)?;
    m.add_function(wrap_pyfunction!(risk::scenario_fit_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::scenario_luck_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::scenario_loss_plan_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::tail_panel_json, m)?)?;
    m.add_function(wrap_pyfunction!(svj::price_svj_call, m)?)?;
    m.add_function(wrap_pyfunction!(svj::view_risk_price, m)?)?;
    m.add_function(wrap_pyfunction!(svj::view_worth, m)?)?;
    m.add_function(wrap_pyfunction!(svj::svj_fit_json, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_weigh_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::risk_goals_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::risk_sequential_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::factors_pca_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::factors_exposures_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::factors_causes_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::portfolio_book_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::portfolio_growth_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::portfolio_equal_risk, m)?)?;
    m.add_function(wrap_pyfunction!(risk::portfolio_covariance, m)?)?;
    m.add_function(wrap_pyfunction!(rl::rl_rewards_json, m)?)?;
    m.add_function(wrap_pyfunction!(rl::rl_hedge_yardstick_json, m)?)?;
    m.add_function(wrap_pyfunction!(rl::rl_hedge_band, m)?)?;
    m.add_function(wrap_pyfunction!(rl::rl_correct_hedge_json, m)?)?;
    m.add_function(wrap_pyfunction!(rl::rl_correct_orders_json, m)?)?;
    m.add_function(wrap_pyfunction!(rl::rl_gate_json, m)?)?;
    m.add_function(wrap_pyfunction!(rl::rl_replayed_json, m)?)?;
    m.add_function(wrap_pyfunction!(rl::rl_act_json, m)?)?;

    // Breadth and signals: report cards, admission, speed, counts, formulas, networks
    m.add_function(wrap_pyfunction!(alpha::alpha_remainder_json, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_alike, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_breadth, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_needed, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_point_card_json, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_share_card_json, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_compare_losses_json, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_direction_json, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_model_card_json, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_speed_json, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_surprise_json, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_fit, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_sessions_until, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_behaviour_json, m)?)?;
    m.add_function(wrap_pyfunction!(alpha::alpha_mean_correlation, m)?)?;
    m.add_function(wrap_pyfunction!(risk::factors_matched_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::factors_relative, m)?)?;
    m.add_function(wrap_pyfunction!(risk::factors_offsets, m)?)?;
    m.add_function(wrap_pyfunction!(risk::risk_reversion_json, m)?)?;
    m.add_function(wrap_pyfunction!(formula::formula_inputs, m)?)?;
    m.add_function(wrap_pyfunction!(formula::formula_value, m)?)?;
    m.add_function(wrap_pyfunction!(graph::graph_concentration_json, m)?)?;
    m.add_function(wrap_pyfunction!(graph::graph_neighbours, m)?)?;
    m.add_function(wrap_pyfunction!(graph::graph_random_links, m)?)?;
    m.add_function(wrap_pyfunction!(graph::graph_net_json, m)?)?;

    // Option book: hedging by band, insurance, causes of a day, far strikes
    m.add_function(wrap_pyfunction!(risk::digital_value, m)?)?;
    m.add_function(wrap_pyfunction!(risk::digital_deviations, m)?)?;
    m.add_function(wrap_pyfunction!(risk::digital_pair_profit, m)?)?;
    m.add_function(wrap_pyfunction!(risk::digital_not_behind, m)?)?;
    m.add_function(wrap_pyfunction!(risk::digital_volatility_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::digital_record_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::digital_stake_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::hedge_advise_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::hedge_simulate_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::hedge_skew_delta, m)?)?;
    m.add_function(wrap_pyfunction!(risk::hedge_insurance_json, m)?)?;
    m.add_function(wrap_pyfunction!(risk::option_ruin_floor, m)?)?;
    m.add_function(wrap_pyfunction!(risk::attribution_split_json, m)?)?;
    m.add_function(wrap_pyfunction!(vol::vol_tail_fit_json, m)?)?;
    m.add_function(wrap_pyfunction!(vol::vol_tail_ratio, m)?)?;

    m.add_function(wrap_pyfunction!(performance_monitor::get_performance_metrics, m)?)?;
    m.add_function(wrap_pyfunction!(performance_monitor::clear_performance_metrics, m)?)?;
    m.add_function(wrap_pyfunction!(performance_monitor::get_all_operation_names, m)?)?;
    m.add_function(wrap_pyfunction!(performance_monitor::reset_all_metrics, m)?)?;
    m.add_function(wrap_pyfunction!(performance_monitor::run_performance_benchmark, m)?)?;
    
    Ok(())
}