"""Greek method metadata for deterministic and terminal finite-difference pricing."""

from datetime import timedelta

from kiyosi import instruments as ins
from kiyosi import pricing
from kiyosi.market import BlackScholesMertonParameters, PricingContext
from test_support_matrix import HESTON_ENGINES, terminal_cases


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
