"""Asian Monte Carlo sampling contracts."""

import math
from datetime import datetime, timedelta
from itertools import repeat

import pytest
from kiyosi import (
    InvalidInputError,
    MissingHistoryError,
    NonConvergenceError,
    RootNotBracketedError,
    UnsupportedOperationError,
    pricing,
)
from kiyosi.instruments import (
    ArithmeticAveragePriceOption,
    GeometricAveragePriceOption,
)
from kiyosi.market import (
    BlackScholesMertonParameters,
    PricingContext,
)
from kiyosi.pricing import numerical_greeks
from support.assertions import assert_rejection

START, END = datetime(2025, 1, 1), datetime(2026, 1, 1)
KINDS = (ArithmeticAveragePriceOption, GeometricAveragePriceOption)


@pytest.mark.parametrize(
    ("sampling", "paths"), [("pseudo_random", 1025), ("sobol", 1024)]
)
def test_arithmetic_strike_batch_replays_scalar_prices(sampling, paths):
    quote = market(100, 0.2, valuation=START + timedelta(days=181))
    contract = option(ArithmeticAveragePriceOption, "put", strike=40, realized=104)
    strikes = [40, 105, *range(85, 117), 105]
    engine = pricing.MonteCarloAsianEngine(
        path_count=paths,
        step_count=16,
        seed=42,
        sampling=sampling,
        antithetic=True,
        max_active_workers=2,
    )
    prices = engine.price_strikes(contract, quote, strikes=iter(strikes))
    assert prices == tuple(
        engine.price(contract.replace(strike=k), quote) for k in strikes
    )
    assert prices[0] == 0 < prices[1] == prices[-1]
    assert engine.price_strikes(contract, quote, strikes=[]) == ()
    with pytest.raises(MissingHistoryError):
        engine.price_strikes(contract.replace(realized_average=None), quote, strikes=[])
    with pytest.raises(InvalidInputError, match="strike"):
        engine.price_strikes(contract, quote, strikes=[105, -1])
    with pytest.raises(TypeError):
        engine.price_strikes(contract, quote, strikes=[105, True])


def test_arithmetic_strike_batch_stops_reading_at_workspace_limit():
    limit = 1 << 24

    def strikes():
        yield from repeat(100.0, limit + 1)
        pytest.fail("read past the first strike exceeding the workspace limit")

    contract = option(ArithmeticAveragePriceOption)
    with pytest.raises(InvalidInputError, match="strike batch workspace"):
        pricing.MonteCarloAsianEngine().price_strikes(
            contract, market(), strikes=strikes()
        )


def market(spot=100, volatility=0.2, valuation=START, rate=0.04, dividend=0.01):
    return PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=rate, dividend_yield=dividend, volatility=volatility
        ),
        spot_price=spot,
        valuation_time=valuation,
    )


def option(kind, direction="call", strike=100, averaging=START, realized=None):
    return kind(
        option_type=direction,
        strike=strike,
        effective_time=START,
        averaging_start_time=averaging,
        expiry_time=END,
        realized_average=realized,
    )


def test_constructor_exports_defaults_and_representation_errors(subtests):
    cls = pricing.MonteCarloAsianEngine
    assert "MonteCarloAsianEngine" in pricing.__all__
    engine, vanilla = cls(), pricing.MonteCarloVanillaEngine()
    for name in (
        "path_count",
        "step_count",
        "seed",
        "max_active_workers",
        "sampling",
        "antithetic",
    ):
        assert getattr(engine, name) == getattr(vanilla, name)
    with pytest.raises(AttributeError):
        engine.seed = 5
    for name in ("path_count", "step_count", "max_active_workers", "seed"):
        for value in (True, 2.5):
            with subtests.test(name=name, value=value), pytest.raises(TypeError):
                cls(**{name: value})
        with subtests.test(name=name), pytest.raises(OverflowError):
            cls(**{name: 1 << 100})
    with pytest.raises(TypeError):
        cls(100)
    with pytest.raises(TypeError):
        cls(antithetic=1)
    for settings in (
        {"path_count": 0},
        {"step_count": 1},
        {"step_count": 10001},
        {"max_active_workers": -1},
        {"sampling": "sobol", "path_count": 100},
    ):
        assert_rejection(InvalidInputError, cls, **settings)


