"""Product-specific spot shifts and numerical Greek controls."""

import inspect
from datetime import timedelta

import pytest
from kiyosi import InvalidInputError
from kiyosi import instruments as i
from kiyosi import pricing as p
from kiyosi.pricing import numerical_greeks
from price_differences import price_differences
from test_binomial import END, START, contract, market


@pytest.mark.parametrize(
    "factory,kind,direction,shift",
    (
        (p.MonteCarloVanillaEngine, i.EuropeanOption, "put", 0.01),
        (p.MonteCarloVanillaEngine, i.AmericanOption, "put", 8.0),
        (p.QuadratureVanillaEngine, i.EuropeanOption, "call", 0.01),
    ),
)
def test_vanilla_spot_shift_selects_the_product_default(
    factory, kind, direction, shift
):
    engine = (
        factory(path_count=256, step_count=4, seed=42)
        if factory is p.MonteCarloVanillaEngine
        else factory()
    )
    option, context = contract(kind, direction), market()
    default = inspect.signature(numerical_greeks).parameters["spot_shift"].default
    assert default is Ellipsis
    expected = engine.price_with_greeks(option, context, "delta").require("delta")
    for value in (default, None, shift):
        result = numerical_greeks(engine, option, context, "delta", spot_shift=value)
        assert result.require("delta") == expected, value


def test_barrier_greek_signature_defaults_can_be_forwarded(subtests):
    vanilla = {
        "option_type": "call",
        "strike": 100,
        "effective_time": START,
        "expiry_time": END,
    }
    engine = p.MonteCarloBarrierEngine(path_count=64, seed=42)
    context = market()
    default = inspect.signature(numerical_greeks).parameters["spot_shift"].default
    for option in (
        i.BarrierOption(**vanilla, barrier_level=120, barrier_type="up_and_out"),
        i.DoubleBarrierOption(
            **vanilla, lower_barrier=80, upper_barrier=120, barrier_type="knock_out"
        ),
    ):
        with subtests.test(contract=type(option).__name__):
            expected = numerical_greeks(engine, option, context, "delta").require(
                "delta"
            )
            for value in (default, 0.01):
                actual = numerical_greeks(
                    engine, option, context, "delta", spot_shift=value
                )
                assert actual.require("delta") == expected
            near = context.replace(spot_price=119.995)
            default_native = engine.price_with_greeks(option, near, ["delta", "gamma"])
            assert default_native.status("delta") == "stencil_unavailable"
            tuned = engine.price_with_greeks(
                option, near, ["delta", "gamma"], spot_shift=0.0001
            )
            tighter = engine.price_with_greeks(
                option, near, ["delta", "gamma"], spot_shift=0.00005
            )
            assert tuned.status("delta") == "available"
            assert tuned.require("delta") < 0
            assert tuned == tighter
            assert tuned.price == engine.price(option, near)
            for invalid in (0, -1, float("inf"), float("nan")):
                with pytest.raises(InvalidInputError):
                    engine.price_with_greeks(option, near, "delta", spot_shift=invalid)
            for invalid in (True, "0.01"):
                with pytest.raises(TypeError):
                    engine.price_with_greeks(option, near, "delta", spot_shift=invalid)


def test_numerical_greeks_use_shared_defaults_and_request_controls(subtests):
    option = contract(i.EuropeanOption)
    context = market(valuation=START + timedelta(days=100))
    controls = {
        "spot_shift": 0.5,
        "volatility_shift": 0.02,
        "rate_shift": 0.1,
        "time_shift": timedelta(days=2),
    }
    engine = p.FiniteDifferenceVanillaEngine(asset_step_count=100, time_step_count=100)
    request = ["gamma", "vega", "rho", "theta"]
    expected = numerical_greeks(engine, option, context, request, **controls)
    reference = price_differences(engine, option, context, request, **controls)
    for greek in request:
        assert expected.require(greek) == pytest.approx(
            getattr(reference, greek), rel=0, abs=1e-8
        )
    parameters = inspect.signature(numerical_greeks).parameters
    for field in controls:
        assert parameters[field].kind is inspect.Parameter.KEYWORD_ONLY
        assert parameters[field].default is Ellipsis
    defaults = numerical_greeks(engine, option, context, request)
    assert (
        numerical_greeks(
            engine,
            option,
            context,
            request,
            **dict.fromkeys(controls, Ellipsis),
        )
        == defaults
    )
    for field, value, greek in (
        ("spot_shift", 10.0, "gamma"),
        ("volatility_shift", 0.1, "vega"),
        ("rate_shift", 0.2, "rho"),
        ("time_shift", timedelta(days=30), "theta"),
    ):
        with subtests.test(field=field):
            shifts = controls | {field: value}
            overridden = numerical_greeks(engine, option, context, request, **shifts)
            reference = price_differences(engine, option, context, [greek], **shifts)
            assert overridden.require(greek) == pytest.approx(
                getattr(reference, greek), rel=0, abs=1e-8
            )
    automatic = {"spot_shift": None, "time_shift": None}
    assert numerical_greeks(engine, option, context, request, **automatic) == defaults
    assert expected.require("rho") == engine.price_with_greeks(
        option, context, "rho", **controls
    ).require("rho")
