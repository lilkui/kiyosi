# Benchmark Methodology

Error budgets, contract/market inputs, per-backend numerical profiles, and Monte Carlo validation thresholds live in `cases/*.json`. Reference values, uncertainties, and provenance metadata live in `references/*.json`. The runner reads only these checked-in files as fixed inputs.

Generator script names and `calibration/` paths in the reproduction section refer to `benchmarks/quantlib/` in the offline worktree at commit `e77caee7f71e8c2c8714311077864a16c93abc78`.

## Common Conventions

- **Day count and compounding:** both adapters use `Actual/365 Fixed` and continuous compounding with flat rates/dividends (except local volatility surfaces, which supply time/spot-dependent volatility).
- **Pre-constructed timing:** each adapter parses CLI `key=value` arguments, rejects unknown or duplicate keys, constructs the instrument, model, and engine once, and then executes only the pricing call inside the timed loop. Both adapters guard timed calls against dead-code elimination (`std::hint::black_box` in Rust; `volatile` outputs and `std::atomic_signal_fence(std::memory_order_seq_cst)` in C++).
- **Independent numerical profiles:** backends may use different numerical methods, domains, step counts, integration settings, or RNG streams. Each backend must satisfy the same accuracy gate before its latency is compared.
- **Validation ownership:** contract and numerical input validation belongs to the native adapters and underlying pricing engines, not to `run.py`.

## Evaluation Protocol

`run.py` evaluates each case in four sequential stages:

1. **`validation`:** runs 1 iteration with `warmup_iterations = 0` (`skip_warmup=true`) on `kiyosi` and then `quantlib`, checking price and any requested Greeks.
2. **`seed_ensemble` (Monte Carlo families `mc_*` only):** runs 1 un-warmed request per validation seed on each backend outside timed batches. All validation checks must pass before adaptation starts.
3. **`adaptation` (skipped under `--validate-only`):** runs independently per backend with `warmup_iterations = 3`. Starting at `count = 1` (up to 12 attempts), it doubles/scales `count` until `elapsed_ns >= 20_000_000` (20 ms) using:

   ```text
   count = min(1_000_000_000, max(count + 1, ceil(count * 20_000_000 / elapsed_ns * 1.1)))
   ```

   Every adaptation batch is accuracy-checked. Failure to reach 20 ms within 12 attempts fails the case.
4. **`samples` (skipped under `--validate-only`):** collects 15 paired batches using each backend's adapted iteration count with `warmup_iterations = 3`. Pair order alternates: `kiyosi` runs first on odd 1-based pairs (1, 3, ..., 15) and `quantlib` runs first on even pairs (2, 4, ..., 14). Every sample batch is accuracy-checked.

### Accuracy and Timeout Gates

- **Per-metric bound:** for price and every requested Greek, the reference uncertainty must satisfy `0 <= uncertainty <= 0.1 * budget` with finite values, and every batch must satisfy:

  ```text
  abs(value - reference) + uncertainty <= budget
  ```

- **Timeout:** every native subprocess invocation (including `--info`) has a 120-second timeout.
- **Latency summary:** per-request durations `elapsed_ns / iterations` across the 15 samples produce `median_ns` and `iqr_ns` (`Q3 - Q1`) via `statistics.quantiles(..., n=4, method="inclusive")`. The reported `ratio` is `quantlib.median_ns / kiyosi.median_ns`.

## European Vanilla (`european_bsm`)

Compares `AnalyticEuropeanEngine` against QuantLib's `VanillaOption` with `AnalyticEuropeanEngine` across ATM call, ITM call, and OTM put scenarios (`error_budget = 1e-9`). References use an independent Python `Decimal` BSM closed form with Gaussian power series and continued-fraction tails (`uncertainty = 1e-13`).

## Quadrature (`quadrature_vanilla`, `quadrature_digital`)

Compares Kiyosi's `QuadratureVanillaEngine` (Gaussian transition quadrature; `time_step_count = 1` for European) and `QuadratureDigitalEngine` (composite Simpson integration over the paying side of the strike, centered on the shifted normal density for asset payoffs) against QuantLib's `IntegralEngine`.

- Kiyosi profiles fix `asset_step_count = 512` and `integration_standard_deviations = 8`. QuantLib's `IntegralEngine` uses default settings (empty profile).
- Error budgets are `1e-5` (`quadrature-bsm-european-call`), `0.02` (`quadrature-bsm-cash-call`), and `0.2` (`quadrature-bsm-asset-put`).
- References come from the independent `Decimal` BSM closed form (`uncertainty = 1e-13`).

