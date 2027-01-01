"""Constructor contracts shared by engines in each pricing family."""

import math
import numbers
from fractions import Fraction
from typing import get_args

import pytest
from kiyosi import InvalidInputError, pricing
from support.assertions import assert_rejection


def test_engine_setting_literals_match_public_choices():
    assert get_args(pricing.FiniteDifferenceScheme) == (
        "explicit_euler",
        "implicit_euler",
        "crank_nicolson",
        "rannacher",
    )
    assert get_args(pricing.MonteCarloSampling) == ("pseudo_random", "sobol")


def assert_invalid_setting(factory, field, value):
    with pytest.raises(InvalidInputError, match=field) as error:
        factory(**{field: value})
    assert type(error.value) is InvalidInputError


@pytest.mark.parametrize(
    "factory",
    (
        pricing.QuadratureAccumulatorEngine,
        pricing.QuadratureAutocallableEngine,
        pricing.QuadratureBarrierEngine,
        pricing.QuadratureDigitalEngine,
        pricing.QuadratureVanillaEngine,
    ),
)
def test_quadrature_settings(factory, subtests):
    engine = factory()
    assert engine.asset_step_count == 512
    assert engine.integration_standard_deviations == 8
    counts = ["asset_step_count"]
    settings = "asset_step_count=512"
    if factory is pricing.QuadratureVanillaEngine:
        assert engine.time_step_count == 200
        counts.append("time_step_count")
        settings += ", time_step_count=200"
    assert repr(engine) == (
        f"{factory.__name__}({settings}, integration_standard_deviations=8.0)"
    )
    for field in counts:
        with pytest.raises(AttributeError):
            setattr(engine, field, 1024)
        for value in (True, 4.5, "512", None):
            with subtests.test(field=field, value=value), pytest.raises(TypeError):
                factory(**{field: value})
        for value in (2**31, 2**100):
            with pytest.raises(OverflowError):
                factory(**{field: value})
        assert_invalid_setting(factory, field, 3 if field == "asset_step_count" else 0)
    for value in (True, "8", None, 1j):
        with pytest.raises(TypeError):
            factory(integration_standard_deviations=value)
    for value in (0, -1, math.inf, math.nan):
        with subtests.test(value=value):
            assert_invalid_setting(factory, "integration_standard_deviations", value)


def test_barrier_quadrature_accepts_index_protocol_with_or_without_registration():
    class Index:
        def __index__(self):
            return 513

    factory = pricing.QuadratureBarrierEngine
    assert factory(asset_step_count=Index()).asset_step_count == 513
    numbers.Integral.register(Index)
    assert factory(asset_step_count=Index()).asset_step_count == 513


@pytest.mark.parametrize(
    "factory",
    (
        pricing.FiniteDifferenceAccumulatorEngine,
        pricing.FiniteDifferenceAutocallableEngine,
        pricing.FiniteDifferenceBarrierEngine,
        pricing.FiniteDifferenceBinaryBarrierEngine,
        pricing.FiniteDifferenceDigitalEngine,
        pricing.FiniteDifferenceDoubleBarrierEngine,
        pricing.FiniteDifferenceVanillaEngine,
    ),
)
def test_finite_difference_settings(factory, subtests):
    @numbers.Integral.register
    class Index:
        def __index__(self):
            return 17

    assert factory.__name__ in pricing.__all__
    engine = factory()
    assert engine.asset_step_count == 800
    assert engine.time_step_count == 400
    assert engine.scheme == "rannacher"
    assert engine.asset_upper_boundary is None
    assert factory(asset_step_count=Index()).asset_step_count == 17
    for field, minimum, large in (
        ("asset_step_count", 3, 10_001),
        ("time_step_count", 1, 100_001),
    ):
        for count in (minimum, large, 1_000_000):
            assert getattr(factory(**{field: count}), field) == count
        for bad in range(-1, minimum):
            with subtests.test(field=field, value=bad):
                assert_invalid_setting(factory, field, bad)
        assert_rejection(InvalidInputError, factory, **{field: 2**31 - 1})
        for bad in (True, False, 1.0, 1.5, "3", None):
            with pytest.raises(TypeError):
                factory(**{field: bad})
        for bad in (2**31, -(2**31) - 1):
            with pytest.raises(OverflowError):
                factory(**{field: bad})
    for bad in (0, -1, math.nan, math.inf):
        assert_invalid_setting(factory, "asset_upper_boundary", bad)
    for bad in (True, "400", object()):
        with pytest.raises(TypeError):
            factory(asset_upper_boundary=bad)
    with pytest.raises(OverflowError):
        factory(asset_upper_boundary=10**400)
    with pytest.raises(TypeError):
        factory(asset_step_count=0, asset_upper_boundary=True)
    for bad in (None, 0, True):
        with pytest.raises(TypeError):
            factory(scheme=bad)
    assert_rejection(ValueError, factory, scheme="CrankNicolson")
    for choice in get_args(pricing.FiniteDifferenceScheme):
        assert factory(scheme=choice).scheme == choice
    for name in (
        "asset_step_count",
        "time_step_count",
        "scheme",
        "asset_upper_boundary",
    ):
        with pytest.raises(AttributeError):
            setattr(engine, name, 1)


