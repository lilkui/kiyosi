"""Vanilla quadrature contracts and independent numerical references."""

import math
from datetime import datetime

import pytest
import QuantLib as ql
from kiyosi import (
    InvalidInputError,
    pricing,
)
from kiyosi.instruments import AmericanOption, EuropeanOption
from kiyosi.pricing import numerical_greeks
from quantlib_reference import american, oracle
from test_binomial import END, GREEKS, START, contract, market


def test_american_quadrature_rejects_oversized_strike_iterable():
    def strikes():
        for _ in range(1_048_577):
            yield 100.0
        pytest.fail("read past the first strike exceeding the batch limit")

    with pytest.raises(InvalidInputError, match="strike batch exceeds"):
        pricing.QuadratureVanillaEngine().price_strikes(
            contract(AmericanOption, "put"), market(), strikes=strikes()
        )


def test_settings_defaults_and_conversion_boundaries(subtests):
    factory = pricing.QuadratureVanillaEngine
    engine = factory()
    assert engine.asset_step_count == 512
    assert engine.time_step_count == 200
    assert engine.integration_standard_deviations == 8
    assert (
        repr(engine)
        == "QuadratureVanillaEngine(asset_step_count=512, time_step_count=200, "
        "integration_standard_deviations=8.0)"
    )
    for field in ("asset_step_count", "time_step_count"):
        for value, error in (
            (True, TypeError),
            (4.5, TypeError),
            (2**31, OverflowError),
        ):
            with subtests.test(field=field, value=value), pytest.raises(error):
                factory(**{field: value})
    for fields in (
        {"asset_step_count": 3},
        {"time_step_count": 0},
        {"integration_standard_deviations": 0},
        {"integration_standard_deviations": math.nan},
        {"integration_standard_deviations": math.inf},
    ):
        with subtests.test(fields=fields), pytest.raises(InvalidInputError):
            factory(**fields)
    for value in (True, "8", None):
        with pytest.raises(TypeError):
            factory(integration_standard_deviations=value)
    with pytest.raises(AttributeError):
        engine.time_step_count = 400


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


def test_quantlib_european_profile(subtests):
    oracle.require_version()
    profile = next(
        p
        for p in oracle.load_fixture("numerical_engines.json")["profiles"]
        if p["engine"] == "QuadratureVanillaEngine"
    )
    engine = pricing.QuadratureVanillaEngine(**profile["settings"])
    for scenario in oracle.load_fixture("scenarios.json")["scenarios"]:
        inputs = scenario["inputs"]
        option = EuropeanOption(
            option_type=inputs["option"],
            strike=inputs["strike"],
            effective_time=datetime.fromisoformat(inputs["effective_time"]),
            expiry_time=datetime.fromisoformat(inputs["expiry_time"]),
        )
        context = market(
            inputs["spot"],
            inputs["rate"],
            inputs["dividend"],
            inputs["volatility"],
            datetime.fromisoformat(inputs["valuation"]),
        )
        with ql.SavedSettings():
            reference, metadata = oracle.reference(inputs)
        if oracle.exclusions(inputs):
            reference = {
                k: v for k, v in reference.items() if k in ("price", "delta", "gamma")
            }
        wrapped = inputs["spot"] == 100 and inputs["expiry_time"] == "2026-01-06"
        names = sorted(reference.keys() - {"price"}) if wrapped else []
        result = (
            numerical_greeks(engine, option, context, names, **profile["shifts"])
            if names
            else None
        )
        for name, expected in reference.items():
            if name != "price" and name not in names:
                continue
            with subtests.test(case=scenario["case_id"], measure=name):
                assert (
                    getattr(result, name)
                    if result is not None
                    else engine.price(option, context)
                ) == pytest.approx(
                    expected,
                    rel=0,
                    abs=profile["numerical_tolerances"][name]
                    + metadata[f"uncertainty_{name}"],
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
