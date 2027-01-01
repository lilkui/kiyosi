# Repository Guidelines

Kiyosi is a derivatives pricing library with a standalone Rust core and a Python API.

## Project structure

- `crates/kiyosi/src/`: instruments, pricing engines, market data, risk, and calendar logic. Put pricing algorithms here.
- `crates/kiyosi-python/src/`: PyO3 bindings.
- `python/src/kiyosi/`: Python API and `_native.pyi` stub.
- `crates/kiyosi/tests/` and `python/tests/`: integration suites.
- `python/tests/quantlib_reference/`: Python reference fixtures.
- `examples/python/`: runnable examples.
- `benchmarks/quantlib/`: QuantLib adapters, reference data, and reproduction instructions.

## Build and development

Requires Rust 1.85+ and Python 3.12+. Run commands from the repository root using a Python virtual environment.

- Build the Rust core (default workspace member): `cargo build --locked`
- Build the native extension with Maturin and install the Python package editable with test dependencies: `python -m pip install -e '.[test]'` (rerun after changing Rust code used by Python)
- Run the example against the installed Python API: `python examples/python/european_option.py`

## Coding style

- Use four-space indentation, `snake_case` for modules and functions, and `PascalCase` for types.
- Keep `_native.pyi` and Python exports in sync with public bindings.
- Run `cargo fmt --all --check` and `cargo clippy --workspace --all-targets --locked -- -D warnings`.
- CI runs Ruff for Python linting and formatting and ty for the package and typing fixtures; see [the CI workflow](.github/workflows/ci.yml) for the exact checks.

## Documentation

- Describe current behavior in the present tense; avoid transitional phrasing about changes or continuity.
- Follow [RFC 1574](https://rust-lang.github.io/rfcs/1574-more-api-documentation-conventions.html) and the [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/documentation.html) for Rust API docs.
- Write Python docstrings in [NumPy style](https://numpydoc.readthedocs.io/en/latest/format.html).

## Numerical scope and design principles

- Prioritize accurate prices and Greeks for realistic market inputs, relevant stress scenarios, and financial boundary cases (expiry, zero volatility, barrier touches). Supporting every finite `f64` input is not a goal.
- Reject invalid and non-finite inputs at API boundaries. Trust established invariants internally and prefer validating final results. Add intermediate checks only for concrete failure modes that existing invariants and final validation cannot prevent or detect, or when required for safe execution. Hoist loop-invariant checks when safe.
- Prefer the simplest numerically stable formula that covers the supported scenarios. Use tolerances and clamping only when justified by the model or a demonstrated numerical error. Preserve financial boundary conditions exactly where required.
- Return an explicit error when a reliable price cannot be computed, and use `GreekStatus` for unavailable sensitivities where applicable. An explicit error is an acceptable outcome for unsupported extreme inputs.
- Add fallback algorithms, scaling schemes, or specialized numerical branches only for a demonstrated failure in a supported scenario or an explicit requirement. A theoretical overflow, underflow, or synthetic floating-point counterexample alone is insufficient. Keep necessary fallbacks off the common pricing path.
- Once the supported scenarios meet their accuracy requirements, stop. Do not expand numerical coverage speculatively.

## Testing

Check existing coverage before adding a regression. Put it in the suite that owns the behavior; add it to multiple suites only when each catches a different failure.

### Placement

- **Rust core (`crates/kiyosi`)**: pricing and risk calculations, convergence, numerical edge cases, and domain rules (validation, calendars, settlement). Use it by default for broad parameter sweeps and numerical reference comparisons.
- **PyO3 bindings (`crates/kiyosi-python`)**: Rust unit tests for directly callable internals, such as dispatch helpers.
- **Python (`python/tests/`)**: imports, signatures, defaults, input conversion, exception mapping, engine dispatch, and return types and fields. Use small end-to-end checks (for example, confirm a grid setting reaches the engine in Python and test grid convergence in Rust). Keep numerical tests that need Python tools, such as live QuantLib comparisons, here too.

### Conventions

- Name Rust `#[test]` functions for the behavior they verify.
- In Python, use `test_*.py` files and `test_*` functions.
- Use independent reference values and explicit tolerances for pricing regressions.
- Fix the seed in Monte Carlo tests.

### Commands

| Suite | Command |
| --- | --- |
| Rust core | `cargo test --release --locked` |
| PyO3 binding unit tests | `cargo test -p kiyosi-python --lib --release --locked` |
| Python | `python -m pytest` |

CI checks benchmark case coverage with `unittest`.

## QuantLib benchmarks

Use `benchmarks/quantlib/` only to compare native Kiyosi and QuantLib latency for the reviewed cases in `cases/` under matching accuracy thresholds. Expand the suite or CLI only for an explicit comparison need, and do not add hardening for inputs or workflows outside those cases.

- **References**: treat checked-in `cases/` and `references/` as fixed inputs. Generate or recalibrate them offline and document reproduction steps in [methodology.md](benchmarks/quantlib/methodology.md).
- **Scope**: keep case checks to required IDs, uniqueness, and matching reference families/inputs. Keep benchmark tests to case integrity, adapter execution, accuracy, timing, and reporting. Leave financial validation to engines/adapters and numerical edge cases to the Rust core.
- **Invariants**: preserve the timing fairness, reproducibility metadata, and accuracy-gating rules in [README.md](benchmarks/quantlib/README.md) (never emit a `ratio` when a required check fails). When simplifying the runner, verify the full checked-in suite against the previous version.

## Workflow

- **Commits**: use Conventional Commits.
- **Issues and specs**: use local Markdown files; see `docs/agents/issue-tracker.md`.
- **Triage**: use the default label vocabulary in `docs/agents/triage-labels.md`.
- **Domain docs**: follow the single-context layout in `docs/agents/domain.md`.
