"""Public API contracts shared by Rust and Python callers."""

import math
import operator
from datetime import datetime, timedelta
from datetime import time as clock_time
from decimal import Decimal, FloatOperation, Inexact, Rounded, localcontext
from fractions import Fraction
from numbers import Real

import pytest
from kiyosi import InvalidInputError, UnsupportedOperationError, market, pricing
from kiyosi import instruments as ins
from kiyosi.instruments import KnockInObservation
from kiyosi.pricing import numerical_greeks
from support.assertions import assert_rejection


def test_autocallable_constructors_require_an_explicit_observation_clock(subtests):
    import inspect
    from datetime import time

    start, end = datetime(2025, 1, 2), datetime(2026, 1, 2)
    common = {
        "effective_time": start,
        "expiry_time": end,
        "knock_in_level": 80,
        "calendar": market.TradingCalendar.weekdays(),
    }
    snowball = ins.SnowballObservation(end, 110, coupon_rate=0.1)
    phoenix = ins.KnockOutObservation(end, 110)
    for cls, extra in (
        (
            ins.SnowballOption,
            {
                "maturity_coupon_rate": 0.1,
                "initial_spot": 100,
                "upper_strike": 100,
                "lower_strike": 0,
                "autocall_observations": [snowball],
            },
        ),
        (
            ins.TernarySnowballOption,
            {
                "maturity_coupon_rate": 0.1,
                "minimum_coupon_rate": 0,
                "autocall_observations": [snowball],
            },
        ),
        (
            ins.PhoenixOption,
            {
                "coupon_per_period": 0.1,
                "initial_spot": 100,
                "upper_strike": 100,
                "lower_strike": 0,
                "knock_out_observations": [phoenix],
                "coupon_observations": [ins.CouponObservation(end, 90)],
            },
        ),
    ):
        with subtests.test(contract=cls.__name__):
            assert (
                inspect.signature(cls).parameters["knock_in_observation"].default
                is inspect.Parameter.empty
            )
            with pytest.raises(TypeError):
                cls(**common, **extra)
            observation = KnockInObservation.every_trading_day(time(15))
            daily = cls(**common, **extra, knock_in_observation=observation)
            assert daily.knock_in_observation == observation
            expiry = daily.replace(knock_in_observation=KnockInObservation.at_expiry())
            assert expiry.knock_in_observation.observation_clock_time is None
            assert daily.knock_in_observation.observation_clock_time == time(15)
            with pytest.raises(TypeError):
                daily.replace(knock_in_observation=None)


def test_autocallable_constructors_require_an_explicit_calendar(subtests):
    import inspect

    from test_contract_replacements import contract_inputs

    for cls, fields in contract_inputs():
        if cls not in (
            ins.SnowballOption,
            ins.PhoenixOption,
            ins.BinarySnowballOption,
            ins.TernarySnowballOption,
        ):
            continue
        calendar = fields.pop("calendar")
        with subtests.test(contract=cls.__name__):
            assert (
                inspect.signature(cls).parameters["calendar"].default
                is inspect.Parameter.empty
            )
            with pytest.raises(TypeError):
                cls(**fields)
            for invalid in (None, Ellipsis):
                with pytest.raises(TypeError):
                    cls(**fields, calendar=invalid)
            note = cls(**fields, calendar=calendar)
            assert note.calendar == calendar
            assert "calendar=TradingCalendar.weekdays()" in repr(note)


@pytest.mark.parametrize("column", ["levels", "coupons"])
def test_snowball_columns_stop_at_first_extra_item(column):
    end = datetime(2026, 1, 2)

    def oversized():
        yield 110.0
        yield 110.0
        pytest.fail("read past the first extra observation value")

    levels = oversized() if column == "levels" else [110.0]
    coupons = oversized() if column == "coupons" else [0.1]
    with pytest.raises(InvalidInputError, match="observation sequence lengths differ"):
        ins.SnowballObservation.from_columns(
            [end], levels, knock_out_coupon_rates=coupons
        )


@pytest.mark.parametrize("short_column", ["levels", "coupons"])
def test_snowball_columns_stop_at_first_unmatched_timestamp(short_column):
    end = datetime(2026, 1, 2)

    def times():
        yield end
        yield end + timedelta(days=1)
        pytest.fail("read past the first unmatched timestamp")

    levels = [110.0] if short_column == "levels" else [110.0, 112.0]
    coupons = [0.1] if short_column == "coupons" else [0.1, 0.2]
    with pytest.raises(InvalidInputError, match="observation sequence lengths differ"):
        ins.SnowballObservation.from_columns(
            times(), levels, knock_out_coupon_rates=coupons
        )


