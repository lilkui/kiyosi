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

Requires Rust 1.85+ and Python 3.12+. Run commands from the repository root and use a virtual environment for Python.

- Build the Rust core (default workspace member): `cargo build --locked`
- Build the native extension with Maturin and install the editable Python package with test dependencies: `python -m pip install -e '.[test]'` (rerun after changing Rust code used by Python)
- Exercise the installed Python API: `python examples/python/european_option.py`

## Coding style

- Use four-space indentation, `snake_case` for modules and functions, and `PascalCase` for types.
- Keep `_native.pyi` and Python exports in sync with public bindings.
- Run `cargo fmt --all --check` and `cargo clippy --workspace --all-targets --locked -- -D warnings`.
- CI runs Ruff for Python linting and formatting and ty for the package and typing fixtures. See [the CI workflow](.github/workflows/ci.yml) for exact checks.

## Documentation

- Describe current behavior in the present tense. Omit transitional language about changes or continuity.
- Follow [RFC 1574](https://rust-lang.github.io/rfcs/1574-more-api-documentation-conventions.html) and the [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/documentation.html) for Rust API docs.
- Write Python docstrings in [NumPy style](https://numpydoc.readthedocs.io/en/latest/format.html).

## Testing

Check existing coverage before adding a regression. Put it in the suite that owns the behavior, and use multiple suites only when each catches a different failure.

### Placement

- **Rust core (`crates/kiyosi`)**: pricing and risk calculations, convergence, numerical edge cases, and domain rules (validation, calendars, settlement). Use it by default for broad parameter sweeps and numerical reference comparisons.
- **PyO3 bindings (`crates/kiyosi-python`)**: Rust unit tests for internals you can call directly, such as dispatch helpers.
- **Python (`python/tests/`)**: imports, signatures, defaults, input conversion, exception mapping, engine dispatch, and return types and fields. Use small end-to-end cases (for example, verify a grid setting reaches the engine in Python and test grid convergence in Rust). Numerical tests requiring Python tools, such as live QuantLib comparisons, also belong here.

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

Use `benchmarks/quantlib/` only to compare native Kiyosi and QuantLib latency for the reviewed cases in `cases/` under matching accuracy thresholds. Expand the suite or CLI only for an explicit comparison need, and focus fixes on accuracy, timing fairness, and reproducibility rather than speculative hardening for inputs or workflows outside those cases.

- **References**: generate references and calibrate settings offline, treating checked-in files as fixed inputs. When changing a case, verify its references and document reproduction steps in [methodology.md](benchmarks/quantlib/methodology.md).
- **Checks and limits**: limit case integrity checks to required case IDs, uniqueness, and matching reference families and inputs. Leave financial validation to pricing engines and native adapters, and numerical edge cases to the Rust core. Limit benchmark tests to case integrity, adapter execution, accuracy checks, timing, and reporting.
- **Timing and reporting**: preserve native timing, warmups, adaptive batches, and alternating paired samples. Record raw samples, settings, build and machine details, and failures needed to reproduce and interpret results. Publish a latency ratio only when both adapters pass every applicable price and Greeks check across validation, adaptive batching, and timing (including multi-seed Monte Carlo checks where applicable), with reference uncertainty in each error budget.
- **Runner changes**: after simplifying the runner, verify the full checked-in suite against the previous version.

## Workflow

- **Commits**: use Conventional Commits.
- **Issues and specs**: use local Markdown files; see `docs/agents/issue-tracker.md`.
- **Triage**: use the default label vocabulary in `docs/agents/triage-labels.md`.
- **Domain docs**: follow the single-context layout in `docs/agents/domain.md`.
