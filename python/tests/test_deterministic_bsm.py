"""Exact deterministic BSM prices through supported public pricing engines."""

import math
from datetime import datetime, timedelta
from datetime import time as clock_time
from fractions import Fraction

import pytest
from kiyosi import InvalidInputError, pricing
from kiyosi import instruments as ins
from kiyosi.instruments import KnockInObservation
from kiyosi.market import (
    BlackScholesMertonParameters,
    PricingContext,
    RateTermStructure,
    TradingCalendar,
)
from support.terminal import ALL_GREEKS

START, END = datetime(2025, 1, 6), datetime(2025, 1, 10)


def test_deterministic_european_expiry_uses_exact_payoff():
    spot, strike = 1.2e15, 1e15
    option = ins.EuropeanOption(
        option_type="call", strike=strike, effective_time=START, expiry_time=END
    )
    context = PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0.03, dividend_yield=0.02, volatility=0.0
        ),
        spot_price=spot,
        valuation_time=END,
    )
    fd = pricing.FiniteDifferenceVanillaEngine()
    saved = fd.solve(option, context, spot_range=(strike, 1.3e15))
    assert pricing.AnalyticEuropeanEngine().price(option, context) == spot - strike
    assert fd.price(option, context) == spot - strike
    assert saved.price(spot) == spot - strike


def test_deterministic_american_exercise_preserves_quoted_payoff():
    start = datetime(2025, 1, 1)
    fixing = datetime(2026, 1, 1)
    spot, strike, factor = 90.549063, 99, 0.914637
    expected = float(Fraction(spot) - strike * Fraction(factor))
    assert expected > 0

    end = datetime(2027, 1, 1)
    for expiry, times, factors in (
        (fixing, [fixing], [factor]),
        (end, [fixing, end], [factor, 1.0]),
    ):
        curve = RateTermStructure(reference_time=start, times=times, factors=factors)
        model = BlackScholesMertonParameters(
            risk_free_rate=curve, dividend_yield=0, volatility=0
        )
        context = PricingContext(
            model_parameters=model, spot_price=spot, valuation_time=start
        )
        option = ins.AmericanOption(
            option_type="call", strike=strike, effective_time=start, expiry_time=expiry
        )
        engine = pricing.FiniteDifferenceVanillaEngine()
        solution = engine.solve(option, context, spot_range=(90, 91))
        assert engine.price(option, context) == pytest.approx(
            expected, rel=1e-12, abs=0
        )
        assert solution.price(spot) == pytest.approx(expected, rel=1e-12, abs=0)