def test_observation_terms_control_cashflows():
    start, end = datetime(2025, 1, 2), datetime(2026, 1, 2)
    with pytest.raises(TypeError):
        ins.SnowballObservation(end, 110)
    with pytest.raises(TypeError):
        ins.SnowballObservation.from_columns([end], [110])
    with pytest.raises(TypeError):
        ins.SnowballObservation.from_columns([end], [110], knock_out_coupon_rates=None)
    with pytest.raises(InvalidInputError):
        ins.SnowballObservation.from_columns([end], [110], knock_out_coupon_rates=[])
    with pytest.raises(TypeError):
        ins.SnowballObservation.from_columns(
            [end], [110], knock_out_coupon_rates=[0], coupon_barrier_levels=[0]
        )
    context = market.PricingContext(
        model_parameters=market.BlackScholesMertonParameters(
            risk_free_rate=0,
            dividend_yield=0,
            volatility=0.2,
        ),
        spot_price=110,
        valuation_time=end,
    )
    engine = pricing.QuadratureAutocallableEngine()
    for coupon, expected in ((0, 1), (0.12, 1.12)):
        note = ins.BinarySnowballOption(
            calendar=market.TradingCalendar.weekdays(),
            maturity_coupon_rate=0.12,
            effective_time=start,
            expiry_time=end,
            autocall_observations=[
                ins.SnowballObservation(end, 110, coupon_rate=coupon)
            ],
            barrier_state="no_event",
        )
        assert engine.price(note, context) == pytest.approx(expected, rel=0, abs=1e-12)
    for barrier, expected in ((0, 1.03), (90, 1)):
        note = ins.PhoenixOption(
            calendar=market.TradingCalendar.weekdays(),
            coupon_per_period=0.03,
            initial_spot=100,
            knock_in_level=80,
            upper_strike=100,
            lower_strike=100,
            effective_time=start,
            expiry_time=end,
            knock_in_observation=KnockInObservation.at_expiry(),
            knock_out_observations=[ins.KnockOutObservation(end, 200)],
            coupon_observations=[ins.CouponObservation(end, barrier)],
            barrier_state="no_event",
        )
        assert engine.price(note, context.replace(spot_price=50)) == pytest.approx(
            expected, rel=0, abs=1e-12
        )


@pytest.mark.parametrize("invalid", (math.nan, math.inf, -math.inf))
def test_snowball_coupon_diagnostics_identify_the_supplied_field(subtests, invalid):
    start, end = datetime(2025, 1, 1), datetime(2026, 1, 1)
    common = {
        "calendar": market.TradingCalendar.weekdays(),
        "effective_time": start,
        "expiry_time": end,
        "autocall_observations": ins.SnowballObservation.from_columns(
            [end], [110], knock_out_coupon_rates=[0]
        ),
    }
    for factory, fields, field in (
        (
            ins.BinarySnowballOption,
            {"maturity_coupon_rate": invalid},
            "maturity_coupon_rate",
        ),
        (
            ins.TernarySnowballOption,
            {
                "maturity_coupon_rate": invalid,
                "minimum_coupon_rate": 0,
                "knock_in_level": 80,
                "knock_in_observation": KnockInObservation.every_trading_day(
                    clock_time()
                ),
            },
            "maturity_coupon_rate",
        ),
        (
            ins.TernarySnowballOption,
            {
                "maturity_coupon_rate": 0.1,
                "minimum_coupon_rate": invalid,
                "knock_in_level": 80,
                "knock_in_observation": KnockInObservation.every_trading_day(
                    clock_time()
                ),
            },
            "minimum_coupon_rate",
        ),
    ):
        with subtests.test(contract=factory.__name__, field=field):
            with pytest.raises(InvalidInputError) as error:
                factory(**common, **fields)
            assert field in str(error.value)


def test_numeric_rejections_identify_the_failing_field(subtests):
    defaults = {"risk_free_rate": 0.02, "dividend_yield": 0, "volatility": 0.2}
    for field, invalid in (
        ("risk_free_rate", math.nan),
        ("dividend_yield", math.inf),
        ("volatility", -0.2),
    ):
        with (
            subtests.test(field=field),
            pytest.raises(InvalidInputError) as error,
        ):
            market.BlackScholesMertonParameters(**(defaults | {field: invalid}))
        assert field in str(error.value)
    model = market.BlackScholesMertonParameters(**defaults)
    with pytest.raises(InvalidInputError) as error:
        model.replace(volatility=-0.1)
    assert "volatility" in str(error.value)
    assert model.volatility == 0.2


