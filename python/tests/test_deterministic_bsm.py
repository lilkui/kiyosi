"""Exact deterministic BSM prices through supported public pricing engines."""

import math
from datetime import datetime, timedelta
from datetime import time as clock_time

import pytest
from kiyosi import instruments as ins
from kiyosi import pricing
from kiyosi.instruments import KnockInObservation
from kiyosi.market import (
    BlackScholesMertonParameters,
    PricingContext,
    TradingCalendar,
)
from support.terminal import ALL_GREEKS

START, END = datetime(2025, 1, 6), datetime(2025, 1, 10)


def cases():
    life = {"effective_time": START, "expiry_time": END}
    vanilla = dict(life, option_type="call", strike=90)
    lambda prefix, families: tuple(prefix + family + "Engine" for family in families)
    yield (
        ins.EuropeanOption(**vanilla),
        (
            "AnalyticEuropeanEngine",
            "CoxRossRubinsteinVanillaEngine",
            "QuadratureVanillaEngine",
            "FiniteDifferenceVanillaEngine",
            "MonteCarloVanillaEngine",
        ),
        10,
    )
    yield (
        ins.AmericanOption(**vanilla),
        (
            "BjerksundStenslandVanillaEngine",
            "CoxRossRubinsteinVanillaEngine",
            "QuadratureVanillaEngine",
            "FiniteDifferenceVanillaEngine",
            "MonteCarloVanillaEngine",
        ),
        10,
    )
    for cls, expected, fields in (
        (ins.CashOrNothingOption, 10, {"payout": 10}),
        (ins.AssetOrNothingOption, 100, {}),
    ):
        yield (
            cls(**vanilla, **fields),
            (
                "AnalyticDigitalEngine",
                "CoxRossRubinsteinDigitalEngine",
                "QuadratureDigitalEngine",
                "FiniteDifferenceDigitalEngine",
                "MonteCarloDigitalEngine",
            ),
            expected,
        )
    for cls, analytic in (
        (ins.GeometricAveragePriceOption, "AnalyticGeometricAveragePriceEngine"),
        (
            ins.ArithmeticAveragePriceOption,
            "TurnbullWakemanArithmeticAveragePriceEngine",
        ),
    ):
        yield (
            cls(**vanilla, averaging_start_time=START),
            (analytic, "MonteCarloAsianEngine"),
            10,
        )
    yield (
        ins.BarrierOption(**vanilla, barrier_level=80, barrier_type="down_and_out"),
        (
            "AnalyticBarrierEngine",
            "CoxRossRubinsteinBarrierEngine",
            "QuadratureBarrierEngine",
            "FiniteDifferenceBarrierEngine",
            "MonteCarloBarrierEngine",
        ),
        10,
    )
    yield (
        ins.DoubleBarrierOption(
            **vanilla, lower_barrier=80, upper_barrier=120, barrier_type="knock_out"
        ),
        (
            "AnalyticDoubleBarrierEngine",
            "FiniteDifferenceDoubleBarrierEngine",
            "MonteCarloBarrierEngine",
        ),
        10,
    )
    for payout, expected in ((None, 100), (10, 10)):
        yield (
            ins.BinaryBarrierOption(
                payoff_type="cash" if payout is not None else "asset",
                **vanilla,
                barrier_level=80,
                barrier_type="down_and_out",
                payout=payout,
            ),
            ("AnalyticBinaryBarrierEngine", "FiniteDifferenceBinaryBarrierEngine"),
            expected,
        )
        yield (
            ins.TouchOption(
                payoff_type="cash" if payout is not None else "asset",
                **life,
                barrier_level=80,
                barrier_type="down_and_out",
                payout=payout,
            ),
            ("AnalyticBinaryBarrierEngine", "FiniteDifferenceBinaryBarrierEngine"),
            expected,
        )
    yield (
        ins.DoubleTouchOption(
            **life,
            lower_barrier=80,
            upper_barrier=120,
            barrier_type="knock_out",
            payout=10,
        ),
        ("AnalyticDoubleTouchEngine", "FiniteDifferenceDoubleTouchEngine"),
        10,
    )
    obs = ins.SnowballObservation.from_columns([END], [120], knock_out_coupon_rates=[0])
    note = dict(life, autocall_observations=obs)
    downside = {
        "initial_spot": 100,
        "knock_in_level": 80,
        "upper_strike": 100,
        "lower_strike": 0,
    }
    for contract in (
        ins.SnowballOption(
            calendar=TradingCalendar.weekdays(),
            knock_in_observation=KnockInObservation.every_trading_day(clock_time()),
            **note,
            **downside,
            maturity_coupon_rate=0.1,
        ),
        ins.PhoenixOption(
            calendar=TradingCalendar.weekdays(),
            knock_in_observation=KnockInObservation.every_trading_day(clock_time()),
            **dict(
                {
                    key: value
                    for key, value in note.items()
                    if key != "autocall_observations"
                },
                knock_out_observations=[
                    ins.KnockOutObservation(at, level)
                    for at, level in zip([END], [120], strict=True)
                ],
                coupon_observations=[
                    ins.CouponObservation(at, level)
                    for at, level in zip([END], [0], strict=True)
                ],
            ),
            **downside,
            coupon_per_period=0.1,
        ),
        ins.BinarySnowballOption(
            calendar=TradingCalendar.weekdays(),
            **note,
            maturity_coupon_rate=0.1,
        ),
        ins.TernarySnowballOption(
            calendar=TradingCalendar.weekdays(),
            knock_in_observation=KnockInObservation.every_trading_day(clock_time()),
            **note,
            knock_in_level=80,
            maturity_coupon_rate=0.1,
            minimum_coupon_rate=0,
        ),
    ):
        yield (
            contract,
            (
                "QuadratureAutocallableEngine",
                "FiniteDifferenceAutocallableEngine",
                "MonteCarloAutocallableEngine",
            ),
            1.1 if isinstance(contract, ins.PhoenixOption) else 1 + 0.1 * 4 / 365,
        )
    yield (
        ins.Accumulator(
            observation_clock_time=clock_time(),
            **life,
            strike=90,
            knock_out_level=120,
            daily_quantity=1,
            acceleration_factor=2,
        ),
        (
            "QuadratureAccumulatorEngine",
            "FiniteDifferenceAccumulatorEngine",
            "MonteCarloAccumulatorEngine",
        ),
        50,
    )
    yield (
        ins.RangeAccrualOption(
            observation_clock_time=clock_time(),
            **life,
            notional=1000,
            annual_coupon_rate=0.1,
            lower_bound=100,
            upper_bound=110,
            calendar=TradingCalendar.all_days(),
        ),
        ("AnalyticRangeAccrualEngine",),
        100 * 4 / 365,
    )


