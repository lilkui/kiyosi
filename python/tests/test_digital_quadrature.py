"""Digital Simpson integration, public contracts and independent references."""

import pytest
import QuantLib as ql
from kiyosi import (
    RootNotBracketedError,
    pricing,
)
from kiyosi.instruments import AssetOrNothingOption, CashOrNothingOption
from kiyosi.pricing import numerical_greeks
from quantlib_reference import oracle
from test_binomial import END, GREEKS, START, contract, market

DIGITAL = (CashOrNothingOption, AssetOrNothingOption)


@pytest.mark.parametrize("kind", DIGITAL)
@pytest.mark.parametrize("direction", ("call", "put"))
def test_all_greeks_selection_volga_dividend_rho_and_volatility_recovery(
    subtests, kind, direction
):
    engine = pricing.QuadratureDigitalEngine(asset_step_count=2048)
    context = market(100, 0.04, 0.01, 0.3)
    tolerances = {
        "delta": 1e-6,
        "gamma": 1e-6,
        "speed": 1e-6,
        "theta": 0.000365,
        "charm": 0.000365,
        "color": 0.000365,
        "vega": 0.0001,
        "volga": 0.01,
        "vanna": 0.0001,
        "zomma": 0.0001,
        "rho": 0.0001,
        "dividend_rho": 0.0001,
    }
    option = contract(kind, direction)
    result = engine.price_with_greeks(option, context, "all")
    expected = pricing.AnalyticDigitalEngine().price_with_greeks(option, context, "all")
    for name in GREEKS:
        with subtests.test(kind=kind, direction=direction, measure=name):
            assert getattr(result, name) == pytest.approx(
                getattr(expected, name), rel=0, abs=tolerances[name]
            )
    selected = engine.price_with_greeks(option, context, "delta")
    assert selected.delta == result.delta
    assert selected.gamma is None
    inputs = {
        "payoff": "cash" if kind is CashOrNothingOption else "asset",
        "payout": 10,
        "option": direction,
        "strike": 100,
        "spot": 100,
        "rate": 0.04,
        "dividend": 0.01,
        "volatility": 0.3,
        "effective_time": START.date().isoformat(),
        "valuation": START.date().isoformat(),
        "expiry_time": END.date().isoformat(),
    }
    with ql.SavedSettings():
        base = oracle.measure(inputs, "price")
        vol_up = oracle.measure(dict(inputs, volatility=0.31), "price")
        vol_down = oracle.measure(dict(inputs, volatility=0.29), "price")
        q_up = oracle.measure(dict(inputs, dividend=0.011), "price")
        q_down = oracle.measure(dict(inputs, dividend=0.009), "price")
    bumped = numerical_greeks(
        engine,
        option,
        context,
        [
            "volga",
            "dividend_rho",
        ],
        volatility_shift=0.01,
        rate_shift=0.001,
    )
    assert bumped.volga == pytest.approx(
        (vol_up - 2 * base + vol_down) / 0.01**2, rel=0, abs=0.0001
    )
    assert bumped.dividend_rho == pytest.approx(
        (q_up - q_down) / 0.002, rel=0, abs=0.000001
    )
    iv_context = market()
    quote = pricing.AnalyticDigitalEngine().price(option, iv_context)
    sigma = pricing.implied_volatility(
        engine, option, iv_context, quote, lower_bound=0.1, upper_bound=0.22
    )
    assert sigma == pytest.approx(0.2, rel=0, abs=1e-7)
    with pytest.raises(RootNotBracketedError):
        pricing.implied_volatility(
            engine,
            option,
            iv_context,
            1e4,
            lower_bound=0.0,
            upper_bound=4.0,
        )