## Cox–Ross–Rubinstein Binomial Trees (`crr_vanilla`, `crr_barrier`)

Compares `CoxRossRubinsteinVanillaEngine` and `CoxRossRubinsteinBarrierEngine` against QuantLib's `BinomialVanillaEngine<CoxRossRubinstein>` and `BinomialBarrierEngine<CoxRossRubinstein, DiscretizedBarrierOption>`.

- Passing equal step counts `(count, count)` to `BinomialBarrierEngine` disables Boyle–Lau adjustment, and the explicit template avoids Derman–Kani.
- Both backends use `step_count = 512` for European/American vanilla (`error_budget = 0.005`) and `step_count = 2048` for down-and-out call (`error_budget = 0.02`).
- European and barrier references use independent `Decimal` BSM and reflection formulas (`uncertainty = 1e-13`). The American put shares the converged FD reference from `references/numerical.json` (`uncertainty = 5e-5`).

## Digital and Asian Options

Covers `digital_bsm`, `geometric_asian_bsm`, and `arithmetic_asian_bsm`.

- **Digital (`digital_bsm`):** compares `AnalyticDigitalEngine` against QuantLib `VanillaOption` with `AnalyticEuropeanEngine` (`CashOrNothingPayoff` / `AssetOrNothingPayoff`), paying at expiry.
- **Continuous geometric Asian (`geometric_asian_bsm`):** compares `AnalyticGeometricAveragePriceEngine` against QuantLib `AnalyticContinuousGeometricAveragePriceAsianEngine`. QuantLib receives the unseasoned `ContinuousAveragingAsianOption` constructor; passing an averaging start date routes to a seasoned path that QuantLib rejects.
- **Continuous arithmetic Asian (`arithmetic_asian_bsm`):** compares `TurnbullWakemanArithmeticAveragePriceEngine` against QuantLib `ContinuousArithmeticAsianLevyEngine` (current running average initialized to `0.0`). Both adapters require `averaging_start == valuation` (no historical fixings) and reject near-singular Levy denominators where `|r - q| < 1e-6`, `|r - q + sigma^2| < 1e-6`, or `|2(r - q) + sigma^2| < 1e-6`.
- This comparison validates agreement on the shared two-moment lognormal approximation, not error relative to the exact arithmetic Asian option price.
- All six cases use `error_budget = 1e-9` and independent `Decimal` references checked at 50 and 80 significant digits (`uncertainty = 1e-12`).

## Barriers and Touches

Covers `single_barrier_bsm`, `binary_barrier_bsm`, `touch_bsm`, `double_barrier_bsm`, and `double_touch_bsm`.

| Contract | QuantLib Instrument / Engine | Settlement Semantics |
| --- | --- | --- |
| Single-barrier vanilla | `BarrierOption` / `AnalyticBarrierEngine` | Knock-out rebate paid at hit; knock-in rebate paid at expiry. |
| Terminal binary barrier | `BarrierOption` / `AnalyticBinaryBarrierEngine` | `AmericanExercise(..., payoffAtExpiry=true)` retains the terminal strike condition. |
| One-touch | `VanillaOption` / `AnalyticDigitalAmericanEngine` | Payoff strike equals barrier level; exercise flag selects `at_hit` or `at_expiry`. |
| No-touch | `VanillaOption` / `AnalyticDigitalAmericanKOEngine` | Paid at expiry if the barrier is never breached. |
| Double-barrier vanilla | `DoubleBarrierOption` / `AnalyticDoubleBarrierEngine` | Zero rebate; strike strictly between lower and upper barriers. |
| Double-touch / double-no-touch | `DoubleBarrierOption` / `AnalyticDoubleBarrierBinaryEngine` | European exercise; cash paid unconditionally at expiry on activation/survival. |

Under continuous monitoring, an asset-at-hit payoff equals the barrier level `H` at first passage, so adapters represent it as a cash-or-nothing payoff of amount `H`. Terminal binary barriers retain the terminal strike condition, distinguishing them from unconditional touch options.

`generate_barrier_references.py` integrates the killed Brownian log-price density (using image series of 8 and 12 terms per side for double barriers) against cash, asset, and vanilla payoffs; at-hit payments use the Laplace transform of the inverse-Gaussian hitting time. When negative rates produce a negative discriminant, the exponential factor is expanded in a power series and integrated term-by-term against hitting-time moments. `Decimal` evaluation uses 90 and 110 significant digits (with Laplacian continued-fraction normal tails above 8 standard deviations), supporting `uncertainty = 1e-12` and `error_budget = 1e-9`.

