"""Coupon quote validation and pricing through the Python API."""

import inspect
import math
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
from datetime import time as clock_time
from typing import get_args

import pytest
import QuantLib as ql
from kiyosi import (
    InvalidInputError,
    RootNotBracketedError,
    UnsupportedOperationError,
    instruments,
)
from kiyosi.instruments import (
    BinarySnowballOption,
    CouponObservation,
    KnockInObservation,
    KnockOutObservation,
    PhoenixOption,
    SnowballObservation,
)
from kiyosi.market import (
    RateTermStructure,
    TradingCalendar,
)
from kiyosi.pricing import (
    CouponQuoteConvention,
    FiniteDifferenceAutocallableEngine,
    MonteCarloAutocallableEngine,
    QuadratureAutocallableEngine,
    implied_coupon,
)
from support.assertions import assert_decimal_equal, assert_rejection
from test_phoenix import contract as phoenix
from test_snowball import END, START, market
from test_snowball import contract as snowball


def binary(coupon=0.08, maturity=0.06, **changes):
    fields = {
        "maturity_coupon_rate": maturity,
        "effective_time": START,
        "expiry_time": END,
        "autocall_observations": SnowballObservation.from_columns(
            [END], [110], knock_out_coupon_rates=[coupon]
        ),
    }
    fields.update(changes)
    return BinarySnowballOption(calendar=TradingCalendar.weekdays(), **fields)


def test_coupon_replacements_apply_solved_quotes_without_changing_notes(subtests):
    engine = QuadratureAutocallableEngine(asset_step_count=64)
    context = market()
    observations = SnowballObservation.from_columns(
        [datetime(2025, 2, 3), END], [110, 105], knock_out_coupon_rates=[0.08, 0.12]
    )
    notes = [
        snowball(autocall_observations=observations, maturity_coupon_rate=0.06),
        binary(autocall_observations=observations),
        instruments.TernarySnowballOption(
            calendar=TradingCalendar.weekdays(),
            maturity_coupon_rate=0.06,
            minimum_coupon_rate=-0.2,
            knock_in_level=80,
            knock_in_observation=KnockInObservation.at_expiry(),
            effective_time=START,
            expiry_time=END,
            autocall_observations=observations,
        ),
    ]
    for note in notes:
        assert note.replace() == note
        assert (
            note.replace(
                barrier_state=Ellipsis,
            )
            == note
        )
        for convention in get_args(CouponQuoteConvention):
            with subtests.test(note=type(note).__name__, convention=convention):
                replacement = note.with_coupon(0.18, quote_convention=convention)
                assert type(replacement) is type(note)
                assert replacement is not note
                for actual, expected in zip(
                    replacement.knock_out_coupon_rates, [0.18, 0.22], strict=True
                ):
                    assert actual == pytest.approx(expected, rel=0, abs=1e-15)
                maturity = 0.16 if convention == "shift_maturity_coupon" else 0.06
                assert_decimal_equal(replacement.maturity_coupon_rate, maturity)
                assert replacement.barrier_state == note.barrier_state
                assert replacement.knock_out_levels == note.knock_out_levels
                target = engine.price(replacement, context)
                solved = implied_coupon(
                    engine,
                    note,
                    context,
                    target,
                    quote_convention=convention,
                )
                assert engine.price(
                    note.with_coupon(**solved),
                    context,
                ) == pytest.approx(target, rel=0, abs=1e-8)
                with pytest.raises(InvalidInputError):
                    note.with_coupon(math.nan, quote_convention=convention)
                with pytest.raises(TypeError):
                    note.with_coupon(True, quote_convention=convention)
        assert_rejection(ValueError, note.with_coupon, 0.1, quote_convention="unknown")
        assert note.knock_out_coupon_rates == ((0.08, 0.12))
        assert note.maturity_coupon_rate == 0.06

    for note in (
        phoenix(),
        phoenix(coupon_per_period=0.02),
    ):
        assert note.replace() == note
        assert (
            note.replace(
                barrier_state=Ellipsis,
            )
            == note
        )
        field = "coupon_per_period"
        original = getattr(note, field)
        replacement = note.replace(**{field: 0.18})
        assert getattr(replacement, field) == 0.18
        assert replacement.barrier_state == note.barrier_state
        assert replacement.knock_out_observations == note.knock_out_observations
        assert replacement.coupon_observations == note.coupon_observations
        target = engine.price(replacement, context)
        solved = implied_coupon(engine, note, context, target)
        assert engine.price(note.replace(**solved), context) == pytest.approx(
            target, rel=0, abs=1e-8
        )
        for value, error in ((math.inf, InvalidInputError), (True, TypeError)):
            with pytest.raises(error):
                note.replace(**{field: value})
        assert getattr(note, field) == original