def test_integer_inputs_share_the_index_protocol(subtests):
    class Index:
        def __init__(self, value):
            self.value = value

        def __index__(self):
            return self.value

    schedule = market.ObservationSchedule.fixed_interval(
        observation_clock_time=clock_time(),
        start_time=datetime(2025, 1, 1),
        end_time=datetime(2025, 1, 10),
        interval_days=Index(2),
    )
    assert schedule[Index(1)] == datetime(2025, 1, 6)
    assert pricing.CoxRossRubinsteinVanillaEngine(step_count=Index(8)).step_count == 8
    assert pricing.MonteCarloVanillaEngine(seed=Index(42)).seed == 42
    assert (
        pricing.AnalyticHestonEuropeanEngine(max_evaluations=Index(32)).max_evaluations
        == 32
    )
    for invalid in (True, 2.5):
        with subtests.test(invalid=invalid), pytest.raises(TypeError):
            pricing.CoxRossRubinsteinVanillaEngine(step_count=invalid)
    with pytest.raises(OverflowError):
        pricing.CoxRossRubinsteinVanillaEngine(step_count=Index(2**31))
    with pytest.raises(OverflowError):
        pricing.MonteCarloVanillaEngine(seed=Index(2**64))
    failure = RuntimeError("index conversion failed")

    class FailingIndex:
        def __index__(self):
            raise failure

    with pytest.raises(RuntimeError) as caught:
        pricing.MonteCarloVanillaEngine(seed=FailingIndex())
    assert caught.value is failure


def test_exact_numbers_reject_implicit_rounding(subtests):
    class CoercingInteger(int):
        def __eq__(self, other):
            return float(self) == other

    fields = {
        "option_type": "call",
        "effective_time": datetime(2025, 1, 1),
        "expiry_time": datetime(2026, 1, 1),
    }
    original = ins.EuropeanOption(strike=100, **fields)
    for value in (
        2**53 + 1,
        CoercingInteger(2**53 + 1),
        CoercingInteger(2**63 - 1),
        Fraction(2**53 + 1, 2**53),
        Fraction(1, 10),
        Decimal("0.1"),
        Decimal(2**53 + 1),
    ):
        with subtests.test(value=value):
            assert_rejection(ValueError, ins.EuropeanOption, strike=value, **fields)
            assert_rejection(ValueError, original.replace, strike=value)
            assert original.strike == 100
            assert original.replace(strike=float(value)).strike == float(value)
    for value in (
        2**53 + 2,
        CoercingInteger(2**53 + 2),
        Fraction(1, 2),
        Decimal(100),
        Decimal("0.125"),
        Decimal.from_float(0.1),
    ):
        with subtests.test(value=value):
            assert ins.EuropeanOption(strike=value, **fields).strike == value


def test_builtin_integer_strikes_convert_without_python_index(monkeypatch):
    start, expiry = datetime(2025, 1, 1), datetime(2026, 1, 1)
    option = ins.AmericanOption(
        option_type="put", strike=100, effective_time=start, expiry_time=expiry
    )
    context = market.PricingContext(
        model_parameters=market.BlackScholesMertonParameters(
            risk_free_rate=0, dividend_yield=0, volatility=0.2
        ),
        spot_price=100,
        valuation_time=expiry,
    )
    engine = pricing.QuadratureVanillaEngine()

    def unexpected_index(_):
        raise AssertionError("built-in int must not call operator.index")

    with monkeypatch.context() as patch:
        patch.setattr(operator, "index", unexpected_index)
        assert engine.price_strikes(option, context, strikes=[100, 2**53 + 2]) == (
            0.0,
            2**53 + 2 - 100,
        )
        with pytest.raises(ValueError, match="represented exactly"):
            engine.price_strikes(option, context, strikes=[2**53 + 1])
        with pytest.raises(OverflowError):
            engine.price_strikes(option, context, strikes=[2**1024])


def test_float_values_preserve_extremes_and_signed_zero(subtests):
    class Float(float):
        pass

    for value in (-0.0, 0.1, float.fromhex("0x0.0000000000001p-1022"), 1e308):
        for factory in (float, Float):
            with subtests.test(value=value, factory=factory):
                model = market.BlackScholesMertonParameters(
                    risk_free_rate=0.0,
                    dividend_yield=0.0,
                    volatility=factory(value),
                )
                assert model.volatility == value
                assert math.copysign(1.0, model.volatility) == math.copysign(1.0, value)


def test_wide_real_overflow_is_distinct_from_explicit_nonfinite_values():
    @Real.register
    class WideReal:
        def __init__(self, value):
            self.value = Decimal(value)

        def __float__(self):
            return float(self.value)

        def __eq__(self, other):
            if isinstance(other, float):
                return self.value == Decimal.from_float(other)
            return NotImplemented

    option = ins.EuropeanOption(
        option_type="call",
        strike=100,
        effective_time=datetime(2025, 1, 1),
        expiry_time=datetime(2026, 1, 1),
    )
    for value in ("1e400", "-1e400"):
        with pytest.raises(OverflowError):
            option.replace(strike=WideReal(value))
    for value in ("Infinity", "-Infinity", "NaN"):
        with pytest.raises(InvalidInputError):
            option.replace(strike=WideReal(value))
    assert option.replace(strike=WideReal("100.5")).strike == 100.5
    assert option.strike == 100.0


