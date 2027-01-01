"""Immutable value copying, display and validated replacement."""

import copy
import inspect
from datetime import datetime
from datetime import time as clock_time
from types import ModuleType

import pytest
from kiyosi import instruments as i
from kiyosi import market as m
from kiyosi import pricing as p
from kiyosi.instruments import KnockInObservation

START, END = datetime(2025, 1, 2), datetime(2025, 1, 10)


def values():
    life = {"effective_time": START, "expiry_time": END}
    vanilla = {"option_type": "call", "strike": 100, **life}
    curve = m.RateTermStructure(
        reference_time=START, times=[END], factors=[0.99]
    ).shifted(0.01)
    surface = m.LocalVolatilitySurface(
        times=[START, END], spots=[80, 120], values=[[0.2, 0.3], [0.3, 0.4]]
    )
    model = m.BlackScholesMertonParameters(
        risk_free_rate=curve, dividend_yield=0.02, volatility=0.2
    )
    context = m.PricingContext(
        model_parameters=model, spot_price=100, valuation_time=START
    )
    calendar = m.TradingCalendar.custom(
        base=m.TradingCalendar.custom(
            base=m.TradingCalendar.sse(), closed_dates=[START.date()]
        ),
        open_dates=[datetime(2025, 1, 4).date()],
        trading_days_per_year=260,
    )
    schedule = m.ObservationSchedule.monthly(
        observation_clock_time=clock_time(),
        start_time=START,
        end_time=END,
        first_observation_month=1,
    )
    common = {
        "initial_spot": 100,
        "knock_in_level": 80,
        "upper_strike": 100,
        "lower_strike": 0,
        "autocall_observations": [i.SnowballObservation(END, 110, coupon_rate=0)],
        **life,
    }
    yield from (
        curve,
        m.RateTermStructure.flat(0.02),
        m.RateTermStructure.flat(-0.01, reference_time=START),
        surface,
        model,
        m.LocalVolatilityParameters(
            risk_free_rate=curve, dividend_yield=0, surface=surface
        ),
        m.HestonParameters(
            risk_free_rate=curve,
            dividend_yield=0,
            initial_variance=0.04,
            long_run_variance=0.04,
            mean_reversion_speed=1,
            vol_of_vol=0.3,
            correlation=-0.5,
        ),
        calendar,
        m.TradingCalendar.weekdays(),
        m.TradingCalendar.all_days(),
        schedule,
        m.ObservationSchedule.fixed_interval(
            observation_clock_time=clock_time(),
            start_time=START,
            end_time=END,
            interval_days=2,
        ),
        context,
        p.AnalyticEuropeanEngine().greek_method(i.EuropeanOption(**vanilla), context),
        i.SnowballObservation(END, 110, coupon_rate=0),
        i.KnockOutObservation(END, 110),
        i.CouponObservation(END, 0),
        i.EuropeanOption(**vanilla),
        i.AmericanOption(**vanilla),
        i.CashOrNothingOption(payout=10, **vanilla),
        i.AssetOrNothingOption(**vanilla),
        i.GeometricAveragePriceOption(averaging_start_time=START, **vanilla),
        i.ArithmeticAveragePriceOption(averaging_start_time=START, **vanilla),
        i.BarrierOption(
            barrier_level=120,
            barrier_type="up_and_out",
            observation_schedule=[END],
            touch_state="untouched",
            **vanilla,
        ),
        i.DoubleBarrierOption(
            lower_barrier=80, upper_barrier=120, barrier_type="knock_out", **vanilla
        ),
        i.RangeAccrualOption(
            observation_clock_time=clock_time(),
            notional=100,
            annual_coupon_rate=0.1,
            lower_bound=80,
            upper_bound=120,
            realized_hit_count=0,
            **life,
        ),
        i.Accumulator(
            observation_clock_time=clock_time(),
            strike=100,
            knock_out_level=110,
            daily_quantity=1,
            acceleration_factor=2,
            **life,
        ),
        i.Accumulator(
            knock_out_settled=False,
            observation_clock_time=clock_time(),
            strike=100,
            knock_out_level=110,
            daily_quantity=1,
            acceleration_factor=2,
            accumulated_quantity=3,
            knock_out_observation_schedule=[],
            **life,
        ),
        i.SnowballOption(
            calendar=m.TradingCalendar.weekdays(),
            knock_in_observation=KnockInObservation.every_trading_day(clock_time()),
            maturity_coupon_rate=0.1,
            **common,
        ),
        i.PhoenixOption(
            calendar=m.TradingCalendar.weekdays(),
            knock_in_observation=KnockInObservation.every_trading_day(clock_time()),
            coupon_per_period=0.1,
            **dict(
                {
                    key: value
                    for key, value in common.items()
                    if key != "autocall_observations"
                },
                knock_out_observations=[i.KnockOutObservation(END, 110)],
                coupon_observations=[i.CouponObservation(END, 0)],
            ),
        ),
        i.BinarySnowballOption(
            calendar=m.TradingCalendar.weekdays(),
            maturity_coupon_rate=0.1,
            autocall_observations=common["autocall_observations"],
            **life,
        ),
        i.TernarySnowballOption(
            calendar=m.TradingCalendar.weekdays(),
            knock_in_observation=KnockInObservation.every_trading_day(clock_time()),
            maturity_coupon_rate=0.1,
            minimum_coupon_rate=0.02,
            knock_in_level=80,
            autocall_observations=common["autocall_observations"],
            **life,
        ),
    )
    for payoff_type in ("cash", "asset"):
        yield i.BinaryBarrierOption(
            payoff_type=payoff_type,
            barrier_level=120,
            barrier_type="up_and_out",
            **vanilla,
            **({"payout": 10} if payoff_type == "cash" else {}),
        )
        for kind in ("up_and_in", "down_and_out"):
            yield i.TouchOption(
                payoff_type=payoff_type,
                barrier_level=120,
                barrier_type=kind,
                **life,
                **({"payout": 10} if payoff_type == "cash" else {}),
            )
    for kind in ("knock_in", "knock_out"):
        yield i.DoubleTouchOption(
            barrier_type=kind, lower_barrier=80, upper_barrier=120, payout=10, **life
        )