def test_quoted_phoenix_coupons_preserve_units_and_validate_inputs(subtests):
    context = market().replace(
        model_parameters=market().model_parameters.replace(
            risk_free_rate=0, dividend_yield=0, volatility=0
        )
    )
    engine = QuadratureAutocallableEngine()
    note = phoenix(coupon_per_period=0.01)
    for coupon in (-0.02, 0, 0.02):
        with subtests.test(coupon=coupon):
            changed = note.with_coupon(coupon_per_period=coupon)
            assert changed == note.replace(coupon_per_period=coupon)
            quote = engine.price(changed, context)
            solved = implied_coupon(
                engine,
                note,
                context,
                quote,
                lower_bound=-1,
            )
            assert set(solved) == {"coupon_per_period"}
            assert solved["coupon_per_period"] == pytest.approx(
                coupon, rel=0, abs=1e-12
            )
            with pytest.raises(TypeError):
                note.replace(coupon_per_period=solved)
            assert engine.price(
                note.replace(**solved),
                context,
            ) == pytest.approx(quote, rel=0, abs=1e-12)
    for value, error in (
        (math.nan, InvalidInputError),
        (math.inf, InvalidInputError),
        (-math.inf, InvalidInputError),
        (True, TypeError),
        (None, TypeError),
    ):
        with subtests.test(value=value), pytest.raises(error):
            note.with_coupon(coupon_per_period=value)
    quoted = note.with_coupon(coupon_per_period=0.12)
    assert quoted.coupon_per_period == 0.12
    assert quoted.barrier_state == note.barrier_state
    for choices in ({}, {"coupon_rate": 0.12, "coupon_per_period": 0.01}):
        with pytest.raises(TypeError):
            note.with_coupon(**choices)
    with pytest.raises(TypeError):
        note.with_coupon(0.12)
    assert note.coupon_per_period == 0.01


def test_implied_coupon_preserves_product_specific_convention():
    engine = QuadratureAutocallableEngine(asset_step_count=64)
    note, context = phoenix(), market()
    quote = engine.price(note, context)
    signature = inspect.signature(implied_coupon)
    assert signature.parameters["quote_convention"].default is Ellipsis
    bound = signature.bind(engine, note, context, quote)
    bound.apply_defaults()
    solved = implied_coupon(*bound.args, **bound.kwargs)
    assert set(solved) == {"coupon_per_period"}
    assert solved["coupon_per_period"] == pytest.approx(
        note.coupon_per_period, rel=0, abs=1e-8
    )
    with pytest.raises(TypeError):
        implied_coupon(
            engine,
            note,
            context,
            quote,
            quote_convention=None,
        )
    with pytest.raises(TypeError, match="Phoenix does not take quote_convention"):
        implied_coupon(
            engine, note, context, quote, quote_convention="preserve_maturity_coupon"
        )
    with pytest.raises(TypeError, match="require quote_convention"):
        implied_coupon(engine, binary(), context, 1)


def test_binary_recovers_both_quote_conventions():
    engine = QuadratureAutocallableEngine()
    note, context = binary(), market()
    for convention in ("shift_maturity_coupon", "preserve_maturity_coupon"):
        maturity = 0.16 if convention == "shift_maturity_coupon" else 0.06
        quote = engine.price(binary(0.18, maturity), context)
        solved = implied_coupon(
            engine,
            note,
            context,
            quote,
            quote_convention=convention,
        )
        assert solved["first_observation_coupon"] == pytest.approx(
            0.18, rel=0, abs=1e-7
        )
        assert engine.price(note.with_coupon(**solved), context) == pytest.approx(
            quote, rel=0, abs=1e-8
        )
    assert note.knock_out_coupon_rates == ((0.08,))
    assert note.maturity_coupon_rate == 0.06


def test_all_products_and_presets_recover_signed_quotes_and_residuals(subtests):
    check_all_products(subtests, QuadratureAutocallableEngine(asset_step_count=64))
    check_all_products(
        subtests, FiniteDifferenceAutocallableEngine(asset_step_count=64)
    )