In `cases/barriers.json`, QuantLib's `AnalyticDoubleBarrierEngine` explicitly sets `series = 5`. `AnalyticDoubleBarrierBinaryEngine` has no public series-convergence control in QuantLib 1.44 and uses its fixed built-in Hui series; it is gated against the independent reference price.

## Finite Difference (`fd_bsm`, `fd_local_vol`)

Both BSM and supplied local-volatility suites cover European/American vanilla options, cash/asset digitals, single-barrier vanilla, terminal binary barriers, no-touch at expiry, and one-touch at hit (11 cases each).

QuantLib maps touch options to `FdBlackScholesBarrierEngine` with payoff strike equal to the barrier level and inverted binary direction so survival pays zero and the rebate supplies the at-hit payment:

| Touch Contract | QuantLib Barrier Type | Binary Side | Rebate |
| --- | --- | --- | --- |
| Down no-touch (at expiry) | `DownOut` | Call | `0` |
| Up no-touch (at expiry) | `UpOut` | Put | `0` |
| Down one-touch (at hit) | `DownOut` | Put | Cash payout, or barrier level `H` for asset payout |
| Up one-touch (at hit) | `UpOut` | Call | Cash payout, or barrier level `H` for asset payout |

Both adapters reject initially touched barriers and unsupported settlement timings.

- **Spatial grid and schemes:** Kiyosi uses log-spot coordinates with `scheme = rannacher`, `upper = automatic` for European vanilla, and `upper = 400` for all other 1D FD cases (continuous barriers pin the corresponding boundary). QuantLib uses `scheme = crank_nicolson`, `damping = 2`, and `domain = automatic`. Fixed grid counts are calibrated for accuracy rather than equal local node density across meshers.
- **BSM FD (`fd_bsm`):** `error_budget = 0.003`. Both backends use `space = 800`, `time = 400`, except QuantLib uses `time = 16000` on `fd-bsm-up-no-touch-asset-expiry` and `time = 1600` on `fd-bsm-up-one-touch-cash-hit` to eliminate terminal boundary error that spatial refinement alone does not resolve. Analytical references use `uncertainty = 1e-12`; the American put shares the converged FD reference from `references/numerical.json` (`uncertainty = 5e-5`).
- **Local volatility (`fd_local_vol`):** `error_budget = 0.005`. The supplied 2x2 surface is linearly interpolated in time and spot with constant spot-endpoint extrapolation and strict date coverage. QuantLib transposes the time-major matrix into `FixedLocalVolSurface`, enables extrapolation, and sets `localVol = true`. Its `mesher_vol` (`0.5` in checked-in cases) sizes only the automatic mesh and does not affect the PDE diffusion coefficient. Kiyosi uses `space = 800` with `time = 200` for American put and up asset no-touch, and `time = 100` for the remaining 9 cases. QuantLib uses `space = 800` with `time = 400`, except `time = 16000` for up asset no-touch and `time = 1600` for up cash one-touch.
- **Local-vol references:** generated offline via QuantLib 1.44 first-order time extrapolation plus independently refined space correction, varying `mesher_vol` (`0.4`/`0.5`/`0.6`) to probe domain sensitivity. Asset digital and asset terminal binary barrier cases require very fine spatial grids (`space = 25600` / `51200`), and the asset terminal binary barrier reference uses `implicit_euler` (`damping = 0`) to avoid terminal jump oscillations. Uncertainties equal `2 * (sum of observed time, space, and domain shifts) + 1e-10` (capped at 10% of `error_budget`). Rejected reference attempts are archived in `calibration/local_vol_rejected_references.json`. Both adapters also implement `operation = surface_point`, though all checked-in cases use `operation = price`.

## Greeks (`european_bsm_greeks`, `fd_bsm_greeks`)

Each timed iteration performs one native request returning price and all requested Greeks together.