def test_owned_collection_properties_reject_silent_edits():
    surface = m.LocalVolatilitySurface(
        times=[START, END], spots=[80, 120], values=[[0.2, 0.3], [0.3, 0.4]]
    )
    with pytest.raises(TypeError):
        surface.values[0][0] = 0.5
    observation = i.SnowballObservation(END, 110, coupon_rate=0.1)
    note = i.BinarySnowballOption(
        calendar=m.TradingCalendar.weekdays(),
        maturity_coupon_rate=0.1,
        effective_time=START,
        expiry_time=END,
        autocall_observations=[observation],
    )
    updated = observation.replace(coupon_rate=0.2)
    with pytest.raises(TypeError):
        note.autocall_observations[0] = updated
    editable = list(note.autocall_observations)
    editable[0] = updated
    replacement = note.replace(autocall_observations=editable)
    assert replacement.autocall_observations == ((updated,))
    assert note.autocall_observations == ((observation,))
    assert surface.values == (((0.2, 0.3), (0.3, 0.4)))


def test_results_compare_by_value_including_metadata_and_uncertainty():
    option = i.EuropeanOption(
        option_type="call", strike=100, effective_time=START, expiry_time=END
    )
    context = m.PricingContext(
        model_parameters=m.BlackScholesMertonParameters(
            risk_free_rate=0.05, dividend_yield=0.02, volatility=0.2
        ),
        spot_price=110,
        valuation_time=END,
    )
    engine = p.AnalyticEuropeanEngine()
    result = engine.price_with_greeks(option, context, "delta")
    other_result = engine.price_with_greeks(option, context, "delta")
    assert result is not other_result
    assert result == other_result
    assert result != engine.price_with_greeks(
        option.replace(strike=99), context, "delta"
    )
    assert result != engine.price_with_greeks(
        option.replace(option_type="put", strike=120),
        context,
        "delta",
    )
    theta = engine.price_with_greeks(option, context, "theta")
    assert theta != engine.price_with_greeks(option, context, "color")
    digital = i.CashOrNothingOption(
        option_type="call",
        strike=100,
        payout=10,
        effective_time=START,
        expiry_time=END,
    )
    unsupported = p.CoxRossRubinsteinDigitalEngine().price_with_greeks(
        digital, context, ["delta", "theta"]
    )
    assert theta.price == unsupported.price
    assert theta.theta is None
    assert unsupported.theta is None
    assert theta != unsupported
    estimate = p.MonteCarloVanillaEngine(path_count=32, seed=42).price_with_statistics(
        option, context
    )
    other = p.MonteCarloVanillaEngine(
        path_count=32, seed=42, sampling="sobol"
    ).price_with_statistics(option, context)
    assert estimate == p.MonteCarloVanillaEngine(
        path_count=32, seed=42
    ).price_with_statistics(option, context)
    assert estimate.price == other.price
    assert estimate != other
    assert estimate != result
    assert result != object()


def test_values_keep_immutable_copy_identity(subtests):
    for value in values():
        with subtests.test(value=type(value).__name__):
            assert copy.copy(value) is value
            assert copy.deepcopy(value) is value
    for name in p.__all__:
        if name.endswith("Engine"):
            engine = getattr(p, name)()
            with subtests.test(engine=name):
                assert copy.copy(engine) is engine
                assert copy.deepcopy(engine) is engine