def check_all_products(subtests, engine):
    context = market()
    dates = [datetime(2025, 2, 3), END]

    def note(kind, coupon, convention):
        if kind == "PhoenixOption":
            return phoenix(
                coupon_per_period=coupon,
                knock_in_observation=KnockInObservation.every_trading_day(clock_time()),
            )
        if kind in (
            "SnowballOption",
            "BinarySnowballOption",
            "TernarySnowballOption",
        ):
            fields = {
                "maturity_coupon_rate": 0.06
                + (coupon - 0.08 if convention == "shift_maturity_coupon" else 0),
                "effective_time": START,
                "expiry_time": END,
                "autocall_observations": SnowballObservation.from_columns(
                    dates,
                    [110, 105],
                    knock_out_coupon_rates=[coupon, coupon + 0.04],
                ),
            }
            if kind != "BinarySnowballOption":
                fields.update(
                    knock_in_level=80,
                    knock_in_observation=KnockInObservation.every_trading_day(
                        clock_time()
                    ),
                )
            if kind == "SnowballOption":
                fields.update(
                    initial_spot=100,
                    upper_strike=100,
                    lower_strike=60,
                    knock_in_observation=KnockInObservation.every_trading_day(
                        clock_time()
                    ),
                )
            if kind == "TernarySnowballOption":
                fields.update(minimum_coupon_rate=-0.2)
            return getattr(instruments, kind)(
                calendar=TradingCalendar.weekdays(), **fields
            )
        fields = {
            "coupon_rate": coupon,
            **(
                {"knock_in_observation_clock_time": clock_time()}
                if kind != "european"
                else {}
            ),
            "initial_spot": 100,
            "knock_in_level": 80,
            "knock_out_level": 110,
            "effective_time": START,
            "expiry_time": END,
            "autocall_times": dates,
        }
        if kind == "step_down":
            fields.update(
                initial_knock_out_level=fields.pop("knock_out_level"),
                knock_out_level_decrement=2,
            )
        elif kind == "both_down":
            fields.update(
                initial_coupon_rate=fields.pop("coupon_rate"),
                initial_knock_out_level=fields.pop("knock_out_level"),
                coupon_rate_decrement=0.01,
                knock_out_level_decrement=2,
            )
        elif kind == "dual_coupon":
            fields.update(
                knock_out_coupon_rate=fields.pop("coupon_rate"),
                maturity_coupon_rate=0.06 + coupon - 0.08,
            )
        elif kind == "parachute":
            fields.update(final_knock_out_level=95)
        elif kind == "otm":
            fields.update(upper_strike=90)
        elif kind == "loss_capped":
            fields.update(lower_strike=60)
        return getattr(instruments.SnowballOption, kind)(**fields)

    kinds = (
        "SnowballOption",
        "BinarySnowballOption",
        "TernarySnowballOption",
        "PhoenixOption",
        "standard",
        "european",
        "step_down",
        "both_down",
        "dual_coupon",
        "parachute",
        "otm",
        "loss_capped",
    )
    for kind in kinds:
        conventions = (
            (None,)
            if kind == "PhoenixOption"
            else get_args(CouponQuoteConvention)
            if kind.endswith("Option")
            else ("shift_maturity_coupon",)
        )
        for convention in conventions:
            original = note(kind, 0.08, convention)
            snapshot = repr(original), repr(context), repr(engine)
            for coupon in (-0.05, 0.18):
                with subtests.test(kind=kind, convention=convention, coupon=coupon):
                    target = note(kind, coupon, convention)
                    quote = engine.price(target, context)
                    kwargs = (
                        {} if convention is None else {"quote_convention": convention}
                    )
                    solved = implied_coupon(
                        engine,
                        original,
                        context,
                        quote,
                        lower_bound=-0.1,
                        upper_bound=0.3,
                        price_tolerance=1e-11,
                        **kwargs,
                    )
                    if isinstance(original, PhoenixOption):
                        assert set(solved) == {"coupon_per_period"}
                        actual_coupon = solved["coupon_per_period"]
                    else:
                        assert set(solved) == {
                            "first_observation_coupon",
                            "quote_convention",
                        }
                        assert solved["quote_convention"] == convention
                        actual_coupon = solved["first_observation_coupon"]
                    assert actual_coupon == pytest.approx(coupon, rel=0, abs=1e-8)
                    assert engine.price(
                        original.with_coupon(**solved),
                        context,
                    ) == pytest.approx(quote, rel=0, abs=1e-11)
                    assert ((repr(original), repr(context), repr(engine))) == snapshot