@pytest.mark.parametrize("seed", (7, 42, 103))
def test_geometric_independent_reference_and_arithmetic_published_convergence(seed):
    engine = pricing.MonteCarloAsianEngine(
        path_count=65536,
        step_count=64,
        seed=seed,
        sampling="sobol",
        antithetic=True,
    )
    assert engine.price(
        option(GeometricAveragePriceOption),
        market(),
    ) == pytest.approx(5.035867546515384, rel=0, abs=0.002)
    # Published Vecer continuous references, one year in matching ACT/365 time.
    for spot, expected in ((1.9, 0.193174), (2.0, 0.246416), (2.1, 0.306220)):
        context = market(spot, 0.5, rate=0.05, dividend=0)
        call = option(ArithmeticAveragePriceOption, strike=2)
        actual = engine.price(call, context)
        assert actual == pytest.approx(expected, rel=0, abs=0.001)
        coarse = pricing.MonteCarloAsianEngine(
            path_count=65536,
            step_count=2,
            seed=seed,
            sampling="sobol",
            antithetic=True,
        )
        assert abs(actual - expected) < abs(coarse.price(call, context) - expected)
        put = option(ArithmeticAveragePriceOption, "put", strike=2)
        parity = math.exp(-0.05) * (spot * math.expm1(0.05) / 0.05 - 2)
        assert actual - engine.price(put, context) == pytest.approx(
            parity, rel=0, abs=0.001
        )


@pytest.mark.parametrize("kind", KINDS)
@pytest.mark.parametrize("direction", ("call", "put"))
@pytest.mark.parametrize("window", (0, 1, 2))
def test_requested_greeks_forward_and_seasoned_fixed_history(kind, direction, window):
    engine = pricing.MonteCarloAsianEngine(
        path_count=65536, step_count=32, seed=42, sampling="sobol", antithetic=True
    )
    averaging = START + timedelta(days=120) if window == 1 else START
    valuation = START + timedelta(days=180) if window == 2 else START
    instrument = option(
        kind,
        direction,
        averaging=averaging,
        realized=105 if window == 2 else None,
    )
    context = market(valuation=valuation, rate=-0.02)
    result = engine.price_with_greeks(instrument, context, greeks="all")
    assert result.price == engine.price(instrument, context)
    for name in (
        "speed",
        "theta",
        "charm",
        "color",
        "vega",
        "vanna",
        "zomma",
        "rho",
    ):
        assert getattr(result, name) is None
    if kind is GeometricAveragePriceOption:
        expected = pricing.AnalyticGeometricAveragePriceEngine().price_with_greeks(
            instrument,
            context,
            greeks=["delta", "gamma"],
        )
        assert result.price == pytest.approx(expected.price, rel=0, abs=0.003)
        assert result.delta == pytest.approx(expected.delta, rel=0, abs=0.001)
        assert result.gamma == pytest.approx(expected.gamma, rel=0, abs=0.0005)
    else:
        for h in (0.05, 0.025):
            up = engine.price(
                instrument,
                market(100 + h, valuation=valuation, rate=-0.02),
            )
            down = engine.price(
                instrument,
                market(100 - h, valuation=valuation, rate=-0.02),
            )
            assert result.delta == pytest.approx(
                (up - down) / (2 * h), rel=0, abs=0.00002
            )
            assert result.gamma == pytest.approx(
                (up - 2 * result.price + down) / h**2, rel=0, abs=0.00002
            )
    selected = engine.price_with_greeks(instrument, context, greeks="gamma")
    assert selected.gamma == result.gamma
    assert selected.delta is None
    controlled = numerical_greeks(
        engine,
        instrument,
        context,
        "delta",
        spot_shift=0.1,
        volatility_shift=0.001,
        rate_shift=0.001,
        time_shift=timedelta(days=2),
    )
    assert controlled.price == result.price
    assert controlled.delta == pytest.approx(result.delta, rel=0, abs=0.00002)