def test_structured_knock_out_uses_exact_quoted_forward():
    start = datetime(2025, 1, 1, 12)
    end = datetime(2026, 1, 1)
    factor = 99 / 128
    curve = RateTermStructure(reference_time=start, times=[end], factors=[factor])
    model = BlackScholesMertonParameters(
        risk_free_rate=curve, dividend_yield=0, volatility=0
    )
    calendar = TradingCalendar.all_days()
    note = ins.SnowballOption(
        calendar=calendar,
        maturity_coupon_rate=0,
        initial_spot=99,
        knock_in_level=80,
        upper_strike=99,
        lower_strike=60,
        effective_time=start,
        expiry_time=end,
        knock_in_observation=KnockInObservation.at_expiry(),
        autocall_observations=[ins.SnowballObservation(end, 128, coupon_rate=0.2)],
    )
    downside = note.replace(
        maturity_coupon_rate=0.2,
        knock_in_level=128,
        upper_strike=140,
        autocall_observations=[ins.SnowballObservation(end, 150, coupon_rate=0)],
    )
    phoenix = ins.PhoenixOption(
        calendar=calendar,
        coupon_per_period=0.2,
        initial_spot=99,
        knock_in_level=80,
        upper_strike=99,
        lower_strike=60,
        effective_time=start,
        expiry_time=end,
        knock_in_observation=KnockInObservation.at_expiry(),
        knock_out_observations=[ins.KnockOutObservation(end, 140)],
        coupon_observations=[ins.CouponObservation(end, 128)],
    )
    accumulator = ins.Accumulator(
        calendar=calendar,
        strike=100,
        knock_out_level=128,
        daily_quantity=1,
        acceleration_factor=1,
        effective_time=start,
        expiry_time=end,
        observation_clock_time=clock_time(),
        knock_out_observation_schedule=[end],
    )
    # Daily observations run from January 2 through the following January 1.
    assert len(accumulator.accumulation_schedule) == 365
    term = (end - start).total_seconds() / (365 * 86400)
    for spot, hit in (
        (math.nextafter(99, 0), False),
        (99, True),
        (math.nextafter(99, math.inf), True),
    ):
        context = PricingContext(
            model_parameters=model, spot_price=spot, valuation_time=start
        )
        expected = factor * (1 + 0.2 * term * hit)
        for engine in (
            pricing.QuadratureAutocallableEngine(),
            pricing.FiniteDifferenceAutocallableEngine(),
            pricing.MonteCarloAutocallableEngine(),
        ):
            assert engine.price(note, context) == pytest.approx(expected, abs=1e-12)
            expected_downside = (
                expected if hit else factor * (1 + (spot / factor - 140) / 99)
            )
            assert engine.price(downside, context) == pytest.approx(
                expected_downside, abs=1e-12
            )
            assert engine.price(phoenix, context) == pytest.approx(
                factor * (1 + 0.2 * hit), abs=1e-12
            )
        units = 365 - hit
        expected = units * (spot - 100 * factor)
        for engine in (
            pricing.QuadratureAccumulatorEngine(),
            pricing.FiniteDifferenceAccumulatorEngine(),
            pricing.MonteCarloAccumulatorEngine(),
        ):
            assert engine.price(accumulator, context) == pytest.approx(
                expected, abs=1e-10
            )


def test_structured_knock_out_preserves_a_forward_just_below_the_barrier():
    start = datetime(2025, 1, 1)
    fixing = start + timedelta(days=365)
    end = fixing + timedelta(days=365)
    spot = 97.0445533548508
    context = PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0.03, dividend_yield=0, volatility=0
        ),
        spot_price=spot,
        valuation_time=start,
    )
    terms = {
        "calendar": TradingCalendar.all_days(),
        "effective_time": start,
        "expiry_time": end,
    }
    note = ins.BinarySnowballOption(
        **terms,
        maturity_coupon_rate=0.12,
        autocall_observations=[ins.SnowballObservation(fixing, 100, coupon_rate=0.2)],
    )
    accumulator = ins.Accumulator(
        **terms,
        strike=90,
        knock_out_level=100,
        daily_quantity=1,
        acceleration_factor=1,
        observation_clock_time=clock_time(),
        knock_out_observation_schedule=[fixing],
    )
    discount = math.exp(-0.06)
    for engine, option, expected in (
        (pricing.QuadratureAutocallableEngine(), note, 1.24 * discount),
        (
            pricing.QuadratureAccumulatorEngine(),
            accumulator,
            731 * (spot - 90 * discount),
        ),
    ):
        assert engine.price(option, context) == pytest.approx(expected, rel=1e-12)


def test_accumulator_settlement_preserves_the_quoted_strike_difference():
    start = datetime(2025, 1, 1, 12)
    end = start + timedelta(days=365)
    factor = 0.9993896484375
    curve = RateTermStructure(reference_time=start, times=[end], factors=[factor])
    model = BlackScholesMertonParameters(
        risk_free_rate=curve, dividend_yield=0, volatility=0
    )
    option = ins.Accumulator(
        calendar=TradingCalendar.all_days(),
        strike=100,
        knock_out_level=200,
        daily_quantity=1e14,
        acceleration_factor=1,
        effective_time=start,
        expiry_time=end,
        observation_clock_time=clock_time(),
        knock_out_observation_schedule=[],
    )
    at_strike = 100 * factor
    engine = pricing.QuadratureAccumulatorEngine()
    for spot in (
        math.nextafter(at_strike, 0),
        at_strike,
        math.nextafter(at_strike, math.inf),
    ):
        context = PricingContext(
            model_parameters=model, spot_price=spot, valuation_time=start
        )
        expected = 365 * 1e14 * (spot - at_strike)
        assert engine.price(option, context) == pytest.approx(
            expected, rel=0, abs=1e-10
        )