def test_independent_quantlib_terminal_quote():
    term = 90 / 365
    discount = math.exp(-0.04 * term)
    forward = 100 * math.exp((0.04 - 0.01) * term)
    probability = ql.BlackCalculator(
        ql.CashOrNothingPayoff(ql.Option.Call, 110, 1),
        forward,
        0.3 * math.sqrt(term),
        discount,
    ).value()
    quote = discount * (1 + 0.06 * term) + (0.18 - 0.06) * term * probability
    solved = implied_coupon(
        QuadratureAutocallableEngine(),
        binary(),
        market(),
        quote,
        quote_convention="preserve_maturity_coupon",
    )
    assert solved["first_observation_coupon"] == pytest.approx(0.18, rel=0, abs=1e-8)


@pytest.mark.parametrize(
    "factory", (FiniteDifferenceAutocallableEngine, MonteCarloAutocallableEngine)
)
def test_phoenix_solver_rejects_invalid_quotes_and_controls(factory):
    engine, note, context = factory(), phoenix(), market()
    with pytest.raises(TypeError):
        implied_coupon(engine, note, context, True)
    with pytest.raises(TypeError):
        implied_coupon(engine, note, context, 1, max_iterations=True)
    with pytest.raises(TypeError):
        implied_coupon(
            engine, note, context, 1, quote_convention="shift_maturity_coupon"
        )
    with pytest.raises(OverflowError):
        implied_coupon(engine, note, context, 1, max_iterations=2**40)


def test_bounds_defaults_and_validation_order():
    engine, note, context = QuadratureAutocallableEngine(), binary(), market()

    def solve(quote, **settings):
        return implied_coupon(
            engine,
            note,
            context,
            quote,
            quote_convention="preserve_maturity_coupon",
            **settings,
        )

    for bound in (0, 2):
        assert (
            solve(engine.price(binary(bound), context))["first_observation_coupon"]
            == bound
        )
    for settings in (
        {"lower_bound": math.nan},
        {"upper_bound": math.inf},
        {"lower_bound": 2},
        {"lower_bound": 3},
        {"price_tolerance": 0},
        {"price_tolerance": math.nan},
        {"parameter_tolerance": -1},
        {"parameter_tolerance": math.inf},
        {"max_iterations": 0},
    ):
        assert_rejection(
            InvalidInputError, lambda settings=settings: solve(1, **settings)
        )
    for quote in (math.nan, math.inf):
        assert_rejection(InvalidInputError, lambda quote=quote: solve(quote))
    assert_rejection(RootNotBracketedError, lambda: solve(10))
    late = market(100, END)
    assert_rejection(
        InvalidInputError,
        lambda: implied_coupon(
            engine,
            note,
            late,
            math.nan,
            quote_convention="preserve_maturity_coupon",
        ),
    )
    assert_rejection(
        UnsupportedOperationError,
        lambda: implied_coupon(
            engine,
            note,
            late,
            1,
            quote_convention="preserve_maturity_coupon",
        ),
    )
    curve = RateTermStructure(
        reference_time=START,
        times=[END, END + (END - START)],
        factors=[0.99, (0.99) * 0.5],
    )
    curved = context.replace(
        model_parameters=context.model_parameters.replace(risk_free_rate=curve)
    )
    assert_rejection(
        InvalidInputError,
        lambda: implied_coupon(
            engine,
            note,
            curved,
            math.nan,
            quote_convention="preserve_maturity_coupon",
        ),
    )
    assert_rejection(
        UnsupportedOperationError,
        lambda: implied_coupon(
            engine,
            note,
            curved,
            1,
            quote_convention="preserve_maturity_coupon",
        ),
    )


