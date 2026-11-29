from concurrent.futures import ThreadPoolExecutor
from datetime import datetime

import pytest
from kiyosi import (
    InvalidInputError,
    pricing,
)
from kiyosi.instruments import ArithmeticAveragePriceOption, GeometricAveragePriceOption
from kiyosi.market import (
    BlackScholesMertonParameters,
    PricingContext,
)
from kiyosi.pricing import numerical_greeks


def test_vanna_survives_underflow_of_combined_stencil_scales(subtests):
    start, end = datetime(2025, 1, 1), datetime(2026, 1, 1)
    context = PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0, dividend_yield=0, volatility=1e-200
        ),
        spot_price=1e-200,
        valuation_time=start,
    )
    for kind, engine in (
        (
            GeometricAveragePriceOption,
            pricing.AnalyticGeometricAveragePriceEngine(),
        ),
        (
            ArithmeticAveragePriceOption,
            pricing.TurnbullWakemanArithmeticAveragePriceEngine(),
        ),
    ):
        with subtests.test(kind=kind):
            option = kind(
                option_type="call",
                strike=5e-201,
                effective_time=start,
                averaging_start_time=start,
                expiry_time=end,
            )
            result = numerical_greeks(
                engine,
                option,
                context,
                greeks="vanna",
                spot_shift=1e-201,
                volatility_shift=1e-201,
            )
            assert result.price == pytest.approx(5e-201, rel=0, abs=5e-213)
            assert result.vanna == 0


def test_concurrent_asian_delta_requests_preserve_results_and_errors(subtests):
    start, end = datetime(2025, 1, 1), datetime(2026, 1, 1)
    context = PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0.04, dividend_yield=0.01, volatility=0.2
        ),
        spot_price=100,
        valuation_time=start,
    )
    for kind, engine, expected_price, expected_delta in (
        (
            GeometricAveragePriceOption,
            pricing.AnalyticGeometricAveragePriceEngine(),
            5.035867546515384,
            0.5473455532045122,
        ),
        (
            ArithmeticAveragePriceOption,
            pricing.TurnbullWakemanArithmeticAveragePriceEngine(),
            # High-precision moment matching and a central spot bump of 0.01.
            5.246501860362811,
            0.5602339572248357,
        ),
    ):
        option = kind(
            option_type="call",
            strike=100,
            effective_time=start,
            averaging_start_time=start,
            expiry_time=end,
        )

        def calculate(selection, engine=engine, option=option):
            return numerical_greeks(engine, option, context, **selection)

        selections = [
            {"greeks": "delta"},
            {"greeks": ["delta", "delta"]},
            {"greeks": "all"},
        ] * 4
        with subtests.test(kind=kind), ThreadPoolExecutor(max_workers=4) as pool:
            for selection, result in zip(
                selections, pool.map(calculate, selections), strict=True
            ):
                assert result.price == pytest.approx(expected_price, rel=0, abs=1e-12)
                assert result.delta == pytest.approx(expected_delta, rel=0, abs=1e-12)
                if selection["greeks"] != "all":
                    assert result.gamma is None
                    assert result.vega is None
                else:
                    assert result.gamma > 0
                    assert result.vega > 0
            for selection in selections[:3]:
                with pytest.raises(InvalidInputError) as error:
                    numerical_greeks(
                        engine,
                        option,
                        context,
                        **selection,
                        spot_shift=0,
                    )
                assert type(error.value) is InvalidInputError


@pytest.mark.parametrize(
    "option_type", (GeometricAveragePriceOption, ArithmeticAveragePriceOption)
)
@pytest.mark.parametrize(
    "strike,average,expected_error",
    (
        (0, -1, InvalidInputError),
        (100, -1, InvalidInputError),
        (100, 0, InvalidInputError),
    ),
)
def test_asian_terms_preserve_validation_precedence(
    option_type, strike, average, expected_error
):
    start, end = datetime(2025, 1, 1), datetime(2026, 1, 1)
    with pytest.raises(expected_error) as error:
        option_type(
            option_type="call",
            strike=strike,
            realized_average=average,
            effective_time=end,
            averaging_start_time=start,
            expiry_time=start,
        )
    assert type(error.value) is expected_error