MONTE_CARLO_ENGINES = (
    pricing.MonteCarloAccumulatorEngine,
    pricing.MonteCarloAsianEngine,
    pricing.MonteCarloAutocallableEngine,
    pricing.MonteCarloBarrierEngine,
    pricing.MonteCarloDigitalEngine,
    pricing.MonteCarloVanillaEngine,
)


@pytest.mark.parametrize("factory", MONTE_CARLO_ENGINES)
def test_monte_carlo_counts_and_seed(factory, subtests):
    assert factory.__name__ in pricing.__all__
    engine = factory()
    assert engine.path_count == 131_072
    assert engine.seed is None
    assert engine.max_active_workers == 0
    invalid = {"path_count": (0, -1, 10_000_001), "max_active_workers": (-1,)}
    if factory in (pricing.MonteCarloAsianEngine, pricing.MonteCarloVanillaEngine):
        assert engine.step_count == 50
        minimum = 2 if factory is pricing.MonteCarloAsianEngine else 1
        assert factory(step_count=minimum).step_count == minimum
        invalid["step_count"] = (minimum - 1, 10_001)
    for field, values in invalid.items():
        for value in values:
            assert_invalid_setting(factory, field, value)
    for field in (*invalid, "seed"):
        with pytest.raises(AttributeError):
            setattr(engine, field, 42)
        for value in (True, False, 1.5, 2.0, Fraction(2, 1), "2", object(), None):
            if field == "seed" and value is None:
                continue
            with subtests.test(field=field, value=value), pytest.raises(TypeError):
                factory(**{field: value})
        for value in (-(2**64), 2**64):
            with pytest.raises(OverflowError):
                factory(**{field: value})
    with pytest.raises(OverflowError):
        factory(seed=-1)
    for seed in (0, 2**64 - 1):
        assert factory(seed=seed).seed == seed


@pytest.mark.parametrize("factory", MONTE_CARLO_ENGINES)
def test_monte_carlo_sampling_and_antithetic_flags(factory, subtests):
    default = factory()
    assert default.sampling == "pseudo_random"
    assert default.antithetic is False
    for antithetic in (False, True):
        engine = factory(path_count=1024, sampling="sobol", antithetic=antithetic)
        assert engine.sampling == "sobol"
        assert engine.antithetic is antithetic
    for field in ("sampling", "antithetic"):
        with pytest.raises(AttributeError):
            setattr(default, field, getattr(default, field))
    for value in (True, 1, 1.0, b"sobol", None, []):
        with subtests.test(sampling=value), pytest.raises(TypeError):
            factory(sampling=value)
    for value in ("Sobol", "", "pseudo-random"):
        assert_rejection(ValueError, factory, sampling=value)
    assert_rejection(InvalidInputError, factory, path_count=31, sampling="sobol")
    bool_like = type(
        "bool_", (), {"__module__": "numpy", "__bool__": lambda self: True}
    )()
    for value in (0, 1, 1.0, "true", None, [], object(), bool_like):
        with subtests.test(antithetic=value), pytest.raises(TypeError):
            factory(antithetic=value)
    # Representation conversion precedes core validation.
    with pytest.raises(TypeError):
        factory(path_count=0, antithetic=1)


@pytest.mark.parametrize(
    "factory,default_steps",
    (
        (pricing.CoxRossRubinsteinVanillaEngine, 256),
        (pricing.CoxRossRubinsteinDigitalEngine, 257),
        (pricing.CoxRossRubinsteinBarrierEngine, 256),
    ),
)
def test_binomial_step_count(factory, default_steps):
    @numbers.Integral.register
    class Index:
        def __index__(self):
            return 17

    assert factory().step_count == default_steps
    assert factory(step_count=Index()).step_count == 17
    for count in (1, 1_000_000):
        engine = factory(step_count=count)
        assert engine.step_count == count
        with pytest.raises(AttributeError):
            engine.step_count = 5
    for count in (0, -1, 1_000_001):
        assert_invalid_setting(factory, "step_count", count)
    for count in (True, False, 1.0, 1.5, "1", None):
        with pytest.raises(TypeError):
            factory(step_count=count)
    for count in (2**31, -(2**31) - 1):
        with pytest.raises(OverflowError):
            factory(step_count=count)
