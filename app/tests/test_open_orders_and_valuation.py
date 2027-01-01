"""Bindings of `risk::open_orders` and `risk::valuation`: the Python surface sends and reads them
unchanged. The theory (worst case equals full enumeration, exit prices) is tested in Rust."""

from quant_engine.risk import gateway as g

NOW = 1_000_000.0
AAPL = g.Instrument("AAPL")


def _decide(open_orders=(), held=900.0, side="buy", qty=240.0, unknown=None):
    snap = g.PortfolioSnapshot(equity=1_000_000.0, holdings=[g.Holding(AAPL, held)], open_orders=open_orders,
                               value_unknown=unknown)
    limits = g.RiskLimits(max_position_notional=250_000, max_concentration_pct=1.0, var_limit_pct=1.0)
    quotes = {"AAPL": g.Quote(199.95, 200.05, ts=NOW - 1)}
    return g.evaluate(g.OrderProposal(AAPL, side, qty), snap, quotes, limits, now=NOW)


def test_a_second_order_sees_the_first():
    assert _decide().approved
    d = _decide([g.OpenOrder("o1", AAPL, "buy", 240.0)])
    assert not d.approved and "position_notional" in d.reason
    assert _decide([g.OpenOrder("o1", AAPL, "buy", 240.0)], side="sell").approved


def test_unknown_value_refuses_new_risk_only():
    assert "book_value" in _decide(qty=1.0, unknown="no price").reason
    assert _decide(side="sell", unknown="no price").approved


def test_a_snapshot_without_open_orders_is_sent_as_before():
    d = g.PortfolioSnapshot(equity=1.0).to_dict()
    assert "open_orders" not in d and "value_unknown" not in d


def test_value_book():
    v = g.value_book({"cash": 952_000.0, "now": NOW, "market_open": True, "last_close": 0.0, "positions": [
        {"symbol": "AAPL", "asset_class": "equity", "quantity": 240.0, "multiplier": 1.0,
         "quote": g.Quote(20.0, 20.1, ts=NOW).to_dict(), "last": {"price": 200.0, "ts": NOW - 60},
         "doubt": {"price": 20.0, "ts": NOW - 31}}]})
    assert v["unknown"] is None and abs(v["equity"] - 956_800.0) < 1e-9