def test_scheduled_touch_preserves_the_exact_final_curve_quote():
    start = datetime(2025, 1, 1)
    dates = [start + timedelta(days=days) for days in (30, 61, 365)]
    curve = RateTermStructure(
        reference_time=start, times=dates, factors=[1.01, 1.05, 1.0]
    )
    model = BlackScholesMertonParameters(
        risk_free_rate=curve, dividend_yield=0, volatility=0
    )
    option = ins.TouchOption(
        payoff_type="cash",
        effective_time=start,
        expiry_time=dates[-1],
        barrier_level=100,
        barrier_type="up_and_in",
        payout=7,
        settlement_timing="at_hit",
        observation_schedule=dates,
    )
    engine = pricing.FiniteDifferenceBinaryBarrierEngine()
    for spot, expected in [(math.nextafter(100, 0), 0), (100, 7)]:
        context = PricingContext(
            model_parameters=model, spot_price=spot, valuation_time=start
        )
        assert engine.price(option, context) == pytest.approx(
            expected, rel=0, abs=1e-12
        )


@pytest.mark.parametrize(
    ("risk_base", "dividend_base", "risk_factor", "dividend_factor"),
    [
        (None, None, 1 - 33 / 2**20, None),
        (None, None, 1 - 33 / 2**20, 1 - 1 / 2**20),
        (1 - 9 / 2**15, 1 - 4 / 2**15, 1 - 11 / 2**15, 1 - 10 / 2**15),
    ],
)
def test_accumulator_uses_base_quantity_at_an_exact_future_strike(
    risk_base, dividend_base, risk_factor, dividend_factor
):
    start = datetime(2025, 1, 1, 12)
    fixing, expiry = datetime(2025, 1, 2), datetime(2025, 1, 3)

    def curve(base, fixing_factor, expiry_factor):
        if base is None:
            return RateTermStructure(
                reference_time=start,
                times=[fixing, expiry],
                factors=[fixing_factor, expiry_factor],
            )
        return RateTermStructure(
            reference_time=start - timedelta(days=1),
            times=[start, fixing, expiry],
            factors=[base, fixing_factor, expiry_factor],
        )

    expiry_factor = risk_factor * (1 - 1 / 4096)
    dividend = (
        0
        if dividend_factor is None
        else curve(dividend_base, dividend_factor, dividend_factor)
    )
    model = BlackScholesMertonParameters(
        risk_free_rate=curve(risk_base, risk_factor, expiry_factor),
        dividend_yield=dividend,
        volatility=0,
    )
    risk_base, dividend_base, dividend_factor = (
        risk_base or 1,
        dividend_base or 1,
        dividend_factor or 1,
    )
    strike = 100 * dividend_factor * risk_base
    option = ins.Accumulator(
        strike=strike,
        knock_out_level=120,
        daily_quantity=1,
        acceleration_factor=2,
        effective_time=start,
        expiry_time=expiry,
        observation_clock_time=clock_time(),
        knock_out_observation_schedule=[],
    )
    engine = pricing.FiniteDifferenceAccumulatorEngine()
    boundary = 100 * risk_factor * dividend_base
    for spot, quantity in [
        (math.nextafter(boundary, 0), 3),
        (boundary, 2),
        (math.nextafter(boundary, math.inf), 2),
    ]:
        context = PricingContext(
            model_parameters=model, spot_price=spot, valuation_time=start
        )
        expected = quantity * (
            spot * dividend_factor / dividend_base - strike * expiry_factor / risk_base
        )
        assert engine.price(option, context) == pytest.approx(
            expected, rel=0, abs=1e-12
        )