def test_repr_exposes_terms_settings_and_results(subtests):
    for value in values():
        with subtests.test(value=type(value).__name__):
            text = repr(value)
            assert type(value).__name__ in text
            assert "object at 0x" not in text
    vanilla = i.EuropeanOption(
        option_type="call", strike=100, effective_time=START, expiry_time=END
    )
    assert "strike=100.0" in repr(vanilla)
    assert "option_type='call'" in repr(vanilla)
    for name in p.__all__:
        if name.endswith("Engine"):
            engine = getattr(p, name)()
            with subtests.test(engine=name):
                text = repr(engine)
                assert name in text
                assert "object at 0x" not in text
    assert (
        repr(p.CoxRossRubinsteinBarrierEngine())
        == "CoxRossRubinsteinBarrierEngine(step_count=256)"
    )
    assert "asset_step_count=123" in repr(
        p.FiniteDifferenceVanillaEngine(asset_step_count=123)
    )
    context = m.PricingContext(
        model_parameters=m.BlackScholesMertonParameters(
            risk_free_rate=0.05, dividend_yield=0.02, volatility=0.2
        ),
        spot_price=100,
        valuation_time=START,
    )
    assert "spot_price=100.0" in repr(context)
    result = p.AnalyticEuropeanEngine().price_with_greeks(vanilla, context, "delta")
    assert "price=" in repr(result)
    assert "'delta':" in repr(result)
    method = p.AnalyticEuropeanEngine().greek_method(vanilla, context)
    assert repr(method) == "GreekMethod(name='native', active_controls=())"
    estimate = p.MonteCarloVanillaEngine(
        path_count=16, seed=42, max_active_workers=1
    ).price_with_statistics(vanilla, context)
    assert "standard_error=" in repr(estimate)


def test_repr_and_engine_replacement_ignore_constructor_only_parameters(
    monkeypatch,
):
    from kiyosi import _native
    from kiyosi._value_methods import install

    objects = (
        p.AnalyticEuropeanEngine(),
        p.FiniteDifferenceVanillaEngine(asset_step_count=123, time_step_count=456),
        i.EuropeanOption(
            option_type="call", strike=100, effective_time=START, expiry_time=END
        ),
        i.BinarySnowballOption(
            maturity_coupon_rate=0.1,
            autocall_observations=[i.SnowballObservation(END, 110, coupon_rate=0.1)],
            effective_time=START,
            expiry_time=END,
            calendar=m.TradingCalendar.weekdays(),
        ),
    )
    representations = [repr(value) for value in objects]

    exports = ModuleType(_native.__name__)
    for value in objects:
        factory = type(value)
        setattr(exports, factory.__name__, factory)
        if inspect.isfunction(factory.__repr__):
            monkeypatch.setattr(factory, "__repr__", object.__repr__)
        for method in ("__copy__", "__deepcopy__"):
            monkeypatch.delattr(factory, method)
        if factory is p.FiniteDifferenceVanillaEngine:
            monkeypatch.delattr(factory, "replace")
        constructor = inspect.signature(factory)
        monkeypatch.setattr(
            factory,
            "__signature__",
            constructor.replace(
                parameters=[
                    *constructor.parameters.values(),
                    inspect.Parameter(
                        "construction_hint",
                        inspect.Parameter.KEYWORD_ONLY,
                        default=None,
                    ),
                ]
            ),
            raising=False,
        )
    install(exports)
    for value, expected in zip(objects, representations, strict=True):
        assert repr(value) == expected
    updated = objects[1].replace(asset_step_count=234)
    assert updated.asset_step_count == 234
    assert updated.time_step_count == 456
    assert objects[1].asset_step_count == 123


def test_range_accrual_repr_identifies_observation_clock():
    morning = i.RangeAccrualOption(
        notional=1000,
        annual_coupon_rate=0.12,
        lower_bound=90,
        upper_bound=110,
        effective_time=START,
        expiry_time=END,
        observation_clock_time=clock_time(9, 0, 0, 123456),
    )
    afternoon = morning.replace(observation_clock_time=clock_time(15, 0, 0, 654321))
    assert "calendar=" not in repr(morning)
    assert "calendar=" in repr(morning.replace(calendar=m.TradingCalendar.all_days()))
    assert morning.observation_clock_time == clock_time(9, 0, 0, 123456)
    assert afternoon.observation_clock_time == clock_time(15, 0, 0, 654321)
    assert "observation_clock_time=datetime.time(9, 0, 0, 123456)" in repr(morning)
    assert "observation_clock_time=datetime.time(15, 0, 0, 654321)" in repr(afternoon)


