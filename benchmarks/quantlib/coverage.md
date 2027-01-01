# Benchmark Coverage and Exclusions

The [required case list](required_cases.txt) contains **67 cases** across **23 benchmark families**, exercising **20 of the 34** public `*Engine` types exported by `kiyosi`. Five cases measure price together with Greeks, and three Monte Carlo cases have paired `-8-workers` variants.

## Suite Integrity Invariants

Enforced by `run.py` (`suite()`) and verified by `test_run.SuiteTests`:

- Case IDs in `required_cases.txt`, `cases/*.json`, and `references/*.json` are nonempty, unique, and form identical sets.
- Every reference entry's `provenance.family` and `provenance.inputs` match the corresponding case definition.
- Contract and market inputs are shared identically between backends; numerical parameters are stored separately under `profiles.kiyosi` and `profiles.quantlib`.
- Native adapters and engines validate contract inputs; human review determines whether a case represents a meaningful financial scenario.

## Coverage Matrix

| Family | File | Cases | Kiyosi Engine | QuantLib 1.44 Engine | Error Budget | Ref. Uncertainty |
| --- | --- | ---: | --- | --- | --- | --- |
| `european_bsm` | `european.json` | 3 | `AnalyticEuropeanEngine` | `AnalyticEuropeanEngine` | `1e-9` | `1e-13` |
| `european_bsm_greeks` | `greeks.json` | 3 | `AnalyticEuropeanEngine` | `AnalyticEuropeanEngine` | `1e-9` (price & 6 Greeks) | `1e-13` |
| `quadrature_vanilla` | `numerical.json` | 1 | `QuadratureVanillaEngine` | `IntegralEngine` | `1e-5` | `1e-13` |
| `quadrature_digital` | `numerical.json` | 2 | `QuadratureDigitalEngine` | `IntegralEngine` | `0.02`, `0.2` | `1e-13` |
| `crr_vanilla` | `numerical.json` | 2 | `CoxRossRubinsteinVanillaEngine` | `BinomialVanillaEngine<CoxRossRubinstein>` | `0.005` | `1e-13` (Eur), `5e-5` (Am) |
| `crr_barrier` | `numerical.json` | 1 | `CoxRossRubinsteinBarrierEngine` | `BinomialBarrierEngine<CoxRossRubinstein, DiscretizedBarrierOption>` | `0.02` | `1e-13` |
| `digital_bsm` | `digitals_asian.json` | 2 | `AnalyticDigitalEngine` | `AnalyticEuropeanEngine` | `1e-9` | `1e-12` |
| `geometric_asian_bsm` | `digitals_asian.json` | 2 | `AnalyticGeometricAveragePriceEngine` | `AnalyticContinuousGeometricAveragePriceAsianEngine` | `1e-9` | `1e-12` |
| `arithmetic_asian_bsm` | `digitals_asian.json` | 2 | `TurnbullWakemanArithmeticAveragePriceEngine` | `ContinuousArithmeticAsianLevyEngine` | `1e-9` | `1e-12` |
| `single_barrier_bsm` | `barriers.json` | 2 | `AnalyticBarrierEngine` | `AnalyticBarrierEngine` | `1e-9` | `1e-12` |
| `binary_barrier_bsm` | `barriers.json` | 2 | `AnalyticBinaryBarrierEngine` | `AnalyticBinaryBarrierEngine` | `1e-9` | `1e-12` |
| `touch_bsm` | `barriers.json` | 6 | `AnalyticBinaryBarrierEngine` | `AnalyticDigitalAmericanEngine` / `AnalyticDigitalAmericanKOEngine` | `1e-9` | `1e-12` |
| `double_barrier_bsm` | `barriers.json` | 2 | `AnalyticDoubleBarrierEngine` | `AnalyticDoubleBarrierEngine` | `1e-9` | `1e-12` |
| `double_touch_bsm` | `barriers.json` | 2 | `AnalyticDoubleTouchEngine` | `AnalyticDoubleBarrierBinaryEngine` | `1e-9` | `1e-12` |
| `fd_bsm` | `fd_bsm.json` | 11 | `FiniteDifferenceVanillaEngine`, `FiniteDifferenceDigitalEngine`, `FiniteDifferenceBarrierEngine`, `FiniteDifferenceBinaryBarrierEngine` | `FdBlackScholesVanillaEngine` / `FdBlackScholesBarrierEngine` | `0.003` | `1e-12` (10), `5e-5` (Am) |
| `fd_bsm_greeks` | `greeks.json` | 2 | `FiniteDifferenceVanillaEngine` | `FdBlackScholesVanillaEngine` | `0.003` (price); `5e-4` / `1e-4` / `0.02` (Delta/Gamma/Theta) | `1e-12` (Eur), `5e-5` (Am); Am Greeks up to `1.07e-5` |
| `fd_local_vol` | `fd_local_vol.json` | 11 | Same 4 non-Heston FD engines as `fd_bsm` | `FdBlackScholesVanillaEngine` / `FdBlackScholesBarrierEngine` (`localVol=true`) | `0.005` | `1.36e-6` to `2.33e-4` |
| `heston_analytic` | `heston.json` | 1 | `AnalyticHestonEuropeanEngine` | `AnalyticHestonEngine` | `1e-7` | `1e-11` |
| `heston_fd_european` | `heston.json` | 1 | `FiniteDifferenceHestonVanillaEngine` | `FdHestonVanillaEngine` (`Hundsdorfer`) | `0.005` | `1e-11` |
| `heston_fd_american` | `heston.json` | 1 | `FiniteDifferenceHestonVanillaEngine` | `FdHestonVanillaEngine` (`Hundsdorfer`) | `0.005` | `1.28e-4` |
| `mc_european_bsm` | `monte_carlo.json` | 3 | `MonteCarloVanillaEngine` | `MakeMCEuropeanEngine<PseudoRandom>` | `0.10` | `1e-12` |
| `mc_barrier_bsm` | `monte_carlo.json` | 3 | `MonteCarloBarrierEngine` | `MakeMCBarrierEngine<PseudoRandom>` | `0.10` | `1e-12` |
| `mc_american_bsm` | `american_monte_carlo.json` | 2 | `MonteCarloVanillaEngine` | `MakeMCAmericanEngine<PseudoRandom>` | `0.15` | `5e-5` |