def test_decimal_conversion_preserves_context_and_error_categories():
    start, expiry = datetime(2025, 1, 1), datetime(2026, 1, 1)
    with localcontext() as decimal_context:
        for signal in (FloatOperation, Inexact, Rounded):
            decimal_context.traps[signal] = True
        decimal_context.clear_flags()
        model = market.BlackScholesMertonParameters(
            risk_free_rate=Decimal("0.125"),
            dividend_yield=Decimal(0),
            volatility=Decimal("0.25"),
        )
        context = market.PricingContext(
            model_parameters=model,
            spot_price=Decimal(100),
            valuation_time=start,
        )
        option = ins.EuropeanOption(
            option_type="call",
            strike=Decimal(100),
            effective_time=start,
            expiry_time=expiry,
        )
        engine = pricing.AnalyticEuropeanEngine()
        quote = engine.price(option, context)
        assert pricing.implied_volatility(
            engine,
            option,
            context,
            Decimal.from_float(quote),
            lower_bound=Decimal("0.125"),
            upper_bound=Decimal("0.5"),
        ) == pytest.approx(0.25, rel=0, abs=1e-8)
        for invalid in (Decimal("1e400"), Decimal("-1e400")):
            with pytest.raises(OverflowError):
                option.replace(strike=invalid)
        for invalid in (Decimal("NaN"), Decimal("Infinity"), Decimal("-Infinity")):
            with pytest.raises(InvalidInputError):
                option.replace(strike=invalid)
        for invalid in (Decimal("0.1"), Decimal("1e-400")):
            assert_rejection(ValueError, option.replace, strike=invalid)
        assert (
            model.replace(risk_free_rate=float(Decimal("1e-400"))).flat_risk_free_rate
            == 0
        )
        with pytest.raises(TypeError):
            option.replace(strike=True)
        assert option.strike == 100
        assert not (any(decimal_context.flags.values()))


def test_settled_accumulators_have_no_remaining_cashflows(subtests):
    from kiyosi import InvalidInputError

    start, end = datetime(2025, 1, 1), datetime(2025, 1, 10)
    option = ins.Accumulator(
        observation_clock_time=clock_time(),
        strike=90,
        knock_out_level=110,
        daily_quantity=1,
        acceleration_factor=2,
        effective_time=start,
        expiry_time=end,
    )
    settled = option.replace(
        knock_out_settled=True,
    )
    assert not (option.knock_out_settled)
    assert settled.replace(strike=95).knock_out_settled
    assert settled.replace(
        accumulated_quantity=3,
    ).knock_out_settled
    assert ins.Accumulator(
        observation_clock_time=clock_time(),
        strike=90,
        knock_out_level=110,
        daily_quantity=1,
        acceleration_factor=2,
        effective_time=start,
        expiry_time=end,
        knock_out_settled=True,
    ).knock_out_settled
    context = market.PricingContext(
        model_parameters=market.BlackScholesMertonParameters(
            risk_free_rate=0, dividend_yield=0, volatility=0.2
        ),
        spot_price=100,
        valuation_time=datetime(2025, 1, 3),
    )
    for factory in (
        pricing.QuadratureAccumulatorEngine,
        pricing.FiniteDifferenceAccumulatorEngine,
        pricing.MonteCarloAccumulatorEngine,
    ):
        engine = factory()
        if isinstance(engine, pricing.MonteCarloAccumulatorEngine):
            engine = engine.with_resolved_seed()
        with subtests.test(engine=factory.__name__):
            assert engine.price(settled, context) == 0
            assert (
                engine.price(
                    settled.replace(
                        accumulated_quantity=3,
                    ),
                    context,
                )
                == 0
            )
            active = settled.replace(
                knock_out_settled=False,
                accumulated_quantity=0,
            )
            assert engine.price(active, context) > 0
            with pytest.raises(InvalidInputError):
                engine.price(
                    settled.replace(
                        knock_out_settled=False,
                    ),
                    context,
                )
            result = engine.price_with_greeks(settled, context, "all")
            for greek in (
                "delta",
                "gamma",
                "theta",
                "vega",
                "rho",
            ):
                assert result.require(greek) == 0
            with pytest.raises(UnsupportedOperationError):
                pricing.implied_volatility(
                    engine,
                    settled,
                    context,
                    0,
                    lower_bound=0.0,
                    upper_bound=4.0,
                )
    for invalid in (0, 1, "yes"):
        with subtests.test(invalid=invalid), pytest.raises(TypeError):
            option.replace(
                knock_out_settled=invalid,
            )


