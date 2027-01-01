"""Live QuantLib comparisons and reference fixture validation."""

import copy
import json
import math
from datetime import datetime, time
from pathlib import Path
from tempfile import TemporaryDirectory

import pytest
import QuantLib as ql
from kiyosi import instruments, pricing
from kiyosi.instruments import (
    CouponObservation,
    EuropeanOption,
    KnockInObservation,
    KnockOutObservation,
    SnowballObservation,
)
from kiyosi.market import TradingCalendar
from kiyosi.pricing import numerical_greeks
from price_differences import price_differences
from quantlib_reference import digital, oracle, structured
from test_binomial import market


def test_structured_portfolios_match_direct_payoffs():
    structured.check_portfolios()


def test_autocallable_terminal_prices_match_quantlib_portfolios(subtests):
    engine = pricing.QuadratureAutocallableEngine()
    for name, kind, inputs in structured.scenarios():
        if kind not in structured.INSTRUMENTS:
            continue
        with subtests.test(scenario=name):
            start, end, valuation = (
                datetime.fromisoformat(inputs[key])
                for key in ("effective_time", "expiry_time", "valuation")
            )
            level = inputs["knock_out_level"]
            fields = {
                "calendar": TradingCalendar.weekdays(),
                "effective_time": start,
                "expiry_time": end,
                "barrier_state": inputs["history"],
                "principal_redemption_ratio": inputs["principal_redemption_ratio"],
            }
            if kind != "BinarySnowballOption":
                fields["knock_in_level"] = inputs["knock_in_level"]
                fields["knock_in_observation"] = (
                    KnockInObservation.every_trading_day(time())
                    if inputs["knock_in_mode"] == "every_trading_day"
                    else KnockInObservation.at_expiry()
                )
            if kind in ("SnowballOption", "PhoenixOption"):
                fields.update(
                    initial_spot=inputs["initial_spot"],
                    lower_strike=inputs["lower_strike"],
                    upper_strike=inputs["upper_strike"],
                )
            if kind == "PhoenixOption":
                fields.update(
                    coupon_per_period=inputs["coupon_per_period"],
                    knock_out_observations=[KnockOutObservation(end, level)],
                    coupon_observations=[
                        CouponObservation(end, inputs["coupon_barrier_level"])
                    ],
                )
            else:
                fields.update(
                    maturity_coupon_rate=inputs["maturity_coupon_rate"],
                    autocall_observations=[
                        SnowballObservation(
                            end, level, coupon_rate=inputs["coupon_rate"]
                        )
                    ],
                )
            if kind == "TernarySnowballOption":
                fields["minimum_coupon_rate"] = inputs["minimum_coupon_rate"]

            note = getattr(instruments, kind)(**fields)
            context = market(
                inputs["spot"],
                inputs["rate"],
                inputs["dividend"],
                inputs["volatility"],
                valuation,
            )
            assert engine.price(note, context) == pytest.approx(
                structured.price(kind, inputs), rel=0, abs=1e-10
            )


def test_fixture_defaults_and_overrides_are_expanded():
    config = oracle.load_fixture("scenarios.json")
    first = config["scenarios"][0]
    assert first["inputs"]["strike"] == 100
    assert first["inputs"]["spot"] == 80
    assert first["tolerances"]["price"] == 1e-10
    assert first["numerical_tolerances"]["delta"] == 1e-6

    profiles = oracle.load_fixture("numerical_engines.json")["profiles"]
    profile = next(
        p for p in profiles if p["engine"] == "FiniteDifferenceVanillaEngine"
    )
    assert profile["shifts"]["spot_shift"] == 4
    assert profile["tolerances"]["price"] == 0.03
    assert profile["tolerances"]["gamma"] == 0.0003

    first["inputs"]["strike"] = 200
    first["tolerances"]["price"] = 1
    assert config["defaults"]["inputs"]["strike"] == 100
    assert config["scenarios"][1]["inputs"]["strike"] == 100
    assert config["scenarios"][1]["tolerances"]["price"] == 1e-10
    assert (
        oracle.load_fixture("scenarios.json")["scenarios"][0]["inputs"]["strike"] == 100
    )


def test_reference_profiles_cover_expected_engines(subtests):
    numerical = {
        "QuadratureVanillaEngine",
        "CoxRossRubinsteinVanillaEngine",
        "FiniteDifferenceVanillaEngine",
        "MonteCarloVanillaEngine",
    }
    for name, expected in (
        ("numerical_engines.json", numerical),
        ("american.json", numerical | {"BjerksundStenslandVanillaEngine"}),
        (
            "digital.json",
            {
                "AnalyticDigitalEngine",
                "QuadratureDigitalEngine",
                "FiniteDifferenceDigitalEngine",
            },
        ),
    ):
        profiles = oracle.load_fixture(name)["profiles"]
        with subtests.test(fixture=name):
            assert sorted([p["engine"] for p in profiles]) == sorted(expected)
            for profile in profiles:
                engine = getattr(pricing, profile["engine"])(**profile["settings"])
                for field, value in profile["settings"].items():
                    assert getattr(engine, field) == value