def test_repr_bounds_large_surfaces_and_handles_extreme_curve_shifts():
    from datetime import timedelta

    surface = m.LocalVolatilitySurface(
        times=[START + timedelta(days=n) for n in range(20)],
        spots=list(range(1, 21)),
        values=[[0.2] * 20 for _ in range(20)],
    )
    assert len(repr(surface)) < 2000
    assert "..." in repr(surface)
    curve = m.RateTermStructure(
        reference_time=START, times=[END], factors=[0.99]
    ).shifted(-1e6)
    assert ".shifted(-1000000.0)" in repr(curve)


def test_repr_memory_is_bounded_for_surfaces_contexts_and_contract_calendars(subtests):
    import tracemalloc
    from datetime import timedelta

    surface = m.LocalVolatilitySurface(
        times=[START + timedelta(days=n) for n in range(500)],
        spots=list(range(1, 501)),
        values=[[0.2] * 500 for _ in range(500)],
    )
    model = m.LocalVolatilityParameters(
        risk_free_rate=0.05, dividend_yield=0.02, surface=surface
    )
    context = m.PricingContext(
        model_parameters=model, spot_price=100, valuation_time=START
    )
    calendar = m.TradingCalendar.custom(
        base=m.TradingCalendar.weekdays(),
        closed_dates=[(START - timedelta(days=n + 1)).date() for n in range(5000)],
    )
    contracts = [
        value.replace(calendar=calendar)
        for value in values()
        if isinstance(
            value,
            (
                i.Accumulator,
                i.RangeAccrualOption,
                i.SnowballOption,
                i.BinarySnowballOption,
                i.TernarySnowballOption,
                i.PhoenixOption,
            ),
        )
    ]
    for value in (surface, model, context, *contracts):
        with subtests.test(value=type(value).__name__):
            tracemalloc.start()
            try:
                text = repr(value)
                _, peak = tracemalloc.get_traced_memory()
            finally:
                tracemalloc.stop()
            assert "..." in text
            assert peak < 256 * 1024


def test_repr_bounds_large_contract_schedules(subtests):
    from datetime import timedelta

    times = [START + timedelta(days=n) for n in range(1000)]
    observations = [i.SnowballObservation(time, 110, coupon_rate=0) for time in times]
    for original in values():
        if isinstance(original, i.Accumulator):
            option = original.replace(
                expiry_time=times[-1],
                knock_out_observation_schedule=times,
                accumulated_quantity=original.accumulated_quantity,
                knock_out_settled=original.knock_out_settled,
                calendar=m.TradingCalendar.all_days(),
            )
        elif isinstance(
            original,
            (
                i.SnowballOption,
                i.BinarySnowballOption,
                i.TernarySnowballOption,
                i.PhoenixOption,
            ),
        ):
            observation_fields = (
                {
                    "knock_out_observations": [
                        i.KnockOutObservation(at, 110) for at in times
                    ],
                    "coupon_observations": [i.CouponObservation(at, 0) for at in times],
                }
                if isinstance(original, i.PhoenixOption)
                else {"autocall_observations": observations}
            )
            option = original.replace(
                expiry_time=times[-1],
                **observation_fields,
                barrier_state=original.barrier_state,
                calendar=m.TradingCalendar.all_days(),
            )

        else:
            continue
        with subtests.test(contract=type(option).__name__):
            text = repr(option)
            assert type(option).__name__ in text
            assert "..." in text
            assert len(text) < 2000


def test_calendar_repr_identifies_base_and_overrides():
    from datetime import timedelta

    base = m.TradingCalendar.weekdays()
    calendar = m.TradingCalendar.custom(
        base=base,
        closed_dates=[START.date()],
        open_dates=[datetime(2025, 1, 4).date()],
    )
    assert "kind='weekdays'" in repr(base)
    for kind in ("weekdays", "all_days", "sse"):
        adjusted = m.TradingCalendar.custom(
            base=getattr(m.TradingCalendar, kind)(), trading_days_per_year=252
        )
        assert (
            repr(adjusted)
            == f"TradingCalendar(kind='{kind}', trading_days_per_year=252)"
        )
    assert "kind='custom'" in repr(calendar)
    assert "base=TradingCalendar" in repr(calendar)
    assert "closed_dates=[datetime.date(2025, 1, 2)]" in repr(calendar)
    assert "open_dates=[datetime.date(2025, 1, 4)]" in repr(calendar)
    assert repr(calendar) != repr(base)
    assert not (calendar.is_trading_day(START.date()))
    large = m.TradingCalendar.custom(
        base=base,
        closed_dates=[START.date() + timedelta(days=n) for n in range(100)],
    )
    assert len(repr(large)) < 1000
    assert "..." in repr(large)