def test_digital_fallback_shifts_preserve_analytic_spot_greeks(subtests):
    start, end = datetime(2025, 1, 1), datetime(2026, 1, 1)
    context = market.PricingContext(
        model_parameters=market.BlackScholesMertonParameters(
            risk_free_rate=0, dividend_yield=0, volatility=0.00005
        ),
        spot_price=100,
        valuation_time=start,
    )
    engine = pricing.AnalyticDigitalEngine()
    for direction, sign in (("call", 1), ("put", -1)):
        for kind, fields, weight in (
            (ins.CashOrNothingOption, {"payout": 10}, -5),
            (ins.AssetOrNothingOption, {}, 50),
        ):
            option = kind(
                option_type=direction,
                strike=100,
                effective_time=start,
                expiry_time=end,
                **fields,
            )
            native = engine.price_with_greeks(
                option, context, ["delta", "gamma", "vega"], volatility_shift=0.0001
            )
            assert native.status("vega") == "stencil_unavailable"
            result = engine.price_with_greeks(
                option,
                context,
                ["delta", "gamma", "vega"],
                volatility_shift=0.00001,
            )
            assert ((result.price, result.delta, result.gamma)) == (
                (native.price, native.delta, native.gamma)
            )
            expected = (
                sign * weight * math.exp(-0.5 * 0.000025**2) / math.sqrt(2 * math.pi)
            )
            assert result.require("vega") == pytest.approx(expected, rel=0, abs=1e-7)
            assert result.status("rho") == "not_requested"
    for at in (start, end):
        for controls in (
            {"spot_shift": 0},
            {"volatility_shift": float("nan")},
            {"rate_shift": -1},
            {"time_shift": timedelta(0)},
        ):
            with (
                subtests.test(at=at, controls=controls),
                pytest.raises(InvalidInputError),
            ):
                engine.price_with_greeks(
                    option, context.replace(valuation_time=at), "delta", **controls
                )
    for controls in (
        {"spot_shift": True},
        {"volatility_shift": True},
        {"rate_shift": True},
        {"time_shift": 1},
    ):
        with subtests.test(controls=controls), pytest.raises(TypeError):
            engine.price_with_greeks(option, context, "delta", **controls)


def test_fd_greek_shifts_recover_vega_and_preserve_native_spot_estimates(subtests):
    start, end = datetime(2025, 1, 1), datetime(2026, 1, 1)
    option = ins.EuropeanOption(
        option_type="call", strike=100, effective_time=start, expiry_time=end
    )
    context = market.PricingContext(
        model_parameters=market.BlackScholesMertonParameters(
            risk_free_rate=0, dividend_yield=0, volatility=0.00005
        ),
        spot_price=100,
        valuation_time=start,
    )
    grid = {"asset_step_count": 200, "time_step_count": 100}
    base = pricing.FiniteDifferenceVanillaEngine(**grid).price_with_greeks(
        option, context, ["delta", "gamma", "vega"]
    )
    assert base.status("vega") == "available"
    shifts = {
        "volatility_shift": 0.00001,
        "rate_shift": 0.0002,
        "time_shift": timedelta(seconds=60),
    }
    engine = pricing.FiniteDifferenceVanillaEngine(**grid)
    tuned = engine.price_with_greeks(
        option, context, ["delta", "gamma", "vega"], **shifts
    )
    for default in (None, Ellipsis):
        assert (
            engine.price_with_greeks(
                option, context, ["delta", "gamma", "vega"], volatility_shift=default
            )
            == base
        )
    assert tuned.price == base.price
    assert tuned.require("delta") == base.require("delta")
    assert tuned.require("gamma") == base.require("gamma")
    exact = pricing.AnalyticEuropeanEngine().price_with_greeks(option, context, "vega")
    assert tuned.require("vega") == pytest.approx(exact.require("vega"), rel=0, abs=0.1)
    regular = context.replace(
        model_parameters=context.model_parameters.replace(
            risk_free_rate=0.05, dividend_yield=0.02, volatility=0.2
        )
    )
    measures = ["rho", "dividend_rho", "theta"]
    configured_result = engine.price_with_greeks(option, regular, measures, **shifts)
    scalar = numerical_greeks(engine, option, regular, measures, **shifts)
    for greek in measures:
        assert configured_result.require(greek) == pytest.approx(
            scalar.require(greek), rel=0, abs=1e-10
        )
    for name in pricing.__all__:
        if (
            not (name.startswith("FiniteDifference") and name.endswith("Engine"))
            or "Heston" in name
        ):
            continue
        factory = getattr(pricing, name)
        with subtests.test(engine=name):
            for field, value in shifts.items():
                with pytest.raises(TypeError):
                    factory(**{field: value})
                with pytest.raises(TypeError):
                    factory().replace(**{field: value})