### Multi-Worker and Greeks Coverage

- **Multi-worker (`workers = 8` on Kiyosi; `workers = 1` on QuantLib):** `mc-european-call-8-workers`, `mc-barrier-down-out-call-8-workers`, and `mc-american-put-8-workers`.
- **Greeks:**
  - `european-bsm-atm-call-greeks`, `european-bsm-itm-call-greeks`, `european-bsm-otm-put-greeks`: `delta`, `gamma`, `theta`, `vega`, `rho`, `dividend_rho`.
  - `fd-bsm-european-call-greeks`, `fd-bsm-american-put-greeks`: `delta`, `gamma`, `theta`.

## Excluded Engines

The following 14 public Kiyosi engines have no verified direct built-in QuantLib 1.44 counterpart under matching contract, model, and algorithm semantics. Price approximations, replicating portfolios, and custom QuantLib engines are excluded.

| Kiyosi Engine | Reason for Exclusion |
| --- | --- |
| `BjerksundStenslandVanillaEngine` | Kiyosi implements the 2002 approximation; QuantLib implements the 1993 version. |
| `AnalyticRangeAccrualEngine` | QuantLib's interest-rate range accrual has different contract and model semantics. |
| `QuadratureBarrierEngine` | No verified built-in quadrature barrier engine counterpart. |
| `QuadratureAccumulatorEngine`, `QuadratureAutocallableEngine` | No verified built-in contract and engine counterpart. |
| `CoxRossRubinsteinDigitalEngine` | QuantLib's binomial vanilla engine requires a plain vanilla payoff. |
| `FiniteDifferenceDoubleBarrierEngine`, `FiniteDifferenceDoubleTouchEngine` | No verified built-in BSM/local-volatility FD counterpart. |
| `FiniteDifferenceAccumulatorEngine`, `FiniteDifferenceAutocallableEngine` | No verified built-in contract and engine counterpart. |
| `MonteCarloDigitalEngine` | QuantLib's American first-passage digital differs from European terminal digitals. |
| `MonteCarloAsianEngine` | Continuous averaging differs from QuantLib's discrete-fixing Monte Carlo engine. |
| `MonteCarloAccumulatorEngine`, `MonteCarloAutocallableEngine` | No verified built-in contract and engine counterpart. |

## Limitations and Known Gaps

- **Flat BSM scope:** analytic, quadrature, CRR, Greeks, and Monte Carlo cases use flat rates, dividends, and volatilities. No term-structure, dividend-schedule, or stress/tail/boundary sweeps (expiry, zero volatility, near-barrier, or high vol-of-vol) are benchmarked.
- **Barriers and touches:** only initially untouched, continuously monitored contracts without discrete monitoring, historical fixings, or discrete dividend jumps.
  - Analytic single-barrier rebates pay at hit for knock-out and at expiry for knock-in.
  - Analytic double barriers require zero rebate and strike strictly between barriers. Double touches cover cash-at-expiry only (no asset-settled double touch or KIKO/KOKI hybrid triggers).
  - Monte Carlo barriers require zero rebate.
  - FD binary barriers cover terminal cash/asset binary barriers, no-touch at expiry, and one-touch at hit. One-touch at expiry lacks a verified general built-in QuantLib FD mapping, and no-touch at hit is excluded as financially vacuous.
- **Asian options:** restricted to unseasoned continuous averaging from valuation date to expiry with flat rates and no historical fixings. Arithmetic Asian cases compare the shared two-moment Levy approximation and exclude near-zero carry and singular Levy denominators (see [Methodology](methodology.md#digital-and-asian-options)).
- **Greeks:** not benchmarked for local volatility, Heston, barriers, digitals, Asians, quadrature, CRR, or Monte Carlo.
- **Heston:** covers three conventional ATM scenarios only; does not cover extreme correlation, Feller-violation stress, or tail strikes.
- **Local volatility:** uses a single 2x2 supplied surface (`operation = price`); `surface_point` is implemented by both adapters but not included in `required_cases.txt`.
- **Monte Carlo:** disables antithetic variates, control variates, and quasi-random (Sobol) sampling. Primary seed `5` is rejected on barrier cases to avoid QuantLib stream coupling. Reported ratios apply strictly to the reviewed error budgets, path counts, and profiles.
- **American quadrature:** not benchmarked; QuantLib's `QdFpAmerican` solves iteratively for the exercise boundary rather than performing backward continuation-value integration.
- **Engine-level algorithm note:** `QuadratureVanillaEngine` (`time_step_count = 1`) and QuantLib's `IntegralEngine` use different numerical integration strategies.