def test_no_exposure_current_and_past_events_and_ternary_validation():
    engine = QuadratureAutocallableEngine()
    known = binary(
        barrier_state="no_event",
        autocall_observations=SnowballObservation.from_columns(
            [datetime(2025, 2, 3), END],
            [110, 110],
            knock_out_coupon_rates=[0.08, 0.08],
        ),
    )
    context = market(100, END)
    quote = engine.price(known, context)
    assert_rejection(
        UnsupportedOperationError,
        lambda: implied_coupon(
            engine,
            known,
            context,
            quote,
            quote_convention="preserve_maturity_coupon",
        ),
    )
    assert implied_coupon(
        engine,
        known,
        context,
        quote,
        quote_convention="shift_maturity_coupon",
    )["first_observation_coupon"] == pytest.approx(0.08, rel=0, abs=1e-8)
    assert implied_coupon(
        engine,
        known,
        market(110, END),
        1 + 0.18 * 90 / 365,
        quote_convention="preserve_maturity_coupon",
    )["first_observation_coupon"] == pytest.approx(0.18, rel=0, abs=1e-8)
    for note, kwargs in (
        (
            snowball(barrier_state="no_event"),
            {"quote_convention": "shift_maturity_coupon"},
        ),
        (
            phoenix(
                knock_out_observations=[
                    KnockOutObservation(at, level)
                    for at, level in zip([END], [110], strict=True)
                ],
                coupon_observations=[
                    CouponObservation(at, level)
                    for at, level in zip([END], [90], strict=True)
                ],
            ),
            {},
        ),
    ):
        assert_rejection(
            UnsupportedOperationError,
            lambda note=note, kwargs=kwargs: implied_coupon(
                engine,
                note,
                market(70, END),
                engine.price(note, market(70, END)),
                **kwargs,
            ),
        )
    ternary = instruments.TernarySnowballOption(
        calendar=TradingCalendar.weekdays(),
        maturity_coupon_rate=0.06,
        minimum_coupon_rate=0.02,
        knock_in_level=80,
        knock_in_observation=KnockInObservation.at_expiry(),
        effective_time=START,
        expiry_time=END,
        autocall_observations=known.autocall_observations,
        barrier_state="no_event",
    )
    coupon = implied_coupon(
        engine,
        ternary,
        market(),
        engine.price(ternary, market()),
        quote_convention="shift_maturity_coupon",
    )
    assert coupon["first_observation_coupon"] == pytest.approx(
        ternary.autocall_observations[0].coupon_rate, rel=0, abs=1e-7
    )
    for note in (
        known,
        snowball(
            barrier_state="no_event", autocall_observations=known.autocall_observations
        ),
        ternary,
        phoenix(),
    ):
        settled = note.replace(
            barrier_state="knocked_out",
        )
        kwargs = (
            {}
            if isinstance(note, PhoenixOption)
            else {"quote_convention": "preserve_maturity_coupon"}
        )
        assert_rejection(
            UnsupportedOperationError,
            lambda settled=settled, kwargs=kwargs: implied_coupon(
                engine,
                settled,
                market(100, END),
                0,
                **kwargs,
            ),
        )


def test_strict_protocols_and_concurrent_solves():
    engine, note, context = QuadratureAutocallableEngine(), binary(), market()

    def solve(**settings):
        return implied_coupon(engine, note, context, 1, **settings)

    for value in (True, "0.1", 1j, None):
        for field in (
            "lower_bound",
            "upper_bound",
            "price_tolerance",
            "parameter_tolerance",
        ):
            with pytest.raises(TypeError):
                solve(quote_convention="preserve_maturity_coupon", **{field: value})
        with pytest.raises(TypeError):
            implied_coupon(
                engine,
                note,
                context,
                value,
                quote_convention="preserve_maturity_coupon",
            )
    for value in (True, 1.5, 1.0, None):
        with pytest.raises(TypeError):
            solve(quote_convention="preserve_maturity_coupon", max_iterations=value)
    for value in (2**31, -(2**31) - 1):
        with pytest.raises(OverflowError):
            solve(quote_convention="preserve_maturity_coupon", max_iterations=value)
    for kwargs in (
        {},
        {"quote_convention": Ellipsis},
        {"quote_convention": None},
        {"quote_convention": True},
        {"quote_convention": "preserve_maturity_coupon", "unknown": 1},
    ):
        with pytest.raises(TypeError):
            solve(**kwargs)
    assert_rejection(ValueError, solve, quote_convention="unknown")
    with pytest.raises(TypeError):
        implied_coupon(
            engine,
            phoenix(),
            context,
            1,
            quote_convention="preserve_maturity_coupon",
        )
    with pytest.raises(TypeError):
        implied_coupon(
            object(),
            note,
            context,
            1,
            quote_convention="preserve_maturity_coupon",
        )
    with pytest.raises(TypeError):
        implied_coupon(
            engine,
            object(),
            context,
            1,
            quote_convention="preserve_maturity_coupon",
        )
    quote = engine.price(binary(0.18), context)

    def recover(_):
        return implied_coupon(
            engine,
            note,
            context,
            quote,
            quote_convention="preserve_maturity_coupon",
        )

    with ThreadPoolExecutor(max_workers=2) as pool:
        for coupon in pool.map(recover, range(4)):
            assert coupon["first_observation_coupon"] == pytest.approx(
                0.18, rel=0, abs=1e-8
            )