def test_numerical_greeks_has_uniform_controls_across_engines(subtests):
    start, end = datetime(2025, 1, 1), datetime(2026, 1, 1)
    option = ins.EuropeanOption(
        option_type="call", strike=100, effective_time=start, expiry_time=end
    )
    context = market.PricingContext(
        model_parameters=market.BlackScholesMertonParameters(
            risk_free_rate=0.05, dividend_yield=0.02, volatility=0.2
        ),
        spot_price=100,
        valuation_time=start,
    )
    expected = (
        pricing.AnalyticEuropeanEngine()
        .price_with_greeks(option, context, "delta")
        .require("delta")
    )
    for engine in (
        pricing.AnalyticEuropeanEngine(),
        pricing.QuadratureVanillaEngine(),
        pricing.FiniteDifferenceVanillaEngine(
            asset_step_count=100, time_step_count=100
        ),
        pricing.MonteCarloVanillaEngine(path_count=4096, seed=42, max_active_workers=1),
    ):
        with subtests.test(engine=type(engine).__name__):
            result = pricing.numerical_greeks(
                engine,
                option,
                context,
                "delta",
                spot_shift=0.2,
            )
            assert result.price == engine.price(option, context)
            assert result.require("delta") == pytest.approx(expected, rel=0, abs=0.03)
            assert result.requested == (("delta",))
            with pytest.raises(InvalidInputError):
                pricing.numerical_greeks(
                    engine,
                    option,
                    context,
                    "delta",
                    rate_shift=0,
                )
    with pytest.raises(TypeError):
        pricing.numerical_greeks(
            pricing.AnalyticEuropeanEngine(),
            option,
            context,
            "delta",
            spot_shift=True,
        )
    with pytest.raises(UnsupportedOperationError):
        pricing.numerical_greeks(
            pricing.AnalyticEuropeanEngine(),
            ins.AmericanOption(
                option_type="call",
                strike=100,
                effective_time=start,
                expiry_time=end,
            ),
            context,
            "unknown",
        )


def test_shift_validation_is_independent_of_estimator_and_valuation_time(subtests):
    start, end = datetime(2025, 1, 1), datetime(2026, 1, 1)
    life = {"effective_time": start, "expiry_time": end}
    bsm = market.BlackScholesMertonParameters(
        risk_free_rate=0.05, dividend_yield=0.02, volatility=0.2
    )
    vanilla = ins.EuropeanOption(option_type="call", strike=100, **life)
    digital = ins.CashOrNothingOption(option_type="call", strike=100, payout=10, **life)
    sampling = {"path_count": 32, "seed": 42, "max_active_workers": 1}
    cases = [
        (pricing.AnalyticEuropeanEngine(), vanilla, bsm),
        (pricing.QuadratureVanillaEngine(), vanilla, bsm),
        (pricing.CoxRossRubinsteinDigitalEngine(), digital, bsm),
        (
            pricing.CoxRossRubinsteinBarrierEngine(),
            ins.BarrierOption(
                option_type="call",
                strike=100,
                barrier_level=120,
                barrier_type="up_and_out",
                touch_state="untouched",
                **life,
            ),
            bsm,
        ),
        (pricing.MonteCarloDigitalEngine(**sampling), digital, bsm),
        (
            pricing.MonteCarloBarrierEngine(**sampling),
            ins.BarrierOption(
                option_type="call",
                strike=100,
                barrier_level=120,
                barrier_type="up_and_out",
                touch_state="untouched",
                **life,
            ),
            bsm,
        ),
        (
            pricing.MonteCarloBarrierEngine(**sampling),
            ins.DoubleBarrierOption(
                option_type="call",
                strike=100,
                lower_barrier=80,
                upper_barrier=120,
                barrier_type="knock_out",
                touch_state="untouched",
                **life,
            ),
            bsm,
        ),
        *(
            (
                pricing.MonteCarloAsianEngine(**sampling),
                kind(option_type="call", strike=100, averaging_start_time=end, **life),
                bsm,
            )
            for kind in (
                ins.GeometricAveragePriceOption,
                ins.ArithmeticAveragePriceOption,
            )
        ),
    ]
    for engine, option, model in cases:
        for at in (start, end):
            context = market.PricingContext(
                model_parameters=model, spot_price=110, valuation_time=at
            )
            with subtests.test(engine=type(engine).__name__, at=at):
                assert engine.price_with_greeks(option, context, "delta").price >= 0
                for field in (
                    "spot_shift",
                    "volatility_shift",
                    "rate_shift",
                    "time_shift",
                ):
                    invalids = (
                        (timedelta(), timedelta(days=-1))
                        if field == "time_shift"
                        else (0, -1, float("nan"), float("inf"))
                    )
                    for bad in invalids:
                        with (
                            subtests.test(field=field, invalid=bad),
                            pytest.raises(InvalidInputError),
                        ):
                            numerical_greeks(
                                engine,
                                option,
                                context,
                                "delta",
                                **{field: bad},
                            )