- **Conventions:** `Actual/365 Fixed`; Theta is measured with respect to forward calendar valuation time (per year); Vega, Rho, and Dividend Rho are quoted per unit (decimal) change in volatility, rate, or dividend yield.
- **Analytic European:** requests `delta`, `gamma`, `theta`, `vega`, `rho`, and `dividend_rho` via `PricingEngine::price_with_greeks` (Kiyosi) and one `recalculate()` call (QuantLib). Price and all six Greek error budgets are `1e-9`. References use closed-form `Decimal` derivatives checked at 50 and 80 significant digits (`uncertainty = 1e-13`).
- **BSM Finite Difference:** requests `delta`, `gamma`, and `theta` on vanilla European call and American put (`price` budget `0.003`; `delta` `5e-4`, `gamma` `1e-4`, `theta` `0.02`). Kiyosi extracts price and Greeks from a single grid rollback with time slices (`benchmark_european_grid_greeks` / `benchmark_american_grid_greeks`); QuantLib extracts them from one `recalculate()` call.
- **FD Greek references:** the European call uses `Decimal` derivatives (price uncertainty `1e-12`; Greek uncertainties `1e-13`). American put Greeks come from QuantLib 1.44's QdFp exercise-boundary solver using second-order spot and forward valuation-time stencils with Richardson extrapolation, cross-checked against independently refined QuantLib FD (continuation-region PDE for instantaneous Theta). Empirical uncertainty equals `2 * max(refinement or cross-check difference) + 1e-12`: approximately `5.47e-6` (Delta), `6.92e-8` (Gamma), and `1.07e-5` (Theta).

## Heston (`heston_analytic`, `heston_fd_european`, `heston_fd_american`)

Covers three ATM scenarios (analytic European call, FD European call, and FD American put):

- **Analytic (`heston_analytic`, `error_budget = 1e-7`):** Kiyosi uses adaptive Fourier integration with a deterministic-variance control variate (`absolute_tolerance = 1e-9`, `relative_tolerance = 1e-9`, `max_evaluations = 10000`). QuantLib uses `AnalyticHestonEngine` (`relative_tolerance = 1e-9`, `max_evaluations = 10000`). Reference uses Gatheral adaptive Lobatto and independent exp-sinh Fourier integration (`uncertainty = 1e-11`).
- **Finite difference (`heston_fd_european`, `heston_fd_american`, `error_budget = 0.005`):** Kiyosi uses modified Craig–Sneyd ADI with Ikonen–Toivanen American splitting on log-spot and variance including zero (`asset_steps = 200`, `variance_steps = 50`, `time_steps = 200`, `asset_upper = 400`, `variance_upper = 0.6`). QuantLib uses `FdHestonVanillaEngine` with `Hundsdorfer` scheme and automatic domain (`asset_steps = 200`, `variance_steps = 100`, `time_steps = 200`, `damping_steps = 0`). The European case shares the Fourier reference (`uncertainty = 1e-11`); the American put uses first-order joint and independent-dimension FD extrapolation (`uncertainty ≈ 1.28e-4`).

Calibration variants for Heston are recorded inline under `cases/heston.json`'s `calibration` key.

## Monte Carlo (`mc_european_bsm`, `mc_barrier_bsm`, `mc_american_bsm`)

Both backends run pseudorandom sampling (`pseudo_random`) with antithetic variates and control variates disabled, using nonzero 32-bit seeds. Paths are generated fresh on every timed request.