def scenarios():
    for option, engines, expected in cases():
        yield option, engines, expected
        if isinstance(
            option,
            (
                ins.EuropeanOption,
                ins.AmericanOption,
                ins.GeometricAveragePriceOption,
                ins.ArithmeticAveragePriceOption,
                ins.CashOrNothingOption,
                ins.AssetOrNothingOption,
                ins.BarrierOption,
                ins.DoubleBarrierOption,
                ins.BinaryBarrierOption,
            ),
        ):
            yield option.replace(option_type="put", strike=110), engines, expected


def test_zero_volatility_prices_and_statistics_agree_across_supported_engines(subtests):
    context = PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0, dividend_yield=0, volatility=0
        ),
        spot_price=100,
        valuation_time=START,
    )
    for option, engines, expected in scenarios():
        for name in engines:
            with subtests.test(contract=type(option).__name__, engine=name):
                engine = getattr(pricing, name)(
                    **(
                        {"path_count": 16, "seed": 42, "max_active_workers": 1}
                        if name.startswith("MonteCarlo")
                        else {}
                    )
                )
                assert engine.price(option, context) == pytest.approx(
                    expected, rel=0, abs=1e-10
                )
                result = engine.price_with_greeks(option, context, "all")
                assert result.price == pytest.approx(expected, rel=0, abs=1e-10)
                if isinstance(option, ins.RangeAccrualOption):
                    assert result.status("delta") == "undefined"
                else:
                    expected_delta = (
                        1
                        if isinstance(option, ins.AssetOrNothingOption)
                        else 5
                        if isinstance(option, ins.Accumulator)
                        else (1 if option.payout is None else 0)
                        if isinstance(
                            option,
                            (
                                ins.BinaryBarrierOption,
                                ins.TouchOption,
                                ins.CashOrNothingOption,
                            ),
                        )
                        else 0
                        if isinstance(
                            option,
                            (
                                ins.DoubleTouchOption,
                                ins.SnowballOption,
                                ins.PhoenixOption,
                                ins.BinarySnowballOption,
                                ins.TernarySnowballOption,
                            ),
                        )
                        else -1
                        if option.option_type == "put"
                        else 1
                    )
                    assert result.delta is not None
                    assert result.delta == pytest.approx(
                        expected_delta, rel=0, abs=1e-9
                    )
                assert set(result.requested) == set(ALL_GREEKS)
                for greek in ALL_GREEKS:
                    value = getattr(result, greek)
                    if value is not None:
                        assert math.isfinite(value)
                if name.startswith("MonteCarlo") and not isinstance(
                    option, ins.AmericanOption
                ):
                    estimate = engine.price_with_statistics(option, context)
                    assert estimate.price == pytest.approx(expected, rel=0, abs=1e-10)
                    assert estimate.standard_error == 0