def test_settings_diagnostics_identify_invalid_fields(subtests):
    cases = [
        (pricing.CoxRossRubinsteinVanillaEngine, "step_count", 0),
        (pricing.CoxRossRubinsteinVanillaEngine, "step_count", 1_000_001),
        (pricing.MonteCarloVanillaEngine, "path_count", 0),
        (pricing.MonteCarloVanillaEngine, "path_count", 10_000_001),
        (pricing.MonteCarloVanillaEngine, "max_active_workers", -1),
        (pricing.FiniteDifferenceVanillaEngine, "asset_step_count", 2),
        (pricing.FiniteDifferenceVanillaEngine, "time_step_count", 0),
        (pricing.FiniteDifferenceVanillaEngine, "asset_upper_boundary", 0.0),
        (pricing.FiniteDifferenceVanillaEngine, "asset_upper_boundary", math.nan),
        (pricing.FiniteDifferenceHestonVanillaEngine, "variance_step_count", 2),
        (pricing.FiniteDifferenceHestonVanillaEngine, "asset_step_count", 2),
        (pricing.FiniteDifferenceHestonVanillaEngine, "time_step_count", 0),
        (
            pricing.FiniteDifferenceHestonVanillaEngine,
            "variance_upper_boundary",
            -1.0,
        ),
        (
            pricing.FiniteDifferenceHestonVanillaEngine,
            "variance_upper_boundary",
            math.inf,
        ),
        (pricing.FiniteDifferenceHestonVanillaEngine, "asset_upper_boundary", 0.0),
        (pricing.QuadratureBarrierEngine, "asset_step_count", 3),
        (pricing.QuadratureBarrierEngine, "integration_standard_deviations", 0.0),
        (
            pricing.QuadratureBarrierEngine,
            "integration_standard_deviations",
            math.nan,
        ),
        (pricing.QuadratureVanillaEngine, "time_step_count", 0),
        (pricing.AnalyticHestonEuropeanEngine, "absolute_tolerance", -1.0),
        (pricing.AnalyticHestonEuropeanEngine, "absolute_tolerance", math.nan),
        (pricing.AnalyticHestonEuropeanEngine, "relative_tolerance", -1.0),
        (pricing.AnalyticHestonEuropeanEngine, "relative_tolerance", math.inf),
        (pricing.AnalyticHestonEuropeanEngine, "max_evaluations", 0),
    ]
    for factory, field, invalid in cases:
        with subtests.test(engine=factory.__name__, field=field):
            with pytest.raises(InvalidInputError) as caught:
                factory(**{field: invalid})
            assert field in str(caught.value)


def test_surface_diagnostics_identify_the_invalid_node():
    start, end = datetime(2025, 1, 1), datetime(2026, 1, 1)
    with pytest.raises(InvalidInputError) as caught:
        market.LocalVolatilitySurface(
            times=[start, end], spots=[80, 100], values=[[0.2, -0.1], [0.2, 0.2]]
        )
    assert "values[0][1]" in str(caught.value)


def test_greek_methods_report_estimators_and_active_controls(subtests):
    start, end = datetime(2025, 1, 1), datetime(2026, 1, 1)
    life = {"effective_time": start, "expiry_time": end}
    option = ins.EuropeanOption(option_type="call", strike=100, **life)
    digital = ins.CashOrNothingOption(option_type="call", strike=100, payout=10, **life)
    barrier = ins.BarrierOption(
        option_type="call",
        strike=100,
        barrier_level=120,
        barrier_type="up_and_out",
        **life,
    )
    context = market.PricingContext(
        model_parameters=market.BlackScholesMertonParameters(
            risk_free_rate=0.05, dividend_yield=0.02, volatility=0.2
        ),
        spot_price=100,
        valuation_time=start,
    )
    all_controls = (
        "spot_shift",
        "volatility_shift",
        "rate_shift",
        "time_shift",
    )
    for engine, contract, method, controls in [
        (pricing.AnalyticEuropeanEngine(), option, "native", ()),
        (pricing.QuadratureVanillaEngine(), option, "numerical", all_controls),
        (pricing.CoxRossRubinsteinVanillaEngine(), option, "mixed", all_controls),
        (pricing.MonteCarloVanillaEngine(), option, "numerical", all_controls),
        (pricing.MonteCarloDigitalEngine(), digital, "native", ()),
        (
            pricing.MonteCarloBarrierEngine(),
            barrier,
            "native_with_spot_control",
            ("spot_shift",),
        ),
    ]:
        with subtests.test(engine=type(engine).__name__):
            actual_method = engine.greek_method(contract, context)
            assert isinstance(actual_method, pricing.GreekMethod)
            assert actual_method.name == method
            assert actual_method.active_controls == controls
            terminal = context.replace(valuation_time=end)
            exact = isinstance(engine, pricing.AnalyticEuropeanEngine)
            terminal_method = engine.greek_method(contract, terminal)
            assert terminal_method.name == ("native" if exact else "terminal")
            assert terminal_method.active_controls == (() if exact else ("spot_shift",))
    zero = context.replace(
        model_parameters=context.model_parameters.replace(volatility=0)
    )
    assert (
        pricing.AnalyticEuropeanEngine().greek_method(option, zero).name == "numerical"
    )
    local = context.replace(
        model_parameters=market.LocalVolatilityParameters(
            risk_free_rate=0.05,
            dividend_yield=0.02,
            surface=market.LocalVolatilitySurface(
                times=[start, end], spots=[80, 120], values=[[0.2, 0.2], [0.2, 0.2]]
            ),
        )
    )
    method = pricing.FiniteDifferenceVanillaEngine().greek_method(option, local)
    assert method.active_controls == ("spot_shift",)
    with pytest.raises(UnsupportedOperationError):
        pricing.AnalyticEuropeanEngine().greek_method(option, local)
    heston = context.replace(
        model_parameters=market.HestonParameters(
            risk_free_rate=0.05,
            dividend_yield=0.02,
            initial_variance=0.04,
            long_run_variance=0.04,
            mean_reversion_speed=1.5,
            vol_of_vol=0.3,
            correlation=-0.7,
        )
    )
    method = pricing.AnalyticHestonEuropeanEngine().greek_method(option, heston)
    assert method.name == "unsupported"
    assert method.active_controls == ()
    with pytest.raises(TypeError):
        pricing.GreekMethod()
    with pytest.raises(AttributeError):
        method.name = "native"
    with pytest.raises(AttributeError):
        method.active_controls = ("spot_shift",)
    with pytest.raises(UnsupportedOperationError):
        pricing.AnalyticEuropeanEngine().greek_method(digital, context)


