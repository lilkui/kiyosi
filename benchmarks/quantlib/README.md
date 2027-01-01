# QuantLib Native Benchmark

Compares native pricing latency between Kiyosi (Rust) and QuantLib 1.44 (C++ `-O3 -DNDEBUG`) across the [67 reviewed cases](required_cases.txt) under shared accuracy gates. The suite covers 23 benchmark families and 20 Kiyosi pricing engines.

- [Methodology](methodology.md): evaluation protocol, error budgets, per-family pricing semantics, and offline reference reproduction.
- [Coverage](coverage.md): suite inventory, coverage matrix, excluded engines, and known limitations.

## Scope

The benchmark measures per-request native latency for pre-constructed instruments, models, and engines after both backends pass identical accuracy gates against fixed reference values. It does not measure Python binding overhead, instrument construction cost, or runtime performance outside the checked-in `cases/` definitions.

## Layout

| Path | Role |
| --- | --- |
| `run.py` | Orchestrates builds, adapter verification, accuracy gating, paired timing, and report generation. |
| `test_run.py` | `unittest` checks for suite integrity, runner invariants, and single-worker Rust adapter accuracy. |
| `required_cases.txt` | Authoritative list of the 67 required case IDs. |
| `quantlib.cpp`, `*.hpp` | QuantLib C++17 adapter (`quantlib_bench`) dispatching all 23 benchmark families. |
| `rust/` | Cargo package `kiyosi-quantlib-bench` (`quantlib_bench` binary) dispatching Kiyosi engines. |
| `cases/*.json` | Fixed contract/market inputs, per-backend numerical profiles, error budgets, and Monte Carlo validation policies (10 files). |
| `references/*.json` | Fixed reference values, uncertainties, and provenance metadata matching `cases/` (10 files). |
| `build/` | Build artifacts, `quantlib_bench.build.json` build record, and `report.json` output. |

## Requirements

- Linux with Python 3.12+ (standard library only).
- Rust 1.85+ (matching the workspace `rust-version`).
- C++17 compiler and Boost headers.
- QuantLib C++ 1.44 compiled with `-O3 -DNDEBUG`, with `quantlib-config` on `PATH` and shared libraries resolvable by the dynamic linker.
- At least 8 available logical CPUs to run the full suite (required by the `-8-workers` Monte Carlo cases).

`run.py` enforces QuantLib version `1.44` via `quantlib-config --version`, the compiled `QL_VERSION` macro returned by `--info`, and any versioned `libQuantLib` shared library path reported by `ldd`. It also verifies that the Kiyosi adapter reports `fd_greeks_single_rollback: true`.

## Running

Run all commands from the repository root. The first invocation builds both native adapters and records their paths, toolchains, compile commands, and SHA-256 fingerprints in `benchmarks/quantlib/build/quantlib_bench.build.json`.

```sh
# Build both adapters, validate accuracy, and collect paired latency samples
python benchmarks/quantlib/run.py

# Reuse recorded builds and validate accuracy only (includes Monte Carlo seed ensembles)
python benchmarks/quantlib/run.py --no-build --validate-only

# Run one or more specific cases (repeatable --case flag)
python benchmarks/quantlib/run.py --no-build --case european-bsm-atm-call --case fd-bsm-american-put-greeks
```

### Options and Environment Variables

| Option / Variable | Behavior |
| --- | --- |
| `--case ID` | Runs only the specified case ID. Repeatable; duplicates are removed in order. |
| `--validate-only` | Runs validation (and Monte Carlo seed ensembles) without adaptation or timing. Sets `ratio` to `null`. |
| `--no-build` | Reuses executables listed in `build/quantlib_bench.build.json`. Fails if either executable path or SHA-256 fingerprint differs from the build record. |
| `QUANTLIB_CONFIG` | Command for locating QuantLib flags and version (default: `quantlib-config`). |
| `CXX` | C++17 compiler command (default: `c++`). |
| `CXXFLAGS` | Additional flags appended to the QuantLib C++ compile command (before `-O3 -DNDEBUG`). |
| `RUSTFLAGS` | Recorded verbatim in build metadata; used by Cargo during release builds. |
| `LD_LIBRARY_PATH` | Used by the dynamic linker for non-standard QuantLib shared-library locations. |

