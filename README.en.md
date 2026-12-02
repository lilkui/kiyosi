# Kiyosi

[![PyPI version](https://img.shields.io/pypi/v/kiyosi)](https://pypi.org/project/kiyosi/)
[![CI](https://github.com/lilkui/kiyosi/actions/workflows/ci.yml/badge.svg)](https://github.com/lilkui/kiyosi/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](https://github.com/lilkui/kiyosi/blob/main/LICENSE.txt)

[简体中文](https://github.com/lilkui/kiyosi/blob/main/README.md) | **English**

Kiyosi is a derivatives pricing library with a Rust core engine and an easy-to-use Python API.

## Features

- **High-performance core**: Core computation is implemented in Rust; it releases the GIL during heavy computation to support Python multithreaded concurrency and includes a built-in parallel Monte Carlo thread pool.
- **Product coverage**: Covers vanilla, digital, barrier, and Asian options, as well as OTC structured products common in China such as snowballs, Phoenix notes, accumulators/decumulators, and range accruals.
- **Decoupled contracts and engines**: Switch between analytic solutions, numerical quadrature, binomial trees, finite differences, and Monte Carlo simulation for the same contract for easy cross-validation.
- **Model support**: Supports Black–Scholes–Merton (BSM), local volatility, and Heston models.
- **OTC practice support**: Built-in SSE trading calendar, trading-time volatility conventions, and observation schedule generation; supports implied volatility, snowball/Phoenix implied coupon solving, and lifecycle valuation with historical state.
- **Batch solving & type annotations**: Supports strike and multi-contract batch pricing, finite-difference grid reuse across spots and surface solving, immutable `.replace(...)` scenario updates, and complete `.pyi` type stubs.

## Installation

**Requirement:** Python ≥ 3.12

Install from PyPI (recommended; prebuilt wheels are provided for Linux x86_64 glibc and Windows x86_64):

```bash
pip install kiyosi
```

To install on other platforms (such as macOS or Linux ARM64) or build from source, first install **Rust ≥ 1.85** and a native build toolchain:

```bash
git clone https://github.com/lilkui/kiyosi.git
cd kiyosi
pip install .
```

## Quick start

The public API is organized into three submodules: `kiyosi.instruments` (contract definitions), `kiyosi.market` (market parameters, yield curves, and trading calendars), and `kiyosi.pricing` (pricing engines and solvers).

Price a European call option, extract Greeks, and solve for implied volatility using the BSM analytic solution:

```python
from datetime import datetime

from kiyosi.instruments import EuropeanOption
from kiyosi.market import BlackScholesMertonParameters, PricingContext
from kiyosi.pricing import AnalyticEuropeanEngine, implied_volatility

start, end = datetime(2025, 1, 1), datetime(2026, 1, 1)
option = EuropeanOption(
    option_type="call",
    strike=100.0,
    effective_time=start,
    expiry_time=end,
)
context = PricingContext(
    model_parameters=BlackScholesMertonParameters(
        risk_free_rate=0.05,
        dividend_yield=0.02,
        volatility=0.20,
    ),
    spot_price=100.0,
    valuation_time=start,
)
engine = AnalyticEuropeanEngine()
result = engine.price_with_greeks(option, context, greeks="delta")
price, delta = result.price, result.require("delta")
sigma = implied_volatility(
    engine, option, context, observed_price=price, lower_bound=0.1, upper_bound=0.3
)
print(f"Price: {price:.6f}")  # Price: 9.227006
print(f"Delta: {delta:.6f}")  # Delta: 0.586851
print(f"Implied volatility: {sigma:.2%}")  # Implied volatility: 20.00%
```

<details>
<summary>Example: Standard snowball pricing and par coupon solving</summary>

Price a standard snowball and solve for its par coupon using the SSE trading calendar and trading-time volatility:

```python
from datetime import datetime, time

from kiyosi.instruments import SnowballOption
from kiyosi.market import (
    BlackScholesMertonParameters,
    ObservationSchedule,
    PricingContext,
    TradingCalendar,
)
from kiyosi.pricing import FiniteDifferenceAutocallableEngine, implied_coupon

start, end = datetime(2025, 1, 2, 15), datetime(2026, 1, 5, 15)
calendar = TradingCalendar.sse()
schedule = ObservationSchedule.monthly(
    start_time=start,
    end_time=end,
    first_observation_month=1,
    observation_clock_time=time(15),
    calendar=calendar,
)
note = SnowballOption.standard(
    coupon_rate=0.12,
    initial_spot=100.0,
    knock_in_level=80.0,
    knock_out_level=103.0,
    autocall_times=schedule,
    knock_in_observation_clock_time=time(15),
    effective_time=start,
    expiry_time=end,
)
context = PricingContext(
    model_parameters=BlackScholesMertonParameters(
        risk_free_rate=0.02,
        dividend_yield=0.0,
        volatility=0.20,
        variance_time_convention="business",
        calendar=calendar,
    ),
    spot_price=100.0,
    valuation_time=start,
)
engine = FiniteDifferenceAutocallableEngine()
unit_price = engine.price(note, context)
quote = implied_coupon(
    engine, note, context, observed_price=1.0, quote_convention="shift_maturity_coupon"
)
print(f"Unit price: {unit_price:.6f}")  # Unit price: 0.989426
print(f"Par coupon: {quote['first_observation_coupon']:.2%}")  # Par coupon: 15.82%
```

</details>

See [`examples/python/`](https://github.com/lilkui/kiyosi/tree/main/examples/python) for more examples.

<details>
<summary>Supported products and algorithms</summary>

| Product | BSM | Local volatility | Heston |
| --- | --- | --- | --- |
| European vanilla options | Analytic, quadrature, binomial tree, FD, MC | FD | Analytic, FD |
| American vanilla options | Bjerksund–Stensland 2002 approximation, quadrature, binomial tree, FD, least-squares MC | FD | FD |
| Digital options | Analytic, quadrature, binomial tree, FD, MC | FD | — |
| Geometric-average Asian options | Analytic (continuous average), MC | — | — |
| Arithmetic-average Asian options | Turnbull–Wakeman continuous-average approximation, MC | — | — |
| Single-barrier options | Analytic, quadrature, binomial tree, FD, MC | FD | — |
| Double-barrier options | Analytic series, FD, MC | FD | — |
| Binary barriers, one-touch and no-touch options | Analytic, FD | FD | — |
| Double-touch and double-no-touch options | Analytic series, FD | FD | — |
| Snowballs, binary and ternary snowballs | Quadrature, FD, MC | FD | — |
| Phoenix notes | Quadrature, FD, MC | FD | — |
| Accumulators and decumulators | Quadrature, FD, MC | FD | — |
| Range accruals | Analytic (sum of range probabilities) | — | — |

Abbreviations: FD = finite differences; MC = Monte Carlo simulation.

</details>

## Benchmarks

Compare the native computation latency of Kiyosi (Rust) and QuantLib 1.44 (C++ `-O3`) under the same accuracy thresholds. See the [Kiyosi vs. QuantLib benchmark report](https://lilkui.github.io/kiyosi/reports/quantlib-benchmark.html) for results, or [`benchmarks/quantlib/`](https://github.com/lilkui/kiyosi/tree/main/benchmarks/quantlib) to reproduce them locally.

## Disclaimer

This project is for research and educational purposes only. Validate results independently before production use. The public API carries no stability guarantee.

## License

[MIT](https://github.com/lilkui/kiyosi/blob/main/LICENSE.txt)