def test_equal_carry_preserves_a_spot_just_above_the_strike():
    expiry = START + timedelta(days=25 * 365)
    spot = math.nextafter(100.0, math.inf)
    context = PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0.1, dividend_yield=0.1, volatility=0
        ),
        spot_price=spot,
        valuation_time=START,
    )
    digital = ins.CashOrNothingOption(
        payout=10,
        option_type="call",
        strike=100,
        effective_time=START,
        expiry_time=expiry,
    )
    vanilla = ins.EuropeanOption(
        option_type="call", strike=100, effective_time=START, expiry_time=expiry
    )
    discount = math.exp(-2.5)
    assert pricing.AnalyticDigitalEngine().price(digital, context) == pytest.approx(
        10 * discount, rel=0, abs=1e-12
    )
    assert pricing.AnalyticEuropeanEngine().price(vanilla, context) == pytest.approx(
        (spot - 100) * discount, rel=1e-13, abs=0
    )


def test_deterministic_american_exercise_kink_has_no_spot_greeks():
    expiry = START + timedelta(days=365)
    option = ins.AmericanOption(
        option_type="put", strike=100, effective_time=START, expiry_time=expiry
    )
    context = PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0.05, dividend_yield=0, volatility=0
        ),
        spot_price=100,
        valuation_time=START,
    )
    request = ("delta", "gamma")
    for engine in (
        pricing.BjerksundStenslandVanillaEngine(),
        pricing.CoxRossRubinsteinVanillaEngine(),
        pricing.QuadratureVanillaEngine(),
        pricing.FiniteDifferenceVanillaEngine(),
        pricing.MonteCarloVanillaEngine(),
    ):
        result = engine.price_with_greeks(option, context, request)
        assert result.price == 0
        assert result.status("delta") == result.status("gamma") == "undefined"
    saved = pricing.FiniteDifferenceVanillaEngine().solve(
        option, context, spot_range=(90, 110)
    )
    result = saved.price_with_greeks(100, request)
    assert result.price == 0
    assert result.status("delta") == result.status("gamma") == "undefined"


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


@pytest.mark.parametrize(
    "curve_field,factor", (("risk_free_rate", 0.5), ("dividend_yield", 2.0))
)
def test_deterministic_barrier_greeks_follow_fixings_and_in_life_curve_knots(
    curve_field, factor
):
    knot = START + timedelta(days=2)
    curve = RateTermStructure(
        reference_time=START, times=[knot, END], factors=[factor, 1.0]
    )
    parameters = {"risk_free_rate": 0, "dividend_yield": 0, "volatility": 0}
    parameters[curve_field] = curve
    model = BlackScholesMertonParameters(**parameters)
    context = PricingContext(
        model_parameters=model, spot_price=100, valuation_time=START
    )
    continuous = ins.TouchOption(
        effective_time=START,
        expiry_time=END,
        barrier_level=200,
        barrier_type="up_and_in",
        payoff_type="cash",
        payout=10,
    )
    scheduled = continuous.replace(observation_schedule=[END])
    fixing_at_knot = continuous.replace(observation_schedule=[knot, END])
    early_expiry = continuous.replace(expiry_time=START + timedelta(days=1))
    engine = pricing.FiniteDifferenceBinaryBarrierEngine()
    for option in (continuous, fixing_at_knot):
        assert engine.price_with_greeks(option, context, "delta").delta is None
    for option in (scheduled, early_expiry):
        result = engine.price_with_greeks(option, context, "delta")
        assert result.price == 0
        assert result.delta == pytest.approx(0, rel=0, abs=1e-12)
    double = ins.DoubleTouchOption(
        effective_time=START,
        expiry_time=END,
        lower_barrier=50,
        upper_barrier=200,
        barrier_type="knock_in",
        payout=10,
    )
    assert (
        pricing.FiniteDifferenceDoubleTouchEngine()
        .price_with_greeks(double, context, "delta")
        .delta
        is None
    )