- **Seed policy:** validation runs 32 fixed seeds `1009 + 97*i` for `i = 0..31` (chosen before inspecting results). Timing uses the separate seed `1729`. `run.py` enforces at least 16 distinct validation seeds, disjoint from `timing_seed`.
- **RNG and barrier treatment:** Kiyosi uses PCG32 with Box–Muller and conditional Brownian-bridge survival probability (1 exact step for European). QuantLib uses Mersenne Twister with inverse-normal sampling, `withSteps(1)` for European/barrier, and a fixed auxiliary MT stream seeded with `5` for barrier crossing. Both barrier adapters reject primary seed `5` to avoid stream coupling (evidence in `calibration/monte_carlo_seed_collision.json`).
- **Worker configurations:** European call, down-and-out call, and American put each have a 1-worker case and a paired `-8-workers` case sharing identical `path_count`, seed, reference price, and error thresholds within the pair. Kiyosi configures a dedicated thread pool during setup (before warmup); the first warmup initializes the pool so timed requests measure steady-state pricing. QuantLib 1.44's built-in Monte Carlo engines run single-threaded in both configurations (see QuantLib 1.44's [path-sampling loop](https://github.com/lballabio/QuantLib/blob/v1.44/ql/methods/montecarlo/montecarlomodel.hpp#L82-L113)).
- **Path counts across backends:** backends are calibrated independently. In `cases/monte_carlo.json`, Kiyosi and QuantLib differ on two European/barrier pairs (`mc-european-call` / `-8-workers`: 131,072 vs 262,144; `mc-barrier-down-out-call` / `-8-workers`: 65,536 vs 131,072) and match on the remaining two (65,536).
- **Ensemble limits:**
  - European and barrier (`error_budget = 0.10`): `max_abs_error + uncertainty <= 0.10`, `rmse + uncertainty <= 0.05`, `abs(signed_bias) + uncertainty <= 0.025`, `sample_stddev <= 0.05`. References reuse `Decimal` BSM and absorbing-density formulas (`uncertainty = 1e-12`).
  - American put (`error_budget = 0.15`): `max_abs_error + uncertainty <= 0.15`, `rmse + uncertainty <= 0.075`, `abs(signed_bias) + uncertainty <= 0.05`, `sample_stddev <= 0.075`. Reference reuses the converged FD price (`uncertainty = 5e-5`).

### American Least-Squares Monte Carlo (`mc_american_bsm`)

Both backends use `path_count = 65536`, `step_count = 50`, and `basis = quadratic_monomial`. Kiyosi fits `1, S/K, (S/K)^2` on in-the-money pricing paths with lower-degree fallback for rank-deficient samples. QuantLib's `MakeMCAmericanEngine` uses `calibration_path_count = 32768`, `calibration_seed = seed + 10000` (enforced disjoint from all pricing seeds), and `LsmBasisSystem::Monomial` of polynomial order 2. Both refit regression coefficients on every pricing request; QuantLib's calibration, variance, and exercise-probability work remain inside the timed loop. Calibration experiments and convergence evidence are stored under `references/american_monte_carlo.json`'s `calibration` key.

## Reference Maintenance and Reproduction

Commit `e77caee7f71e8c2c8714311077864a16c93abc78` preserves the offline generator scripts, calibration scripts, and recorded calibration evidence matching the checked-in suite. Generators overwrite files in their worktree, so reproduce them in a detached worktree:

```sh
git worktree add --detach ../kiyosi-offline e77caee7f71e8c2c8714311077864a16c93abc78
cd ../kiyosi-offline
python benchmarks/quantlib/run.py --validate-only --case european-bsm-atm-call
python benchmarks/quantlib/generate_barrier_references.py
python benchmarks/quantlib/calibrate_barriers.py
git diff -- benchmarks/quantlib/references/barriers.json
```

Run generator and calibration scripts from the offline worktree root as `python benchmarks/quantlib/<script>`. Native calibration scripts depend on the built adapters from the command above. Run `calibrate_numerical.py` first to produce the shared American FD evidence consumed by BSM FD, American Monte Carlo, and FD Greek reference generators.

| Case File | Reference Generator | Calibration Evidence |
| --- | --- | --- |
| `european.json` | `generate_european_references.py` | Inline Decimal convergence values in `references/european.json`. |
| `digitals_asian.json` | `generate_digitals_asian_references.py` | Inline precision evidence; native checks in `test_digitals_asian.py`. |
| `barriers.json` | `generate_barrier_references.py` | `calibrate_barriers.py` (`calibration/barriers.json`). |
| `numerical.json` | `calibrate_numerical.py` | Inline shared American FD evidence and native calibration in `references/numerical.json`. |
| `fd_bsm.json` | `generate_fd_references.py` | `calibrate_fd.py` (`calibration/fd_bsm.json`). |
| `fd_local_vol.json` | `generate_local_vol_references.py` | `calibrate_local_vol.py` (`calibration/fd_local_vol.json`, `calibration/local_vol_rejected_references.json`). |
| `greeks.json` | `generate_greek_references.py` | Reuses European and BSM FD price references; refinement evidence inline in `references/greeks.json`. |
| `heston.json` | `generate_heston_references.py` | `calibrate_heston.py` (inline `calibration` key in `cases/heston.json`). |
| `monte_carlo.json` | `generate_mc_references.py` | `calibrate_monte_carlo.py` (`calibration/monte_carlo.json`, `calibration/monte_carlo_seed_collision.json`). |
| `american_monte_carlo.json` | `calibrate_american_monte_carlo.py` (reuses shared American FD evidence) | Inline `calibration` key in `references/american_monte_carlo.json`. |

Recorded calibration evidence captures measured outputs from a specific library revision (for example, Kiyosi `0.19.0` for `calibration/barriers.json` and `references/american_monte_carlo.json`). When verifying against another build, judge agreement by the declared accuracy gates rather than bit-exact floating-point equality.

To add or modify a case: define the error budget and validation seeds first, update and regenerate paired `cases/` and `references/` entries in the offline worktree, verify convergence and contract semantics, copy the pair into the working tree, update `required_cases.txt` and this table if needed, and run `python benchmarks/quantlib/run.py --validate-only` before collecting timings.
