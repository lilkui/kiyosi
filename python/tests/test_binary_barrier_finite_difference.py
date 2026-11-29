"""Binary barrier FD prices, monitoring and settlement through the public API."""

import importlib
import math
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
from functools import partial

import pytest
from kiyosi import (
    InvalidInputError,
    MissingHistoryError,
    RootNotBracketedError,
    UnsupportedOperationError,
)
from kiyosi import instruments as ins
from kiyosi.market import (
    BlackScholesMertonParameters,
    PricingContext,
)
from kiyosi.pricing import (
    AnalyticBinaryBarrierEngine,
    FiniteDifferenceBinaryBarrierEngine,
    implied_volatility,
    numerical_greeks,
)
from support.assertions import assert_rejection
from support.terminal import assert_terminal_greeks

START = datetime(2025, 1, 1)
END = datetime(2026, 1, 1)


def market(spot=100, time=START, rate=0.04, dividend=0.01, sigma=0.2):
    return PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=rate, dividend_yield=dividend, volatility=sigma
        ),
        spot_price=spot,
        valuation_time=time,
    )


def touch(payoff_type="cash", **changes):
    terms = {"effective_time": START, "expiry_time": END, "barrier_level": 120.13}
    terms["barrier_type"] = "up_and_in"
    terms["payoff_type"] = payoff_type
    if payoff_type == "cash":
        terms["payout"] = 10
    return ins.TouchOption(**(terms | changes))


def test_continuous_touch_settlements_match_analytics():
    engine = FiniteDifferenceBinaryBarrierEngine()
    for payoff_type in ("cash", "asset"):
        for kind in ("up_and_in", "up_and_out", "down_and_in", "down_and_out"):
            for timing in ("at_expiry", "at_hit"):
                if kind.endswith("_out") and timing == "at_hit":
                    continue
                option = touch(
                    payoff_type,
                    barrier_type=kind,
                    barrier_level=79.87 if kind.startswith("down") else 120.13,
                    settlement_timing=timing,
                )
                assert engine.price(option, market()) == pytest.approx(
                    AnalyticBinaryBarrierEngine().price(option, market()),
                    rel=0,
                    abs=(0.02 if option.payoff_type == "asset" else 0.002),
                )


def test_history_expiry_greeks_and_solvers_preserve_inputs():
    engine = FiniteDifferenceBinaryBarrierEngine(asset_upper_boundary=400)
    option = touch(touch_state="untouched")
    ctx = market(time=datetime(2025, 1, 2))
    result = engine.price_with_greeks(option, ctx, greeks="all")
    greeks = (
        "delta",
        "gamma",
        "speed",
        "theta",
        "charm",
        "color",
        "vega",
        "vanna",
        "zomma",
        "rho",
    )
    assert all(math.isfinite(getattr(result, g)) for g in greeks)
    h = 0.01
    up = engine.price(
        option,
        market(100 + h, datetime(2025, 1, 2)),
    )
    down = engine.price(
        option,
        market(100 - h, datetime(2025, 1, 2)),
    )
    assert result.delta == pytest.approx((up - down) / (2 * h), rel=0, abs=1e-6)
    assert result.gamma == pytest.approx(
        (up - 2 * result.price + down) / h**2, rel=0, abs=1e-6
    )
    assert implied_volatility(
        engine,
        option,
        ctx,
        result.price,
        lower_bound=0.1,
        upper_bound=0.3,
    ) == pytest.approx(0.2, rel=0, abs=1e-7)
    assert_rejection(
        RootNotBracketedError,
        implied_volatility,
        engine,
        option,
        ctx,
        -1,
        lower_bound=0.0,
        upper_bound=4.0,
    )
    assert_rejection(MissingHistoryError, engine.price, touch(), ctx)
    assert_rejection(
        InvalidInputError,
        engine.price,
        option.replace(
            touch_state="touched",
        ),
        market(),
    )
    assert_rejection(
        InvalidInputError,
        partial(numerical_greeks, engine),
        option,
        ctx,
        ["delta"],
        spot_shift=0,
    )
    for payoff_type in ("cash", "asset"):
        for kind in ("up_and_in", "up_and_out"):
            contract = touch(payoff_type, barrier_type=kind, touch_state="untouched")
            expiry = engine.price_with_greeks(
                contract,
                market(130, END),
                greeks="all",
            )
            assert_terminal_greeks(
                expiry,
                int(payoff_type == "asset" and kind == "up_and_in"),
            )
    equality = engine.price_with_greeks(touch(), market(120.13), greeks="all")
    assert equality.delta is None
    assert equality.gamma is None
    paid = touch(settlement_timing="at_hit", touch_state="touched")
    assert_rejection(
        UnsupportedOperationError,
        implied_volatility,
        engine,
        paid,
        ctx,
        0,
        lower_bound=0.0,
        upper_bound=4.0,
    )
    assert engine.price(option, ctx) == result.price
    assert option.touch_state == "untouched"
    assert ctx.spot_price == 100
    with ThreadPoolExecutor(4) as pool:
        assert (
            list(
                pool.map(
                    lambda _: engine.price(option, ctx),
                    range(16),
                )
            )
            == [result.price] * 16
        )


