"""Greek method metadata for deterministic and terminal finite-difference pricing."""

from datetime import datetime, timedelta

from kiyosi import instruments as ins
from kiyosi import pricing
from kiyosi.market import (
    BlackScholesMertonParameters,
    LocalVolatilityParameters,
    LocalVolatilitySurface,
    PricingContext,
    TradingCalendar,
)
from test_support_matrix import HESTON_ENGINES, terminal_cases


def test_finite_difference_greek_method_uses_numerical_path_without_remaining_variance():
    friday = datetime(2025, 1, 3, 12)
    saturday = friday + timedelta(days=1)
    option = ins.EuropeanOption(
        option_type="call",
        strike=100,
        effective_time=friday,
        expiry_time=friday + timedelta(days=2),
    )
    context = PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0.02,
            dividend_yield=0.01,
            volatility=0.2,
            variance_time_convention="business",
            calendar=TradingCalendar.weekdays(),
        ),
        spot_price=125,
        valuation_time=friday,
    )
    engine = pricing.FiniteDifferenceVanillaEngine()
    assert engine.greek_method(option, context).name == "mixed"
    weekend = context.replace(valuation_time=saturday)
    assert engine.greek_method(option, weekend).name == "numerical"


def test_closed_local_volatility_greek_method_reports_only_numerical_spot_controls():
    friday = datetime(2025, 1, 3, 12)
    saturday = friday + timedelta(days=1)
    expiry = friday + timedelta(days=2)
    option = ins.EuropeanOption(
        option_type="call", strike=100, effective_time=friday, expiry_time=expiry
    )
    context = PricingContext(
        model_parameters=LocalVolatilityParameters(
            risk_free_rate=0.02,
            dividend_yield=0.01,
            surface=LocalVolatilitySurface(
                times=[friday, expiry], spots=[90, 110], values=[[0.2, 0.2]] * 2
            ),
            variance_time_convention="business",
            calendar=TradingCalendar.weekdays(),
        ),
        spot_price=110,
        valuation_time=friday,
    )
    engine = pricing.FiniteDifferenceVanillaEngine()
    assert engine.greek_method(option, context).name == "native_with_spot_control"
    method = engine.greek_method(option, context.replace(valuation_time=saturday))
    assert method.name == "numerical_with_spot_control"
    assert method.active_controls == ("spot_shift",)


def test_finite_difference_greek_methods_follow_deterministic_and_expiry_paths(
    subtests,
):
    model = BlackScholesMertonParameters(
        risk_free_rate=0, dividend_yield=0, volatility=0
    )
    for option, engines, _ in terminal_cases():
        for name in engines:
            if not name.startswith("FiniteDifference") or name in HESTON_ENGINES:
                continue
            valuation = option.effective_time
            if isinstance(option, ins.Accumulator):
                valuation += timedelta(days=1)
            context = PricingContext(
                model_parameters=model,
                spot_price=105,
                valuation_time=valuation,
            )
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
