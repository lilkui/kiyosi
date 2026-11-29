"""Sampling uncertainty follows the same contracts across Monte Carlo products."""

from datetime import datetime, time, timedelta

import pytest
from kiyosi import InvalidInputError
from kiyosi import instruments as i
from kiyosi import market as m
from kiyosi import pricing as p

START, END = datetime(2025, 1, 2), datetime(2026, 1, 2)
LIFE = {"effective_time": START, "expiry_time": END}


def contracts():
    vanilla = {"option_type": "call", "strike": 100, **LIFE}
    return (
        (
            "cash",
            p.MonteCarloDigitalEngine,
            i.CashOrNothingOption(payout=10, **vanilla),
        ),
        ("asset", p.MonteCarloDigitalEngine, i.AssetOrNothingOption(**vanilla)),
        (
            "geometric",
            p.MonteCarloAsianEngine,
            i.GeometricAveragePriceOption(averaging_start_time=START, **vanilla),
        ),
        (
            "arithmetic",
            p.MonteCarloAsianEngine,
            i.ArithmeticAveragePriceOption(averaging_start_time=START, **vanilla),
        ),
        (
            "barrier",
            p.MonteCarloBarrierEngine,
            i.BarrierOption(barrier_type="up_and_out", barrier_level=120, **vanilla),
        ),
        (
            "double",
            p.MonteCarloBarrierEngine,
            i.DoubleBarrierOption(
                barrier_type="knock_out", lower_barrier=80, upper_barrier=120, **vanilla
            ),
        ),
    )


def context():
    return m.PricingContext(
        model_parameters=m.BlackScholesMertonParameters(
            risk_free_rate=0.05, dividend_yield=0.02, volatility=0.2
        ),
        spot_price=100,
        valuation_time=START,
    )


def engine(factory, **changes):
    settings = {"path_count": 4096, "seed": 42, "max_active_workers": 1, **changes}
    if factory is p.MonteCarloAsianEngine:
        settings["step_count"] = 8
    return factory(**settings)


def seed_cases():
    return (
        *contracts(),
        (
            "vanilla",
            p.MonteCarloVanillaEngine,
            i.EuropeanOption(option_type="call", strike=100, **LIFE),
        ),
        (
            "snowball",
            p.MonteCarloAutocallableEngine,
            i.SnowballOption.standard(
                coupon_rate=0.1,
                initial_spot=100,
                knock_in_level=80,
                knock_out_level=110,
                autocall_times=[END],
                knock_in_observation_clock_time=time(),
                **LIFE,
            ),
        ),
        (
            "accumulator",
            p.MonteCarloAccumulatorEngine,
            i.Accumulator(
                strike=100,
                knock_out_level=120,
                daily_quantity=1,
                acceleration_factor=2,
                observation_clock_time=time(),
                **LIFE,
            ),
        ),
    )


def test_scalar_seeds_replay_all_products_without_mutating_engines(subtests):
    snapshot = context()
    cases = (
        *seed_cases(),
        (
            "american",
            p.MonteCarloVanillaEngine,
            i.AmericanOption(option_type="put", strike=100, **LIFE),
        ),
    )
    deterministic = snapshot.replace(
        model_parameters=snapshot.model_parameters.replace(volatility=0)
    )
    for name, factory, option in cases:
        for sampling in ("pseudo_random", "sobol"):
            for configured in (None, 2**64 - 1):
                with subtests.test(product=name, sampling=sampling, seed=configured):
                    sampler = engine(
                        factory, path_count=32, seed=configured, sampling=sampling
                    )
                    value, seed = sampler.price_with_seed(option, snapshot)
                    assert seed is not None
                    if configured is not None:
                        assert seed == configured
                    assert sampler.seed == configured
                    replay = sampler.replace(seed=seed, max_active_workers=4)
                    assert replay.price(option, snapshot) == value
                    assert replay.price_with_seed(option, snapshot) == ((value, seed))
                    assert sampler.price_with_seed(option, deterministic) == (
                        (sampler.price(option, deterministic), None)
                    )
                    with pytest.raises(InvalidInputError):
                        sampler.price_with_seed(
                            option,
                            snapshot.replace(valuation_time=END + timedelta(days=1)),
                        )