def test_deterministic_touch_stops_at_covered_hit_before_expiry():
    end = START + timedelta(days=365)
    risk = RateTermStructure(
        reference_time=START,
        times=[START + timedelta(days=2, seconds=i) for i in range(1024)],
        factors=[1.0] * 1024,
    )
    dividend = RateTermStructure.flat(
        -0.2, reference_time=START, max_time=START + timedelta(days=1)
    )
    context = PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=risk, dividend_yield=dividend, volatility=0
        ),
        spot_price=100,
        valuation_time=START,
    )
    option = ins.TouchOption(
        effective_time=START,
        expiry_time=end,
        barrier_level=100.0001,
        barrier_type="up_and_in",
        payoff_type="cash",
        payout=7,
        settlement_timing="at_hit",
    )
    engine = pricing.AnalyticBinaryBarrierEngine()
    assert engine.price(option, context) == 7
    with pytest.raises(InvalidInputError):
        engine.price(option.replace(barrier_level=101), context)


@pytest.mark.parametrize("sign", (-1, 1))
@pytest.mark.parametrize("dense", (False, True))
def test_deterministic_touch_discounts_across_distinct_curve_knots(sign, dense):
    def risk(day):
        return (
            -sign
            * (
                0.1 * min(day, 90)
                + 0.03 * min(max(day - 90, 0), 180)
                + 0.15 * max(day - 270, 0)
            )
            / 365
        )

    def dividend(day):
        return -sign * (0.02 * min(day, 180) + 0.05 * max(day - 180, 0)) / 365

    def curve(days, log_factor):
        return RateTermStructure(
            reference_time=START,
            times=[START + timedelta(days=day) for day in days],
            factors=[math.exp(log_factor(day)) for day in days],
        )

    end = START + timedelta(days=365)
    context = PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=curve(range(1, 366) if dense else [90, 270, 365], risk),
            dividend_yield=curve(range(1, 366) if dense else [180, 365], dividend),
            volatility=0,
        ),
        spot_price=100,
        valuation_time=START,
    )
    option = ins.TouchOption(
        effective_time=START,
        expiry_time=end,
        barrier_level=100 * math.exp(sign * 0.025),
        barrier_type="up_and_in" if sign > 0 else "down_and_in",
        payoff_type="cash",
        payout=7,
        settlement_timing="at_hit",
        calendar=TradingCalendar.all_days(),
    )
    hit_time = 270 / 365 + (0.025 - (0.08 * 90 + 0.01 * 90 - 0.02 * 90) / 365) / 0.1
    expected = 7 * math.exp(risk(270) - sign * 0.15 * (hit_time - 270 / 365))
    engine = pricing.FiniteDifferenceBinaryBarrierEngine()
    assert engine.price(option, context) == pytest.approx(expected, abs=1e-10, rel=0)
    scheduled = option.replace(observation_schedule=[START + timedelta(days=300)])
    assert engine.price(scheduled, context) == pytest.approx(
        7 * math.exp(risk(300)), abs=1e-10, rel=0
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


def test_piecewise_rate_paths_detect_hits_before_reversing():
    from kiyosi.market import RateTermStructure

    middle, end = START + timedelta(days=180), START + timedelta(days=365)
    curve = RateTermStructure(
        reference_time=START,
        times=[middle, end],
        factors=[math.exp(-0.2 * 180 / 365), math.exp(0.2 * 5 / 365)],
    )
    context = PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=curve, dividend_yield=0, volatility=0
        ),
        spot_price=100,
        valuation_time=START,
    )
    continuous = ins.TouchOption(
        payoff_type="cash",
        effective_time=START,
        expiry_time=end,
        barrier_level=105,
        barrier_type="up_and_in",
        payout=7,
        settlement_timing="at_hit",
    )
    engine = pricing.FiniteDifferenceBinaryBarrierEngine()
    assert engine.price(continuous, context) == pytest.approx(
        7 / 1.05, rel=0, abs=1e-10
    )
    scheduled = continuous.replace(
        observation_schedule=[end],
        touch_state=continuous.touch_state,
    )
    assert engine.price(scheduled, context) == 0