@pytest.mark.parametrize("value", (0, 0.08))
def test_observation_coupon_getters_roundtrip_without_placeholder_values(value):
    at = datetime(2026, 1, 1)
    record = ins.SnowballObservation(at, 110, coupon_rate=value)
    assert record.coupon_rate == value
    assert not hasattr(record, "coupon_barrier_level")
    assert not hasattr(record, "kind")
    assert record.replace(coupon_rate=record.coupon_rate) == record
    with pytest.raises(TypeError):
        record.replace(coupon_rate=None)
    coupon = ins.CouponObservation(at, value)
    assert coupon.coupon_barrier_level == value
    assert coupon.replace(coupon_barrier_level=coupon.coupon_barrier_level) == coupon
    assert coupon.replace(time=..., coupon_barrier_level=...) == coupon
    with pytest.raises(TypeError):
        coupon.replace(coupon_barrier_level=None)


def test_independent_observation_types_reject_mixed_records():
    start, end = datetime(2025, 1, 2), datetime(2026, 1, 2)
    snowball = ins.SnowballObservation(end, 110, coupon_rate=0)
    coupon = ins.CouponObservation(end, 0)
    with pytest.raises(TypeError):
        ins.BinarySnowballOption(
            calendar=market.TradingCalendar.weekdays(),
            maturity_coupon_rate=0.1,
            autocall_observations=[coupon],
            effective_time=start,
            expiry_time=end,
        )
    with pytest.raises(TypeError):
        ins.PhoenixOption(
            calendar=market.TradingCalendar.weekdays(),
            coupon_per_period=0.1,
            initial_spot=100,
            knock_in_level=80,
            upper_strike=100,
            lower_strike=0,
            knock_out_observations=[snowball],
            coupon_observations=[coupon],
            knock_in_observation=KnockInObservation.at_expiry(),
            effective_time=start,
            expiry_time=end,
        )


def test_observation_replacement_preserves_validity_and_original_values(subtests):
    time = datetime(2026, 1, 1)
    original = ins.SnowballObservation(time, 110, coupon_rate=-0.01)
    phoenix = ins.CouponObservation(time, 90)
    assert "CouponObservation" in repr(phoenix)
    with pytest.raises(TypeError):
        phoenix.replace(coupon_rate=0.12)
    with pytest.raises(TypeError):
        original.replace(coupon_barrier_level=0)
    changed = original.replace(
        time=time + timedelta(days=1), knock_out_level=120, coupon_rate=0.08
    )
    assert changed.time == time + timedelta(days=1)
    assert changed.knock_out_level == 120
    assert changed.coupon_rate == 0.08
    assert original.replace() == original
    assert original.replace(coupon_rate=...) == original
    for fields in (
        {"knock_out_level": 0},
        {"knock_out_level": math.inf},
        {"coupon_rate": math.nan},
    ):
        with subtests.test(fields=fields), pytest.raises(InvalidInputError):
            original.replace(**fields)
        assert (original.time, original.knock_out_level, original.coupon_rate) == (
            time,
            110,
            -0.01,
        )
    with pytest.raises(TypeError):
        original.replace(coupon_rate=True)