Rebuild without `--no-build` after modifying Rust or C++ adapter sources or compiler flags.

## Interpreting Reports

Each run atomically writes `benchmarks/quantlib/build/report.json`, overwriting the previous report at that path. Run timing benchmarks on an otherwise idle host.

### Top-Level Structure

- `status`: `"passed"` only if every executed case passes and executable integrity holds; otherwise `"failed"`.
- `utc`, `wall_seconds`, `machine`: timestamp, total wall time, OS, `lscpu` output, and Python version.
- `source`: Git `HEAD` revision and `git status --porcelain` state (explicitly marked unavailable if `git` fails).
- `build`: build record containing Rust and C++ commands, compiler/toolchain versions, `RUSTFLAGS`, `quantlib_config_version`, and executable SHA-256 fingerprints.
- `libraries`, `runtime_linkage`: JSON output of `<adapter> --info` for both binaries and `ldd` output for `quantlib_bench`.
- `quantlib_runtime_paths`: resolved QuantLib shared library paths used for version checks. Empty when `ldd` reports no matching path.
- `protocol`: execution parameters (`validate_only`, `target_ns`, `paired_samples`, `order`, `warmup_iterations`).
- `cases`: per-case inputs, profiles, reference values (excluding `provenance`), per-backend results (`max_errors`, raw `validation`/`adaptation`/`samples` batches, optional `seed_ensemble`, `median_ns`, `iqr_ns`), `status`, `ratio`, and optional `error`.

### Key Interpretation Rules

- **Accuracy gating:** every batch in `validation`, `adaptation`, and `samples` checks price and all requested Greeks against `abs(value - reference) + uncertainty <= budget`. Monte Carlo cases must also pass a separate 32-seed ensemble check before timing. See [Methodology](methodology.md#evaluation-protocol) for exact formulas.
- **Timing ratio:** `ratio` is `quantlib.median_ns / kiyosi.median_ns`. Values above `1.0` mean Kiyosi is faster. Greeks requests compute and return the price and all requested Greeks in one call.
- **Multi-worker cases:** `-8-workers` cases compare 8-worker Kiyosi against single-threaded QuantLib 1.44 (whose built-in Monte Carlo engine is single-threaded). To compute Kiyosi's own parallel scaling, divide the single-worker case's `kiyosi.median_ns` by the paired `-8-workers` case's `kiyosi.median_ns`.
- **Invariants and failure handling:**
  - `ratio` is `null` in `--validate-only` mode and whenever a case fails any check or times out (120 seconds per native invocation).
  - A failure in one case records `error` (`<backend>/<stage>: <reason>`) and does not stop remaining cases.
  - Any failed case causes `run.py` to exit non-zero.
  - If either native executable's SHA-256 fingerprint changes during a run, every case in the report is marked `"failed"` with `ratio: null` and the run exits non-zero.

### Console Output

Each case prints one summary line:

```text
european-bsm-atm-call passed K 0.032 us  Q 0.451 us  Q/K 14.094
```

*(Example format; timings vary by hardware, compiler, and build flags.)*

## Tests

```sh
# Suite integrity, runner invariants, and single-worker Rust adapter accuracy (no QuantLib required)
python -m unittest discover -s benchmarks/quantlib

# Full CI subset without compiling Rust
python3 -m unittest test_run.SuiteTests test_run.RunnerTests  # run from benchmarks/quantlib/

# Validate both Kiyosi and QuantLib across all 67 cases
python benchmarks/quantlib/run.py --validate-only
```

CI runs `test_run.SuiteTests` and `test_run.RunnerTests` independently and runs `test_run.NativeRustTests` (single-worker Rust requests against checked-in references) from `benchmarks/quantlib/`.