def test_american_exercise_and_seasoned_asian_averages_are_exact(subtests):
    end = START + timedelta(days=365)
    context = PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0.1, dividend_yield=0.09, volatility=0
        ),
        spot_price=100,
        valuation_time=START,
    )
    american = ins.AmericanOption(
        option_type="call", strike=90.5, effective_time=START, expiry_time=end
    )
    exercise = math.log(0.1 * 90.5 / (0.09 * 100)) / 0.01
    expected = 100 * math.exp(-0.09 * exercise) - 90.5 * math.exp(-0.1 * exercise)
    for name in (
        "BjerksundStenslandVanillaEngine",
        "CoxRossRubinsteinVanillaEngine",
        "QuadratureVanillaEngine",
        "FiniteDifferenceVanillaEngine",
        "MonteCarloVanillaEngine",
    ):
        with subtests.test(engine=name):
            assert getattr(pricing, name)().price(american, context) == pytest.approx(
                expected, rel=0, abs=1e-10
            )
    context = context.replace(
        valuation_time=START + timedelta(days=180),
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0.08, dividend_yield=0.02, volatility=0
        ),
    )
    remaining = 185 / 365
    arithmetic = 80 * 180 / 365 + 100 * math.expm1(0.06 * remaining) / 0.06
    geometric = math.exp(
        math.log(80) * 180 / 365 + remaining * (math.log(100) + 0.06 * remaining / 2)
    )
    for cls, analytic, average in (
        (
            ins.ArithmeticAveragePriceOption,
            "TurnbullWakemanArithmeticAveragePriceEngine",
            arithmetic,
        ),
        (
            ins.GeometricAveragePriceOption,
            "AnalyticGeometricAveragePriceEngine",
            geometric,
        ),
    ):
        option = cls(
            option_type="call",
            strike=85,
            effective_time=START,
            averaging_start_time=START,
            expiry_time=end,
            realized_average=80,
        )
        for name in (analytic, "MonteCarloAsianEngine"):
            with subtests.test(engine=name, contract=cls.__name__):
                assert getattr(pricing, name)().price(option, context) == pytest.approx(
                    (average - 85) * math.exp(-0.08 * remaining), rel=0, abs=1e-10
                )


def test_forward_start_averages_and_sobol_uncertainty_use_the_deterministic_path(
    subtests,
):
    middle, end = START + timedelta(days=180), START + timedelta(days=365)
    context = PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0.08, dividend_yield=0.02, volatility=0
        ),
        spot_price=100,
        valuation_time=START,
    )
    future, lead = 185 / 365, 180 / 365
    arithmetic = (
        100 * math.exp(0.06 * lead) * math.expm1(0.06 * future) / (0.06 * future)
    )
    geometric = 100 * math.exp(0.06 * (lead + future / 2))
    for cls, analytic, average in (
        (
            ins.ArithmeticAveragePriceOption,
            "TurnbullWakemanArithmeticAveragePriceEngine",
            arithmetic,
        ),
        (
            ins.GeometricAveragePriceOption,
            "AnalyticGeometricAveragePriceEngine",
            geometric,
        ),
    ):
        option = cls(
            option_type="call",
            strike=90,
            effective_time=START,
            averaging_start_time=middle,
            expiry_time=end,
        )
        expected = (average - 90) * math.exp(-0.08)
        for name in (analytic, "MonteCarloAsianEngine"):
            with subtests.test(engine=name, contract=cls.__name__):
                assert getattr(pricing, name)().price(option, context) == pytest.approx(
                    expected, rel=0, abs=1e-10
                )
        estimate = pricing.MonteCarloAsianEngine(
            path_count=1, sampling="sobol", antithetic=True
        ).price_with_statistics(option, context)
        assert estimate.price == pytest.approx(expected, rel=0, abs=1e-10)
        assert estimate.standard_error is None
        assert estimate.confidence_interval is None