@pytest.mark.parametrize(
    "identifier", ["ql-digital-cash-call-100-365d", "ql-digital-asset-put-100-1d"]
)
def test_digital_engines_match_live_quantlib(identifier, subtests):
    oracle.require_version()
    config = oracle.load_fixture("digital.json")
    inputs = dict(digital.scenarios(config))[identifier]
    kind = getattr(instruments, digital.INSTRUMENTS[inputs["payoff"]])
    option = kind(
        option_type=inputs["option"],
        strike=inputs["strike"],
        effective_time=datetime.fromisoformat(inputs["effective_time"]),
        expiry_time=datetime.fromisoformat(inputs["expiry_time"]),
        **({"payout": inputs["payout"]} if inputs["payoff"] == "cash" else {}),
    )
    context = market(
        inputs["spot"],
        inputs["rate"],
        inputs["dividend"],
        inputs["volatility"],
        datetime.fromisoformat(inputs["valuation"]),
    )
    with ql.SavedSettings():
        reference, uncertainty = oracle.reference(inputs, digital.STABILITY)
    # Whole-day time stencils reach expiry for the one-day put.
    boundary = (option.expiry_time - context.valuation_time).days <= 2
    names = ["delta", "gamma"] if boundary else sorted(reference.keys() - {"price"})

    def check(result, measures, budgets):
        for name in measures:
            with subtests.test(measure=name):
                assert getattr(result, name) == pytest.approx(
                    reference[name],
                    rel=0,
                    abs=budgets[name] + uncertainty[f"uncertainty_{name}"],
                )

    for profile in config["profiles"]:
        name = profile["engine"]
        settings = profile["settings"]
        if boundary:
            settings = settings | profile["boundary_settings"]
        engine = getattr(pricing, name)(**settings)
        budgets = profile["numerical_tolerances"]
        with subtests.test(engine=name):
            if name == "QuadratureDigitalEngine":
                shifts = dict(profile["shifts"])
                if boundary:
                    shifts["spot_shift"] = 0.001
                result = numerical_greeks(engine, option, context, names, **shifts)
                assert pricing.QuadratureDigitalEngine().price(
                    option, context
                ) == pytest.approx(reference["price"], rel=0, abs=1e-7)
            else:
                result = engine.price_with_greeks(option, context, names)
            if name == "AnalyticDigitalEngine":
                if not boundary:
                    for bump in (0.01, 0.02):
                        with subtests.test(bump=bump):
                            numeric = price_differences(
                                engine, option, context, names, spot_shift=bump
                            )
                            check(numeric, names, budgets)
                budgets = profile["tolerances"]
            check(result, ["price", *names], budgets)


def test_european_engines_match_live_quantlib(subtests):
    oracle.require_version()
    scenario = next(
        row
        for row in oracle.load_fixture("scenarios.json")["scenarios"]
        if row["case_id"] == "ql-european-call-100-365d"
    )
    inputs = scenario["inputs"]
    option = EuropeanOption(
        option_type=inputs["option"],
        strike=inputs["strike"],
        effective_time=datetime.fromisoformat(inputs["effective_time"]),
        expiry_time=datetime.fromisoformat(inputs["expiry_time"]),
    )
    context = market(
        inputs["spot"],
        inputs["rate"],
        inputs["dividend"],
        inputs["volatility"],
        datetime.fromisoformat(inputs["valuation"]),
    )
    with ql.SavedSettings():
        reference, uncertainty = oracle.reference(inputs)
    names = sorted(reference.keys() - {"price"})

    for profile in oracle.load_fixture("numerical_engines.json")["profiles"]:
        name = profile["engine"]
        settings = profile["settings"]
        if name == "MonteCarloVanillaEngine":
            settings = settings | {"max_active_workers": 4}
        engine = getattr(pricing, name)(**settings)
        shifts = profile["shifts"]
        with subtests.test(engine=name, case=scenario["case_id"]):
            if name in (
                "FiniteDifferenceVanillaEngine",
                "CoxRossRubinsteinVanillaEngine",
            ):
                result = engine.price_with_greeks(option, context, names)
                budgets = profile["numerical_tolerances"] | {
                    greek: profile["tolerances"][greek]
                    for greek in ("price", "delta", "gamma")
                }
            else:
                result = numerical_greeks(engine, option, context, names, **shifts)
                budgets = profile["numerical_tolerances"]
            vega = (
                numerical_greeks(engine, option, context, "vega", **shifts).vega
                if name == "CoxRossRubinsteinVanillaEngine"
                else result.vega
            )
            for measure, expected in reference.items():
                with subtests.test(measure=measure):
                    actual = vega if measure == "vega" else getattr(result, measure)
                    assert actual == pytest.approx(
                        expected,
                        rel=0,
                        abs=budgets[measure] + uncertainty[f"uncertainty_{measure}"],
                    )


def test_loader_rejects_invalid_budgets(subtests):
    profile = oracle.load_fixture("numerical_engines.json")["profiles"][0]
    profile.pop("shifts")
    with TemporaryDirectory() as directory:
        path = Path(directory) / "profiles.json"
        for field in ("tolerances", "numerical_tolerances"):
            for value in (-1, math.nan, math.inf, True, None):
                invalid = copy.deepcopy(profile)
                if value is None:
                    del invalid[field]["price"]
                    diagnostic = f"all measure {field} required"
                else:
                    invalid[field]["price"] = value
                    diagnostic = f"invalid {field}"
                path.write_text(json.dumps({"profiles": [invalid]}), encoding="utf-8")
                with (
                    subtests.test(field=field, value=value),
                    pytest.raises(ValueError, match=f"^{diagnostic}$"),
                ):
                    oracle.load_fixture(path)


def test_loader_rejects_empty_or_duplicate_scenarios(subtests):
    with TemporaryDirectory() as directory:
        path = Path(directory) / "scenarios.json"
        for rows, diagnostic in (
            ([], "no scenarios"),
            (
                [{"case_id": "same"}, {"case_id": "same"}],
                "duplicate scenario identifier",
            ),
        ):
            path.write_text(json.dumps({"scenarios": rows}), encoding="utf-8")
            with (
                subtests.test(case=diagnostic),
                pytest.raises(ValueError, match=f"^{diagnostic}$"),
            ):
                oracle.load_fixture(path)
