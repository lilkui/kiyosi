"""Digital Simpson integration, public contracts and independent references."""

import math
from datetime import datetime

import pytest
import QuantLib as ql
from kiyosi import (
    InvalidInputError,
    RootNotBracketedError,
    UnsupportedOperationError,
    pricing,
)
from kiyosi.instruments import AssetOrNothingOption, CashOrNothingOption, EuropeanOption
from kiyosi.pricing import numerical_greeks
from quantlib_reference import digital, oracle
from test_binomial import END, GREEKS, START, contract, market

DIGITAL = (CashOrNothingOption, AssetOrNothingOption)


def test_settings_defaults_and_conversion_boundaries(subtests):
    factory = pricing.QuadratureDigitalEngine
    engine = factory()
    assert engine.asset_step_count == 512
    assert engine.integration_standard_deviations == 8
    assert (
        repr(engine) == "QuadratureDigitalEngine(asset_step_count=512, "
        "integration_standard_deviations=8.0)"
    )
    for value, error in (
        (True, TypeError),
        (4.5, TypeError),
        (2**31, OverflowError),
    ):
        with subtests.test(value=value), pytest.raises(error):
            factory(asset_step_count=value)
    for fields in (
        {"asset_step_count": 3},
        {"integration_standard_deviations": 0},
        {"integration_standard_deviations": -1},
        {"integration_standard_deviations": math.nan},
        {"integration_standard_deviations": math.inf},
    ):
        with subtests.test(fields=fields), pytest.raises(InvalidInputError):
            factory(**fields)
    for value in (True, "8", None):
        with pytest.raises(TypeError):
            factory(integration_standard_deviations=value)
    with pytest.raises(AttributeError):
        engine.asset_step_count = 1024
    with pytest.raises(UnsupportedOperationError):
        engine.price(contract(EuropeanOption), market())


def test_cash_and_asset_prices_and_greeks_match_quantlib(subtests):
    oracle.require_version()
    config = oracle.load_fixture("digital.json")
    profile = next(
        p for p in config["profiles"] if p["engine"] == "QuadratureDigitalEngine"
    )
    engine = pricing.QuadratureDigitalEngine(**profile["settings"])
    cases = dict(digital.scenarios(config))
    for identifier in ("ql-digital-cash-call-100-365d", "ql-digital-asset-put-100-1d"):
        inputs = cases[identifier]
        kind = (
            CashOrNothingOption if inputs["payoff"] == "cash" else AssetOrNothingOption
        )
        option = kind(
            option_type=inputs["option"],
            strike=inputs["strike"],
            effective_time=datetime.fromisoformat(inputs["effective_time"]),
            expiry_time=datetime.fromisoformat(inputs["expiry_time"]),
            **({"payout": inputs["payout"]} if inputs["payoff"] == "cash" else {}),
        )
        context = market(
            inputs["spot"],
            inputs["rate"],
            inputs["dividend"],
            inputs["volatility"],
            datetime.fromisoformat(inputs["valuation"]),
        )
        with ql.SavedSettings():
            reference, uncertainty = oracle.reference(inputs, digital.STABILITY)
        smooth = (option.expiry_time - context.valuation_time).days > 2
        names = tuple(reference.keys() - {"price"}) if smooth else ("delta", "gamma")
        shifts = dict(profile["shifts"])
        if not smooth:
            shifts["spot_shift"] = 0.001
        result = numerical_greeks(engine, option, context, names, **shifts)
        for name in ("price", *names):
            with subtests.test(case=identifier, measure=name):
                assert getattr(result, name) == pytest.approx(
                    reference[name],
                    rel=0,
                    abs=profile["numerical_tolerances"][name]
                    + uncertainty[f"uncertainty_{name}"],
                )
        assert pricing.QuadratureDigitalEngine().price(
            option, context
        ) == pytest.approx(reference["price"], rel=0, abs=1e-7)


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