def test_future_structured_events_discount_coupons_and_settle_accumulated_units(
    subtests,
):
    middle, end = START + timedelta(days=180), START + timedelta(days=365)
    calendar = TradingCalendar.all_days()
    context = PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0.1, dividend_yield=0, volatility=0
        ),
        spot_price=100,
        valuation_time=START,
    )
    note = ins.BinarySnowballOption(
        effective_time=START,
        expiry_time=end,
        maturity_coupon_rate=0.1,
        autocall_observations=ins.SnowballObservation.from_columns(
            [middle, end], [105, 105], knock_out_coupon_rates=[0.1, 0.1]
        ),
        calendar=calendar,
    )
    for family in ("Quadrature", "FiniteDifference", "MonteCarlo"):
        with subtests.test(product="snowball", engine=family):
            assert getattr(pricing, family + "AutocallableEngine")().price(
                note, context
            ) == pytest.approx(
                (1 + 0.1 * 180 / 365) * math.exp(-0.1 * 180 / 365), rel=0, abs=1e-10
            )
    accumulator = ins.Accumulator(
        observation_clock_time=clock_time(),
        effective_time=START,
        expiry_time=end,
        strike=90,
        knock_out_level=105,
        daily_quantity=1,
        acceleration_factor=2,
        knock_out_observation_schedule=[middle],
        calendar=calendar,
    )
    expected = 180 * (100 * math.exp(0.1 * 180 / 365) - 90) * math.exp(-0.1 * 180 / 365)
    for family in ("Quadrature", "FiniteDifference", "MonteCarlo"):
        with subtests.test(product="accumulator", engine=family):
            assert getattr(pricing, family + "AccumulatorEngine")().price(
                accumulator, context
            ) == pytest.approx(expected, rel=0, abs=1e-8)

    clock_offset = timedelta(hours=12)
    knots = [START + timedelta(days=30) + clock_offset, middle + clock_offset, end]
    curve = RateTermStructure(
        reference_time=START,
        times=knots,
        factors=[
            math.exp(-0.1 * ((date - START) / timedelta(days=365))) for date in knots
        ],
    )
    curved = context.replace(
        model_parameters=context.model_parameters.replace(risk_free_rate=curve)
    )
    assert pricing.FiniteDifferenceAccumulatorEngine().price(
        accumulator, curved
    ) == pytest.approx(expected, rel=0, abs=1e-8)
    assert pricing.FiniteDifferenceAutocallableEngine().price(
        note, curved
    ) == pytest.approx(
        (1 + 0.1 * 180 / 365) * math.exp(-0.1 * 180 / 365), rel=0, abs=1e-12
    )


@pytest.mark.parametrize("family", ("Quadrature", "FiniteDifference", "MonteCarlo"))
def test_expiry_only_knock_in_ignores_earlier_recovered_breaches(family):
    end = START + timedelta(days=365)
    context = PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0.6, dividend_yield=0, volatility=0
        ),
        spot_price=70,
        valuation_time=START,
    )
    note = ins.SnowballOption(
        effective_time=START,
        expiry_time=end,
        maturity_coupon_rate=0.1,
        initial_spot=100,
        knock_in_level=80,
        upper_strike=100,
        lower_strike=0,
        knock_in_observation=KnockInObservation.at_expiry(),
        autocall_observations=ins.SnowballObservation.from_columns(
            [START + timedelta(days=30), end],
            [300, 300],
            knock_out_coupon_rates=[0] * 2,
        ),
        calendar=TradingCalendar.all_days(),
    )
    assert getattr(pricing, family + "AutocallableEngine")().price(
        note, context
    ) == pytest.approx(1.1 * math.exp(-0.6), rel=0, abs=1e-10)


def test_deterministic_boundaries_and_zero_implied_volatility_are_explicit(subtests):
    context = PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0, dividend_yield=0, volatility=0
        ),
        spot_price=100,
        valuation_time=START,
    )
    option = ins.EuropeanOption(
        option_type="call", strike=100, effective_time=START, expiry_time=END
    )
    for name in (
        "AnalyticEuropeanEngine",
        "CoxRossRubinsteinVanillaEngine",
        "FiniteDifferenceVanillaEngine",
    ):
        engine = getattr(pricing, name)()
        with subtests.test(engine=name):
            result = engine.price_with_greeks(option, context, "all")
            assert result.status("delta") == "undefined"
            assert result.status("vega") == "undefined"
            assert (
                pricing.implied_volatility(
                    engine,
                    option,
                    context,
                    0,
                    lower_bound=0.0,
                    upper_bound=4.0,
                )
                == 0
            )
            digital = ins.CashOrNothingOption(
                option_type="call",
                strike=100,
                payout=10,
                effective_time=START,
                expiry_time=END,
            )
            assert pricing.AnalyticDigitalEngine().price(digital, context) == 0
    regular = option.replace(strike=90)
    result = pricing.AnalyticEuropeanEngine().price_with_greeks(regular, context, "all")
    assert result.delta == pytest.approx(1, rel=0, abs=1e-10)
    assert result.gamma == pytest.approx(0, rel=0, abs=1e-10)
    assert result.vega is None
    assert result.status("vega") == "undefined"
    for bad in (-0.1, math.nan, math.inf):
        with pytest.raises(InvalidInputError):
            context.model_parameters.replace(volatility=bad)