def test_finite_difference_greek_methods_follow_deterministic_and_expiry_paths(
    subtests,
):
    context = PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0, dividend_yield=0, volatility=0
        ),
        spot_price=100,
        valuation_time=START,
    )
    for option, engines, _ in cases():
        for name in engines:
            if not name.startswith("FiniteDifference"):
                continue
            engine = getattr(pricing, name)()
            with subtests.test(contract=type(option).__name__, engine=name):
                method = engine.greek_method(option, context)
                assert method.name == "numerical"
                assert method.active_controls == (
                    "spot_shift",
                    "volatility_shift",
                    "rate_shift",
                    "time_shift",
                )
                terminal = context.replace(valuation_time=option.expiry_time)
                exact = isinstance(option, (ins.EuropeanOption, ins.AmericanOption))
                terminal_method = engine.greek_method(option, terminal)
                assert terminal_method.name == ("native" if exact else "terminal")
                assert terminal_method.active_controls == (
                    () if exact else ("spot_shift",)
                )


def test_continuous_and_scheduled_hits_use_exact_deterministic_payment_times(subtests):
    end = START + timedelta(days=365)
    life = {"effective_time": START, "expiry_time": end}
    context = PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0.1, dividend_yield=0.02, volatility=0
        ),
        spot_price=100,
        valuation_time=START,
    )
    hit = math.log(1.05) / 0.08
    vanilla = 100 * math.exp(-0.02) - 90 * math.exp(-0.1)
    checks = [
        (
            ins.BarrierOption(
                **life,
                option_type="call",
                strike=90,
                barrier_level=105,
                barrier_type="up_and_out",
                rebate=7,
                rebate_timing="at_hit",
            ),
            (
                "AnalyticBarrierEngine",
                "CoxRossRubinsteinBarrierEngine",
                "QuadratureBarrierEngine",
                "FiniteDifferenceBarrierEngine",
                "MonteCarloBarrierEngine",
            ),
            7 * math.exp(-0.1 * hit),
        ),
        (
            ins.BarrierOption(
                **life,
                option_type="call",
                strike=90,
                barrier_level=105,
                barrier_type="up_and_in",
            ),
            (
                "AnalyticBarrierEngine",
                "FiniteDifferenceBarrierEngine",
                "MonteCarloBarrierEngine",
            ),
            vanilla,
        ),
        (
            ins.TouchOption(
                payoff_type="cash",
                **life,
                barrier_level=105,
                barrier_type="up_and_in",
                payout=7,
                settlement_timing="at_hit",
            ),
            ("AnalyticBinaryBarrierEngine", "FiniteDifferenceBinaryBarrierEngine"),
            7 * math.exp(-0.1 * hit),
        ),
        (
            ins.TouchOption(
                payoff_type="asset",
                **life,
                barrier_level=105,
                barrier_type="up_and_in",
                payout=None,
                settlement_timing="at_hit",
            ),
            ("AnalyticBinaryBarrierEngine", "FiniteDifferenceBinaryBarrierEngine"),
            105 * math.exp(-0.1 * hit),
        ),
        (
            ins.DoubleTouchOption(
                **life,
                lower_barrier=80,
                upper_barrier=105,
                barrier_type="knock_in",
                payout=7,
                settlement_timing="at_hit",
            ),
            ("AnalyticDoubleTouchEngine", "FiniteDifferenceDoubleTouchEngine"),
            7 * math.exp(-0.1 * hit),
        ),
        (
            ins.TouchOption(
                payoff_type="cash",
                **life,
                barrier_level=105,
                barrier_type="up_and_in",
                payout=7,
                settlement_timing="at_hit",
                observation_schedule=[end],
            ),
            ("AnalyticBinaryBarrierEngine", "FiniteDifferenceBinaryBarrierEngine"),
            7 * math.exp(-0.1),
        ),
    ]
    for option, engines, expected in checks:
        for name in engines:
            with subtests.test(contract=type(option).__name__, engine=name):
                assert getattr(pricing, name)().price(option, context) == pytest.approx(
                    expected, rel=0, abs=1e-10
                )
