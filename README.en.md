# Kiyosi

[![PyPI version](https://img.shields.io/pypi/v/kiyosi)](https://pypi.org/project/kiyosi/)
[![CI](https://github.com/lilkui/kiyosi/actions/workflows/ci.yml/badge.svg)](https://github.com/lilkui/kiyosi/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](https://github.com/lilkui/kiyosi/blob/main/LICENSE.txt)

[简体中文](https://github.com/lilkui/kiyosi/blob/main/README.md) | **English** · [Documentation](https://lilkui.github.io/kiyosi/)

Kiyosi is a derivatives pricing library with a core engine written in Rust and a Python API.

## Features

- **Product coverage**: Supports vanilla, digital, barrier, and Asian options, as well as structured products such as snowballs, Phoenix notes, accumulators/decumulators, and range accruals.
- **Pricing models**: Supports Black–Scholes–Merton (BSM), local volatility, and Heston models.
- **Pricing engines**: Provides analytic, quadrature, binomial tree, finite-difference, and Monte Carlo engines, allowing you to switch between compatible methods.
- **Risk analytics**: Computes Greeks, solves for implied volatility, and calculates implied coupons for snowballs and Phoenix notes.
- **OTC valuation**: Includes an SSE trading calendar, trading-time volatility conventions, observation schedule generation, and lifecycle valuation with historical state.
- **Batch pricing**: Supports multi-strike and multi-contract pricing, finite-difference grid reuse, and price surface solving.
- **Parallelism**: Releases the GIL during compute-intensive calls to support Python multithreading, alongside parallel Monte Carlo simulation.
- **Python API**: Fully type-annotated, with immutable objects that can be updated via `.replace(...)`.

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

Rust users can also depend directly on the standalone Rust core crate at [`crates/kiyosi/`](https://github.com/lilkui/kiyosi/tree/main/crates/kiyosi) (**Rust ≥ 1.85**, no Python dependency).

## Quick start

The public API is organized into three submodules: `kiyosi.instruments` (contract definitions), `kiyosi.market` (market parameters, yield curves, trading calendars, and observation schedules), and `kiyosi.pricing` (pricing engines and solvers).

Price a European call option, compute Greeks, and solve for implied volatility with the BSM analytic engine:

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
result = engine.price_with_greeks(option, context, greeks=["delta", "gamma", "theta"])
price = result.price
sigma = implied_volatility(
    engine, option, context, observed_price=price, lower_bound=0.1, upper_bound=0.3
)
print(f"Price: {price:.6f}")  # Price: 9.227006
print(f"Delta: {result.require('delta'):.6f}")  # Delta: 0.586851
print(f"Gamma: {result.require('gamma'):.6f}")  # Gamma: 0.018951
print(f"Theta: {result.require('theta'):.6f}")  # Theta: -5.089319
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
quoted_note = note.with_coupon(**quote)
repriced = engine.price(quoted_note, context)
print(f"Unit price: {unit_price:.6f}")  # Unit price: 0.989426
print(f"Par annual coupon: {quote['first_observation_coupon']:.2%}")  # Par annual coupon: 15.82%
print(f"Repriced unit price: {repriced:.6f}")  # Repriced unit price: 1.000000
```

</details>

See [`examples/python/`](https://github.com/lilkui/kiyosi/tree/main/examples/python) for more examples.

## Supported products and algorithms

| Product | BSM | Local volatility | Heston |
| --- | --- | --- | --- |
| European vanilla options | Analytic, quadrature, binomial tree, finite differences, Monte Carlo | Finite differences | Analytic, finite differences |
| American vanilla options | Bjerksund–Stensland 2002 approximation, quadrature, binomial tree, finite differences, least-squares Monte Carlo | Finite differences | Finite differences |
| Digital options | Analytic, quadrature, binomial tree, finite differences, Monte Carlo | Finite differences | — |
| Geometric-average Asian options | Analytic (continuous average), Monte Carlo | — | — |
| Arithmetic-average Asian options | Turnbull–Wakeman continuous-average approximation, Monte Carlo | — | — |
| Single-barrier options | Analytic, quadrature, binomial tree, finite differences, Monte Carlo | Finite differences | — |
| Double-barrier options | Analytic (series), finite differences, Monte Carlo | Finite differences | — |
| Binary barriers, one-touch, and no-touch options | Analytic, finite differences | Finite differences | — |
| Double-touch and double-no-touch options | Analytic (series), finite differences | Finite differences | — |
| Snowballs, binary and ternary snowballs | Quadrature, finite differences, Monte Carlo | Finite differences | — |
| Phoenix notes | Quadrature, finite differences, Monte Carlo | Finite differences | — |
| Accumulators and decumulators | Quadrature, finite differences, Monte Carlo | Finite differences | — |
| Range accruals | Analytic (sum of range probabilities) | — | — |

## Benchmarks

Compare the native computation latency of Kiyosi (Rust) and QuantLib 1.44 (C++ `-O3 -DNDEBUG`) under matching accuracy thresholds. See the [Kiyosi vs. QuantLib benchmark report](https://lilkui.github.io/kiyosi/reports/quantlib-benchmark.html) for results, and [`benchmarks/quantlib/`](https://github.com/lilkui/kiyosi/tree/main/benchmarks/quantlib) to reproduce them locally.

## Disclaimer

This project is for research and educational purposes only. Validate results independently before production use. The public API carries no stability guarantee.

## License

[MIT](https://github.com/lilkui/kiyosi/blob/main/LICENSE.txt)