def test_quoted_fixings_use_exact_payoff_boundaries():
    start = datetime(2025, 1, 2)
    expiry = start + timedelta(days=365)

    def curve(end, factor):
        return RateTermStructure(reference_time=start, times=[end], factors=[factor])

    def context(spot, risk, dividend=0):
        return PricingContext(
            model_parameters=BlackScholesMertonParameters(
                risk_free_rate=risk, dividend_yield=dividend, volatility=0
            ),
            spot_price=spot,
            valuation_time=start,
        )

    digital = ins.CashOrNothingOption(
        option_type="call",
        strike=119.125,
        payout=10,
        effective_time=start,
        expiry_time=expiry,
    )
    for spot, expected in ((118.75, 0), (math.nextafter(118.75, math.inf), 9.27734375)):
        market = context(spot, curve(expiry, 0.927734375), curve(expiry, 0.9306640625))
        assert pricing.AnalyticDigitalEngine().price(digital, market) == pytest.approx(
            expected
        )

    touch = ins.TouchOption(
        payoff_type="cash",
        payout=10,
        barrier_level=128,
        barrier_type="up_and_in",
        effective_time=start,
        expiry_time=expiry,
        observation_schedule=[expiry],
    )
    for spot, expected in ((math.nextafter(80, 0), 0), (80, 6.25)):
        market = context(spot, curve(expiry, 0.625))
        assert pricing.AnalyticBinaryBarrierEngine().price(
            touch, market
        ) == pytest.approx(expected)

    expiry = start + timedelta(days=1)
    accrual = ins.RangeAccrualOption(
        notional=365,
        annual_coupon_rate=1,
        lower_bound=127,
        upper_bound=128,
        effective_time=start,
        expiry_time=expiry,
        observation_clock_time=clock_time(),
    )
    for spot, expected in ((120, 0.9375), (math.nextafter(120, math.inf), 0)):
        market = context(spot, curve(expiry, 0.9375))
        assert pricing.AnalyticRangeAccrualEngine().price(
            accrual, market
        ) == pytest.approx(expected)


@pytest.mark.parametrize(
    ("knock_out_level", "purchases"),
    [(110, 365), (200, 366)],
    ids=["knock-out", "expiry"],
)
def test_accumulator_discounts_large_settlement_before_rounding(
    knock_out_level, purchases
):
    start, end = datetime(2025, 1, 1), datetime(2026, 1, 1)
    model = BlackScholesMertonParameters(
        risk_free_rate=750, dividend_yield=750, volatility=0
    )
    context = PricingContext(
        model_parameters=model, spot_price=110, valuation_time=start
    )
    option = ins.Accumulator(
        strike=100,
        knock_out_level=knock_out_level,
        daily_quantity=1e300,
        acceleration_factor=2,
        effective_time=start,
        expiry_time=end,
        observation_clock_time=clock_time(),
        knock_out_observation_schedule=[end],
        calendar=TradingCalendar.all_days(),
    )
    expected = math.exp(math.log(purchases) + math.log(1e301) - 750)
    for engine in (
        pricing.FiniteDifferenceAccumulatorEngine(),
        pricing.QuadratureAccumulatorEngine(),
        pricing.MonteCarloAccumulatorEngine(),
    ):
        assert engine.price(option, context) == pytest.approx(
            expected, rel=1e-12, abs=0
        )