def test_settings_protocols_defaults_and_errors():
    engine = FiniteDifferenceBinaryBarrierEngine()
    assert (
        (
            engine.asset_step_count,
            engine.time_step_count,
            engine.scheme,
            engine.asset_upper_boundary,
        )
    ) == ((800, 400, "rannacher", None))
    for name in ("asset_step_count", "time_step_count"):
        for value in (True, 2.5, 4.0):
            with pytest.raises(TypeError):
                FiniteDifferenceBinaryBarrierEngine(**{name: value})
        with pytest.raises(OverflowError):
            FiniteDifferenceBinaryBarrierEngine(**{name: 2**40})
    with pytest.raises(TypeError):
        FiniteDifferenceBinaryBarrierEngine(asset_upper_boundary=True)
    with pytest.raises(TypeError):
        FiniteDifferenceBinaryBarrierEngine(unexpected=1)
    assert_rejection(ValueError, FiniteDifferenceBinaryBarrierEngine, scheme="unknown")
    for fields in (
        {"asset_step_count": 2},
        {"time_step_count": 0},
        {"asset_upper_boundary": math.nan},
    ):
        assert_rejection(
            InvalidInputError, FiniteDifferenceBinaryBarrierEngine, **fields
        )
    for fields in (
        {"asset_upper_boundary": 120},
        {"scheme": "explicit_euler", "time_step_count": 1},
    ):
        assert_rejection(
            InvalidInputError,
            FiniteDifferenceBinaryBarrierEngine(**fields).price,
            touch(observation_schedule=[END]),
            market(),
        )
    with pytest.raises(InvalidInputError):
        touch(observation_schedule=[datetime(2025, 1, 4)])
    with pytest.raises(TypeError):
        engine.price(object(), market())
    with pytest.raises(TypeError):
        numerical_greeks(
            engine,
            touch(),
            market(),
            ["delta"],
            spot_shift=True,
        )
    with pytest.raises(TypeError):
        implied_volatility(
            engine,
            touch(),
            market(),
            True,
            lower_bound=0.0,
            upper_bound=4.0,
        )
    with pytest.raises(AttributeError):
        engine.time_step_count = 1


def test_existing_independent_quantlib_price_scenarios(subtests, quantlib_settings):

    reference = importlib.import_module("quantlib_reference.binary")
    engine = FiniteDifferenceBinaryBarrierEngine(
        asset_step_count=3200, time_step_count=800
    )
    for identifier, inputs in reference.scenarios():
        with subtests.test(identifier=identifier):
            kind, asset = inputs["BarrierType"], inputs["asset_settlement"]
            fields = {
                "effective_time": datetime.fromisoformat(inputs["effective_time"]),
                "expiry_time": datetime.fromisoformat(inputs["expiry_time"]),
                "barrier_level": inputs["barrier"],
                "touch_state": "untouched",
            }
            if not asset:
                fields["payout"] = inputs["payout"]
            fields["payoff_type"] = "asset" if asset else "cash"
            if inputs["option"] == "none":
                option = ins.TouchOption(
                    **fields, barrier_type=kind, settlement_timing=inputs["settlement"]
                )
            else:
                option = ins.BinaryBarrierOption(
                    **fields,
                    option_type=inputs["option"],
                    strike=inputs["strike"],
                    barrier_type=kind,
                )
            ctx = market(
                inputs["spot"],
                datetime.fromisoformat(inputs["valuation"]),
                rate=inputs["rate"],
                dividend=inputs["dividend"],
                sigma=inputs["volatility"],
            )
            if (
                inputs["spot"],
                inputs["strike"],
                (option.expiry_time - ctx.valuation_time).days,
            ) == (100, 100, 365):
                result = engine.price_with_greeks(option, ctx, greeks="all")
                price = result.price
                for greek in (
                    "delta",
                    "gamma",
                    "speed",
                    "theta",
                    "charm",
                    "color",
                    "vega",
                    "vanna",
                    "zomma",
                    "rho",
                ):
                    assert getattr(result, greek) == pytest.approx(
                        reference.measure(inputs, greek),
                        rel=0,
                        abs=reference.barrier.FD[greek],
                    ), f"{identifier}: {greek}"
            else:
                price = engine.price(option, ctx)
            assert price == pytest.approx(
                reference.measure(inputs, "price"),
                rel=0,
                abs=reference.barrier.FD["price"],
            )