def test_greek_seeds_replay_native_and_numerical_results(subtests):
    snapshot = context()
    cases = (
        *seed_cases(),
        (
            "american",
            p.MonteCarloVanillaEngine,
            i.AmericanOption(option_type="put", strike=100, **LIFE),
        ),
    )
    for name, factory, option in cases:
        sampler = engine(factory, path_count=32, seed=None)
        for numerical in (False, True):
            with subtests.test(product=name, numerical=numerical):
                calculate = (
                    (
                        lambda e, option=option: p.numerical_greeks(
                            e, option, snapshot, "delta"
                        )
                    )
                    if numerical
                    else (
                        lambda e, option=option: e.price_with_greeks(
                            option, snapshot, "delta"
                        )
                    )
                )
                result = calculate(sampler)
                assert result.seed is not None
                assert sampler.seed is None
                assert calculate(sampler.replace(seed=result.seed)) == result
                assert (
                    sampler.replace(seed=result.seed).price(option, snapshot)
                    == result.price
                )
        deterministic = snapshot.replace(
            model_parameters=snapshot.model_parameters.replace(volatility=0)
        )
        assert sampler.price_with_greeks(option, deterministic, "delta").seed is None


def test_reported_seeds_replay_unseeded_and_configured_estimates(subtests):
    cases = seed_cases()
    snapshot = context()
    deterministic = snapshot.replace(
        model_parameters=snapshot.model_parameters.replace(volatility=0)
    )
    for name, factory, option in cases:
        for sampling in ("pseudo_random", "sobol"):
            for configured in (None, 2**64 - 1):
                with subtests.test(product=name, sampling=sampling, seed=configured):
                    sampler = engine(
                        factory,
                        path_count=256,
                        seed=configured,
                        sampling=sampling,
                        antithetic=True,
                    )
                    estimate = sampler.price_with_statistics(option, snapshot)
                    assert estimate.seed is not None
                    assert estimate.seed >= 0
                    assert estimate.seed <= 2**64 - 1
                    if configured is not None:
                        assert estimate.seed == configured
                    assert sampler.seed == configured
                    replay = engine(
                        factory,
                        path_count=256,
                        seed=estimate.seed,
                        sampling=sampling,
                        antithetic=True,
                        max_active_workers=4,
                    )
                    assert replay.price_with_statistics(option, snapshot) == estimate
                    assert replay.price(option, snapshot) == estimate.price
                    assert (
                        sampler.price_with_statistics(option, deterministic).seed
                        is None
                    )


def test_statistics_preserve_prices_and_uncertainty_across_products_and_threads(
    subtests,
):
    snapshot = context()
    for name, factory, option in contracts():
        for antithetic in (False, True):
            with subtests.test(product=name, antithetic=antithetic):
                serial = engine(factory, antithetic=antithetic)
                estimate = serial.price_with_statistics(option, snapshot)
                assert estimate.price == serial.price(option, snapshot)
                assert estimate.standard_error > 0
                assert estimate.uncertainty_status == "available"
                lower, upper = estimate.confidence_interval
                assert lower < estimate.price
                assert estimate.price < upper
                parallel = engine(factory, max_active_workers=4, antithetic=antithetic)
                other = parallel.price_with_statistics(option, snapshot)
                assert other.price == estimate.price
                assert other.standard_error == estimate.standard_error
                assert other.confidence_interval == estimate.confidence_interval


def test_terminal_statistics_report_known_values(subtests):
    snapshot = context().replace(spot_price=110, valuation_time=END)
    for name, factory, original in contracts():
        if name in ("barrier", "double"):
            option = original.replace(
                touch_state="untouched",
            )
        elif name in ("geometric", "arithmetic"):
            option = original.replace(
                realized_average=110,
            )
        else:
            option = original
        expected_price = 110 if name == "asset" else 10
        for sampling in ("pseudo_random", "sobol"):
            with subtests.test(product=name, sampling=sampling):
                estimate = engine(
                    factory, path_count=1, sampling=sampling
                ).price_with_statistics(option, snapshot)
                assert estimate.price == expected_price
                if sampling == "sobol":
                    assert estimate.standard_error is None
                    assert estimate.confidence_interval is None
                else:
                    assert estimate.standard_error == 0
                    assert estimate.confidence_interval == (
                        (expected_price, expected_price)
                    )