def test_implied_volatility_recovery_and_affine_backend_independence():
    engine = pricing.MonteCarloAsianEngine(
        path_count=16384, step_count=16, seed=42, sampling="sobol"
    )
    for kind in KINDS:
        instrument = option(kind)
        observed = engine.price(instrument, market())
        solved = pricing.implied_volatility(
            engine,
            instrument,
            market(volatility=0.35),
            observed,
            lower_bound=0.0,
            upper_bound=4.0,
        )
        assert solved == pytest.approx(0.2, rel=0, abs=0.00001)
    settled = pricing.MonteCarloAsianEngine(path_count=1, seed=42)
    instrument = option(ArithmeticAveragePriceOption, strike=25, realized=100)
    context = market(valuation=START + timedelta(days=180))
    actual = settled.price_with_greeks(instrument, context, greeks="all")
    assert actual.price == pricing.TurnbullWakemanArithmeticAveragePriceEngine().price(
        instrument, context
    )
    assert actual.gamma == 0
    future = 185 / 365
    assert actual.delta == pytest.approx(
        math.exp(-0.04 * future) * math.expm1(0.03 * future) / 0.03,
        rel=0,
        abs=1e-12,
    )
    assert_rejection(
        UnsupportedOperationError,
        pricing.implied_volatility,
        settled,
        instrument,
        context,
        actual.price,
        lower_bound=0.0,
        upper_bound=4.0,
    )


def test_analysis_protocols_solver_failures_and_owned_results(subtests):
    engine = pricing.MonteCarloAsianEngine(path_count=1024, seed=42)
    for kind in KINDS:
        instrument, context = option(kind), market()
        quote = engine.price(instrument, context)
        for settings, exception in (
            ({}, TypeError),
            ({"greeks": "Delta"}, ValueError),
            ({"greeks": True}, TypeError),
            ({"greeks": "delta", "spot_shift": True}, TypeError),
            ({"greeks": "delta", "time_shift": 1.5}, TypeError),
            ({"greeks": "delta", "time_shift": 2**40}, TypeError),
        ):
            assert_rejection(
                exception, numerical_greeks, engine, instrument, context, **settings
            )
        for observed, settings, expected_error in (
            (-1, {}, RootNotBracketedError),
            (math.nan, {}, InvalidInputError),
            (quote, {"max_iterations": 0}, InvalidInputError),
            (
                quote,
                {
                    "lower_bound": 0.11,
                    "upper_bound": 0.23,
                    "max_iterations": 1,
                    "price_tolerance": 1e-15,
                    "parameter_tolerance": 1e-15,
                },
                NonConvergenceError,
            ),
        ):
            assert_rejection(
                expected_error,
                pricing.implied_volatility,
                engine,
                instrument,
                context,
                observed,
                **{"lower_bound": 0.0, "upper_bound": 4.0, **settings},
            )
        with pytest.raises(TypeError):
            pricing.implied_volatility(
                engine,
                instrument,
                context,
                quote,
                max_iterations=True,
                lower_bound=0.0,
                upper_bound=4.0,
            )
        assert engine.price(instrument, context) == quote
        assert engine.seed == 42
        unseeded = pricing.MonteCarloAsianEngine(path_count=4096, step_count=16)
        assert_rejection(
            InvalidInputError,
            pricing.implied_volatility,
            unseeded,
            instrument,
            context,
            quote,
            lower_bound=0.0,
            upper_bound=4.0,
        )
        replay = unseeded.with_resolved_seed()
        solved = pricing.implied_volatility(
            replay,
            instrument,
            context,
            replay.price(instrument, context),
            lower_bound=0.1,
            upper_bound=0.4,
        )
        assert solved == pytest.approx(0.2, rel=0, abs=1e-8)
        assert unseeded.seed is None
        result = engine.price_with_greeks(instrument, context, "delta")
        assert result.price == quote
        del instrument, context
        assert result.delta > 0
        with pytest.raises(AttributeError):
            result.delta = 0
    from kiyosi.instruments import EuropeanOption

    wrong = EuropeanOption(
        option_type="call", strike=100, effective_time=START, expiry_time=END
    )
    with pytest.raises(UnsupportedOperationError):
        engine.price(wrong, market())
    with pytest.raises(UnsupportedOperationError):
        pricing.implied_volatility(
            engine,
            wrong,
            market(),
            5,
            lower_bound=0.0,
            upper_bound=4.0,
        )
    for settings, exception in (
        ({"sampling": "Sobol"}, ValueError),
        ({"sampling": None}, TypeError),
    ):
        with subtests.test(settings=settings):
            assert_rejection(exception, pricing.MonteCarloAsianEngine, **settings)
