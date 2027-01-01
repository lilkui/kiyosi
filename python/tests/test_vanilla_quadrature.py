"""Vanilla quadrature contracts and independent numerical references."""

import pytest
import QuantLib as ql
from kiyosi import (
    pricing,
)
from kiyosi.instruments import AmericanOption, EuropeanOption
from kiyosi.pricing import numerical_greeks
from quantlib_reference import american
from support.assertions import assert_strike_batch_limit
from test_binomial import END, GREEKS, START, contract, market


def test_american_quadrature_rejects_oversized_strike_iterable():
    assert_strike_batch_limit(
        pricing.QuadratureVanillaEngine(),
        contract(AmericanOption, "put"),
        market(),
        1 << 20,
        "strike batch exceeds",
    )


@pytest.mark.parametrize("direction", ("call", "put"))
@pytest.mark.parametrize(
    "spot,rate,dividend,sigma",
    (
        (80, 0.04, 0.01, 0.3),
        (100, 0.05, 0.02, 0.2),
        (120, -0.02, -0.03, 0.4),
        (100, 0, 0, 0.01),
    ),
)
def test_european_prices_and_all_greeks_match_analytic(
    subtests, direction, spot, rate, dividend, sigma
):
    engine = pricing.QuadratureVanillaEngine()
    analytic = pricing.AnalyticEuropeanEngine()
    tolerances = {
        "delta": 1e-4,
        "gamma": 1e-4,
        "speed": 1e-4,
        "theta": 0.0365,
        "charm": 0.0365,
        "color": 0.0365,
        "vega": 0.01,
        "volga": 1.0,
        "vanna": 0.01,
        "zomma": 0.01,
        "rho": 0.01,
        "dividend_rho": 0.01,
    }
    option = contract(EuropeanOption, direction)
    context = market(spot, rate, dividend, sigma)
    actual = engine.price_with_greeks(option, context, "all")
    expected = analytic.price_with_greeks(option, context, "all")
    assert actual.price == pytest.approx(expected.price, rel=0, abs=1e-6)
    for name in GREEKS:
        with subtests.test(direction=direction, spot=spot, greek=name):
            assert getattr(actual, name) == pytest.approx(
                getattr(expected, name), rel=0, abs=tolerances[name]
            )


@pytest.mark.parametrize("kind", (EuropeanOption, AmericanOption))
def test_implied_volatility_reprices_both_exercise_styles(kind):
    engine, context = pricing.QuadratureVanillaEngine(), market()
    option = contract(kind, "put")
    quote = engine.price(option, context)
    sigma = pricing.implied_volatility(
        engine,
        option,
        context,
        quote,
        lower_bound=0.1,
        upper_bound=0.3,
        price_tolerance=1e-8,
    )
    assert sigma == pytest.approx(0.2, rel=0, abs=1e-6)


def test_american_volga_and_dividend_rho_match_quantlib_bumps():
    engine = pricing.QuadratureVanillaEngine(
        asset_step_count=768,
        time_step_count=800,
        integration_standard_deviations=10,
    )
    inputs = {
        "option": "put",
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
        base = american.measure(inputs, "price")
        vol_up = american.measure(dict(inputs, volatility=0.31), "price")
        vol_down = american.measure(dict(inputs, volatility=0.29), "price")
        q_up = american.measure(dict(inputs, dividend=0.011), "price")
        q_down = american.measure(dict(inputs, dividend=0.009), "price")
    result = numerical_greeks(
        engine,
        contract(AmericanOption, "put"),
        market(100, 0.04, 0.01, 0.3),
        ["volga", "dividend_rho"],
        volatility_shift=0.01,
        rate_shift=0.001,
    )
    assert result.volga == pytest.approx(
        (vol_up - 2 * base + vol_down) / 0.01**2, rel=0, abs=0.5
    )
    assert result.dividend_rho == pytest.approx((q_up - q_down) / 0.002, rel=0, abs=0.2)
