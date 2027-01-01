#!/usr/bin/env python3
"""Build and compare fresh native Kiyosi and QuantLib pricing requests."""

import argparse
import datetime
import hashlib
import json
import math
import os
import platform
import re
import shlex
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from contextlib import ExitStack, contextmanager
from pathlib import Path

from suite_coverage import (
    GREEK_BUNDLES,
    REQUIRED,
    audit,
    finite_number,
    matches,
    valid_profile,
)

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
# The benchmark runner also works as a standalone script.
sys.path.insert(0, str(ROOT / "tools"))
from _atomic_write import atomic_text_writer

DEFAULT_QUANTLIB_EXECUTABLE = HERE / "build/quantlib_bench"
BACKENDS = ("kiyosi", "quantlib")
NATIVE_TIMEOUT_SECONDS = 120


def protect_output_path(parser, option, output, *, tracked_output=None, **inputs):
    """Keep an output separate from inputs, tracked files and other artifacts."""
    destination = output.resolve()

    def same_path(path):
        return destination == path.resolve() or (
            destination.is_file() and path.is_file() and destination.samefile(path)
        )

    for name, path in inputs.items():
        if path is None:
            continue
        overlaps = same_path(path)
        if path.is_dir():
            overlaps |= (
                destination.parent == path.resolve() and destination.match("*.json")
            ) or any(same_path(item) for item in path.glob("*.json"))
        if overlaps:
            parser.error(f"--{option} overlaps --{name.replace('_', '-')}: {output}")

    git_entry = ROOT / ".git"
    if not git_entry.exists():
        return
    try:
        git_dirs = subprocess.run(
            [
                "git",
                "rev-parse",
                "--path-format=absolute",
                "--git-dir",
                "--git-common-dir",
            ],
            cwd=ROOT,
            capture_output=True,
            check=True,
            timeout=NATIVE_TIMEOUT_SECONDS,
        ).stdout
        git_dirs = git_dirs.splitlines()
        if len(git_dirs) != 2:
            parser.error(f"cannot determine Git directories for --{option}")
        if same_path(git_entry) or any(
            destination.is_relative_to(Path(os.fsdecode(directory)).resolve())
            for directory in git_dirs
        ):
            parser.error(f"--{option} overlaps Git metadata: {output}")
        tracked = subprocess.run(
            ["git", "ls-files", "-z"],
            cwd=ROOT,
            capture_output=True,
            check=True,
            timeout=NATIVE_TIMEOUT_SECONDS,
        ).stdout
    except (OSError, subprocess.SubprocessError) as error:
        parser.error(f"cannot check tracked files for --{option}: {error}")
    if tracked_output is not None and destination != tracked_output.resolve():
        tracked_output = None
    for name in os.fsdecode(tracked).split("\0")[:-1]:
        path = ROOT / name
        if path != tracked_output and same_path(path):
            parser.error(
                f"--{option} overlaps tracked repository file {name}: {output}"
            )


def write_report(path, report, *, before_publish=None):
    """Stage the JSON report, run any final check, and publish it atomically."""
    path = path.resolve()
    path.parent.mkdir(parents=True, exist_ok=True)
    with ExitStack() as locks, atomic_text_writer(path) as output:
        json.dump(report, output, indent=2, allow_nan=False)
        output.write("\n")
        if before_publish is not None:
            locks.enter_context(lock_directories(path.parent, operation="report publication"))
            before_publish()


def command(argv, *, cwd=ROOT, timeout=None):
    """Run a command and return stdout with useful failure diagnostics."""
    try:
        result = subprocess.run(
            argv, cwd=cwd, text=True, capture_output=True, check=True, timeout=timeout
        )
    except subprocess.TimeoutExpired as error:
        raise RuntimeError(
            f"{argv[0]} timed out after {error.timeout:g} seconds"
        ) from error
    except FileNotFoundError as error:
        raise RuntimeError(f"missing executable: {argv[0]}") from error
    except subprocess.CalledProcessError as error:
        raise RuntimeError(
            f"{' '.join(map(str, argv))}: {error.stderr.strip() or error.stdout.strip() or f'exit {error.returncode}'}"
        ) from error
    return result.stdout.strip()


def optional_command(argv):
    """Identify unavailable metadata explicitly."""
    try:
        return command(argv)
    except RuntimeError as error:
        return f"unavailable: {error}"


def source_state():
    return {
        "revision": optional_command(["git", "rev-parse", "HEAD"]),
        "dirty_state": optional_command(["git", "status", "--porcelain"]),
    }


def reject_constant(value):
    """Reject nonfinite JSON numbers at the manifest boundary."""
    raise ValueError(f"nonfinite JSON number: {value}")


def finite_float(value):
    """Reject JSON exponent overflow as well as NaN/Infinity tokens."""
    result = float(value)
    if not math.isfinite(result):
        raise ValueError(f"nonfinite JSON number: {value}")
    return result


def fingerprint(path):
    """Tie recorded build commands to the supplied executable artifact."""
    with path.open("rb") as executable:
        digest = hashlib.file_digest(executable, "sha256").hexdigest()
    return {"path": str(path.resolve()), "sha256": digest}


def executable_fingerprints(executables):
    return {backend: fingerprint(path) for backend, path in executables.items()}


def executable_fingerprints_changed(executables, original):
    try:
        return executable_fingerprints(executables) != original
    except OSError:
        return True


def check_executable_fingerprints(executables, original, operation):
    """Reject evidence collected while an executable changed."""
    if executable_fingerprints_changed(executables, original):
        raise RuntimeError(f"native executables changed during {operation}")


def build_evidence_path(executable):
    return executable.with_name(f"{executable.name}.build.json")


def read_build_evidence(quantlib_executable):
    """Read the build record associated with a QuantLib adapter."""
    try:
        evidence = json.loads(
            build_evidence_path(quantlib_executable).read_text(),
            parse_constant=reject_constant,
            parse_float=finite_float,
        )
    except FileNotFoundError:
        return "unavailable: no build record for supplied executables"
    if not isinstance(evidence, dict):
        raise TypeError("build record must be a JSON object")
    return evidence


def match_build_evidence(evidence, fingerprints):
    if isinstance(evidence, dict) and evidence.get("executables") != fingerprints:
        return "unavailable: supplied executables differ from recorded build artifacts"
    return evidence


def read_if_present(path):
    try:
        return path.read_bytes()
    except FileNotFoundError:
        return None


def check_file_snapshots(snapshots, operation):
    """Reject publication when a captured input or destination changes."""
    for path, original in snapshots.items():
        current = (
            tuple(sorted(path.glob("*.json")))
            if isinstance(original, tuple)
            else read_if_present(path)
        )
        if current != original:
            raise RuntimeError(f"{operation} input changed: {path}")


def write_reference_report(destination, cases, rows, snapshots, *, operation="reference"):
    for row in rows:
        validate_reference(cases[row["id"]], row)
    write_report(
        destination,
        {"schema_version": 1, "cases": rows},
        before_publish=lambda: check_file_snapshots(snapshots, operation),
    )


def load_entries(path, *, contents=None, snapshots=None):
    """Load unique IDs, optionally retaining the file list and bytes for publication."""
    entries = {}
    files = (path,)
    if contents is None and path.is_dir():
        files = tuple(sorted(path.glob("*.json")))
        if snapshots is not None:
            files = snapshots.setdefault(path, files)
    for file in files:
        data = file.read_bytes() if contents is None else contents
        if snapshots is not None:
            data = snapshots.setdefault(file, data)
        document = json.loads(
            data,
            parse_constant=reject_constant,
            parse_float=finite_float,
        )
        if (
            type(document["schema_version"]) is not int
            or document["schema_version"] != 1
        ):
            raise ValueError(f"unsupported schema: {file}")
        for entry in document["cases"]:
            identifier = entry["id"]
            if not isinstance(identifier, str) or not identifier:
                raise ValueError(f"case ID must be a nonempty string: {file}")
            if identifier in entries:
                raise ValueError(f"duplicate case: {identifier}")
            entries[identifier] = entry
    if not entries:
        raise ValueError(f"no cases found: {path}")
    return entries


def load_reference_cases(manifest, destination):
    """Validate the same manifest bytes checked again before publication."""
    snapshots = {manifest: manifest.read_bytes(), destination: read_if_present(destination)}
    return load_entries(manifest, contents=snapshots[manifest]), snapshots


def load_calibration_inputs(root, family, destination):
    """Load cases and references from bytes retained for the publication check."""
    manifest = root / "cases" / f"{family}.json"
    reference = root / "references" / f"{family}.json"
    snapshots = {path: path.read_bytes() for path in (manifest, reference)}
    if destination not in snapshots:
        snapshots[destination] = read_if_present(destination)
    cases = load_entries(manifest, contents=snapshots[manifest])
    references = load_entries(reference, contents=snapshots[reference])
    return cases, references, snapshots


def calibration_adapters(root):
    """Check both adapters and match their fingerprints to the recorded build."""
    quantlib = root / "build/quantlib_bench"
    evidence = read_build_evidence(quantlib)
    executables = {
        "kiyosi": prebuilt_rust_executable(evidence, quantlib_executable=quantlib),
        "quantlib": quantlib,
    }
    fingerprints = executable_fingerprints(executables)
    build = match_build_evidence(evidence, fingerprints)
    return executables, fingerprints, native_libraries(executables), build


def write_calibration_report(
    destination, report, snapshots, executables, fingerprints, *, operation
):
    """Publish only while the captured inputs, executables and destination agree."""

    def check_inputs():
        check_executable_fingerprints(executables, fingerprints, operation)
        check_file_snapshots(snapshots, operation)

    write_report(destination, report, before_publish=check_inputs)


def build_rust(binary="quantlib_bench", *, timeout=None):
    """Build a benchmark binary and return the executable reported by Cargo."""
    argv = [
        "cargo",
        "build",
        "--release",
        "--locked",
        "-p",
        "kiyosi-quantlib-bench",
        "--bin",
        binary,
        "--message-format=json-render-diagnostics",
    ]
    for line in command(argv, timeout=timeout).splitlines():
        artifact = json.loads(line)
        if (
            artifact["reason"] == "compiler-artifact"
            and artifact["target"]["name"] == binary
            and artifact["executable"]
        ):
            return Path(artifact["executable"]), argv
    raise RuntimeError(f"Cargo did not report the {binary} executable")


def prebuilt_rust_executable(
    build_evidence=None, *, quantlib_executable=DEFAULT_QUANTLIB_EXECUTABLE
):
    """Use the recorded Rust path when both adapters match the build record."""
    if build_evidence is None:
        build_evidence = read_build_evidence(quantlib_executable)
    if isinstance(build_evidence, dict):
        try:
            recorded = Path(build_evidence["executables"]["kiyosi"]["path"])
            if recorded.is_absolute() and recorded.is_file():
                executables = {"kiyosi": recorded, "quantlib": quantlib_executable}
                if build_evidence["executables"] == executable_fingerprints(executables):
                    return recorded
        except (KeyError, TypeError, OSError):
            pass
    return cargo_rust_executable()


def cargo_rust_executable():
    target = ROOT / "target"
    if shutil.which("cargo"):
        metadata = json.loads(
            command(
                [
                    "cargo",
                    "metadata",
                    "--no-deps",
                    "--format-version",
                    "1",
                    "--offline",
                    "--locked",
                ]
            )
        )
        target = Path(metadata["target_directory"])
    return target / "release/quantlib_bench"


def benchmark_inputs(args):
    return {
        "cases": args.cases,
        "references": args.references,
        "quantlib_source": HERE / "quantlib.cpp",
        **{f"quantlib_header_{path.name}": path for path in HERE.glob("*.hpp")},
        "workspace_manifest": ROOT / "Cargo.toml",
        "cargo_lock": ROOT / "Cargo.lock",
        "core_manifest": ROOT / "crates/kiyosi/Cargo.toml",
        **{
            f"core_source_{path.relative_to(ROOT / 'crates/kiyosi/src')}": path
            for path in (ROOT / "crates/kiyosi/src").rglob("*.rs")
        },
        "rust_adapter_manifest": HERE / "rust/Cargo.toml",
        **{
            f"rust_source_{path.relative_to(HERE / 'rust/src')}": path
            for path in (HERE / "rust/src").rglob("*.rs")
        },
    }


def protect_build_paths(parser, args, rust_executable=None):
    """Check native build outputs before running either compiler."""
    quantlib = args.quantlib_executable
    record = build_evidence_path(quantlib)
    inputs = benchmark_inputs(args)
    protect_output_path(
        parser,
        "quantlib-executable",
        quantlib,
        rust_executable=rust_executable,
        build_record=record,
        **inputs,
    )
    protect_output_path(
        parser,
        "build-record",
        record,
        rust_executable=rust_executable,
        **inputs,
    )
    if rust_executable is not None:
        protect_output_path(parser, "rust-executable", rust_executable, **inputs)


def cargo_outputs(executable, paths):
    """Find native and target-specific adapter paths, including prospective ones."""
    target = executable.parent.parent.resolve()
    outputs = {executable, *target.glob(f"*/release/{executable.name}")}
    # Cargo can select a target through configuration we never see in metadata.
    # Also check prospective paths whose target directories do not exist yet.
    for path in paths:
        path = path.resolve()
        if (
            path.name == executable.name
            and path.parent.name == "release"
            and path.parent.parent.parent == target
        ):
            outputs.add(path)
    return sorted(outputs)


def protect_cargo_outputs(parser, args, executable):
    """Reserve the native and target-specific output paths before Cargo writes."""
    inputs = {
        **benchmark_inputs(args),
        "report": args.report,
        "quantlib_executable": args.quantlib_executable,
        "build_record": build_evidence_path(args.quantlib_executable),
    }
    for output in cargo_outputs(executable, inputs.values()):
        protect_output_path(parser, "rust-executable", output, **inputs)


@contextmanager
def lock_reference_probe(executable, name, *, on_busy=None):
    """Guard a reference executable and its outputs through publication."""
    import fcntl

    executable.parent.mkdir(parents=True, exist_ok=True)
    # Keep the lock file so every invocation locks the same inode.
    with executable.with_suffix(".lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as error:
            message = f"another {name} reference generation is running"
            if on_busy is not None:
                on_busy(message)
            raise RuntimeError(message) from error
        yield


@contextmanager
def lock_directories(*directories, operation):
    """Keep concurrent operations from replacing shared artifacts."""
    import fcntl

    with ExitStack() as locks:
        for directory in sorted({path.resolve() for path in directories}):
            directory.mkdir(parents=True, exist_ok=True)
            descriptor = os.open(directory, os.O_RDONLY | os.O_DIRECTORY)
            locks.callback(os.close, descriptor)
            try:
                fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError as error:
                raise RuntimeError(
                    f"another {operation} is using {directory}"
                ) from error
        yield


def build(args, parser):
    """Build optimized companion executables against the installed QuantLib."""
    config = shlex.split(args.quantlib_config)
    version = command([*config, "--version"])
    if version != "1.44":
        raise ValueError(f"QuantLib 1.44 required; quantlib-config reports {version}")
    flags = [*shlex.split(command([*config, "--cflags"])), *shlex.split(args.cxxflags)]
    libs = shlex.split(command([*config, "--libs"]))
    cpp = [
        *shlex.split(args.cxx),
        "-std=c++17",
        *flags,
        "-O3",
        "-DNDEBUG",
        str(HERE / "quantlib.cpp"),
        *libs,
        "-o",
    ]
    # Target-specific Cargo outputs also share this target root.
    expected_rust = cargo_rust_executable()
    cargo_target = expected_rust.parent.parent
    destination = args.quantlib_executable.resolve()
    with lock_directories(cargo_target, destination.parent, operation="benchmark build"):
        protect_cargo_outputs(parser, args, expected_rust)
        source = source_state()
        rust_executable, rust = build_rust()
        protect_build_paths(parser, args, rust_executable)
        protect_output_path(
            parser, "report", args.report, rust_executable=rust_executable
        )
        cxx_version = command([*shlex.split(args.cxx), "--version"])
        with tempfile.TemporaryDirectory(dir=destination.parent) as temporary:
            adapter = Path(temporary) / destination.name
            command([*cpp, str(adapter)])
            adapter.replace(destination)
        evidence = {
            "source": source,
            "rust_command": rust,
            "cpp_command": [*cpp, str(args.quantlib_executable)],
            "quantlib_config_version": version,
            "rust_profile": "Cargo release; thin LTO",
            "installed_quantlib_build_flags": "unavailable: verify optimized installation manually",
            "executables": {
                "kiyosi": fingerprint(rust_executable),
                "quantlib": fingerprint(args.quantlib_executable),
            },
            "rustflags": os.environ.get("RUSTFLAGS", "unset"),
            "cxx_version": cxx_version,
        }
        write_report(build_evidence_path(args.quantlib_executable), evidence)
    return rust_executable, evidence


def valid_native_parameters(parameters):
    return all(
        type(value) is str or finite_number(value) for value in parameters.values()
    )


def native(executable, case, backend, iterations, *, warmup=True):
    """Invoke the public native batch protocol outside its timed region."""
    inputs = case["inputs"]
    profile = case["profiles"][backend]
    if not valid_profile(case["family"], inputs, profile):
        raise ValueError(f"contract and market terms must be shared: {case['id']}")
    if set(inputs) & set(profile) or {"family", "iterations", "skip_warmup"} & (
        set(inputs) | set(profile)
    ):
        raise ValueError(f"overlapping native parameters: {case['id']}")
    parameters = {
        "family": case["family"],
        "iterations": iterations,
        **inputs,
        **profile,
    }
    if not warmup:
        parameters["skip_warmup"] = "true"
    if not valid_native_parameters(parameters):
        raise ValueError(
            f"native parameters must be scalar numbers or strings: {case['id']}"
        )
    result = json.loads(
        command(
            [str(executable), *(f"{key}={value}" for key, value in parameters.items())],
            timeout=NATIVE_TIMEOUT_SECONDS,
        ),
        parse_constant=reject_constant,
        parse_float=finite_float,
    )
    if (
        not isinstance(result, dict)
        or not finite_number(result.get("price"))
        or type(result.get("iterations")) is not int
        or result["iterations"] != iterations
        or type(result.get("elapsed_ns")) is not int
        or result["elapsed_ns"] <= 0
        or type(result.get("warmup_iterations")) is not int
        or result["warmup_iterations"] != (3 if warmup else 0)
    ):
        raise ValueError(f"invalid native result: {backend}/{case['id']}: {result}")
    requested = GREEK_BUNDLES.get(case["family"], ())
    if requested:
        greeks = result.get("greeks")
        if not isinstance(greeks, dict):
            raise ValueError(
                f"missing native Greeks ({', '.join(requested)}): {backend}/{case['id']}"
            )
        for greek in requested:
            if not finite_number(greeks.get(greek)):
                raise ValueError(
                    f"missing or invalid native {greek}: {backend}/{case['id']}"
                )
        if set(greeks) != set(requested):
            raise ValueError(f"unexpected native Greeks: {backend}/{case['id']}")
    return result


def validate_reference_inputs(case, reference):
    """Require the recorded family and inputs to match the priced scenario."""
    provenance = reference.get("provenance")
    inputs = provenance.get("inputs") if isinstance(provenance, dict) else None
    if not isinstance(inputs, dict):
        raise TypeError(
            f"reference inputs missing or invalid for benchmark case {case['id']}"
        )
    if (
        inputs != case["inputs"]
        or not valid_native_parameters(inputs)
        or not valid_native_parameters(case["inputs"])
    ):
        raise ValueError(f"reference inputs differ from benchmark case {case['id']}")
    family = provenance.get("family")
    if not isinstance(family, str) or family != case.get("family"):
        raise ValueError(f"reference family missing or different for benchmark case {case['id']}")


def reference_values(reference):
    """Return a finite reference value and finite nonnegative uncertainty."""
    value = reference.get("value")
    uncertainty = reference.get("uncertainty")
    if not finite_number(value):
        raise ValueError("reference value must be finite")
    if not finite_number(uncertainty) or uncertainty < 0:
        raise ValueError("reference uncertainty must be finite and nonnegative")
    return value, uncertainty


def validate_reference(case, reference):
    """Validate a benchmark reference and return the case's error budget."""
    validate_reference_inputs(case, reference)
    budget = case["error_budget"]
    if not finite_number(budget) or budget <= 0:
        raise ValueError("error_budget must be finite and positive")
    _, uncertainty = reference_values(reference)
    if uncertainty > budget * 0.1:
        raise ValueError("reference uncertainty must be <= 10% of case budget")
    requested = GREEK_BUNDLES.get(case.get("family"))
    if requested:
        budgets = case.get("greek_error_budgets")
        greeks = reference.get("greeks")
        if not isinstance(budgets, dict) or set(budgets) != set(requested):
            raise ValueError("Greek error budgets must match the requested Greeks")
        if not isinstance(greeks, dict):
            raise ValueError("missing Greek references")
        for greek in requested:
            if not finite_number(budgets[greek]) or budgets[greek] <= 0:
                raise ValueError(f"{greek} error budget must be finite and positive")
            if not isinstance(greeks.get(greek), dict):
                raise TypeError(f"missing or invalid {greek} reference")
            try:
                _, uncertainty = reference_values(greeks[greek])
            except ValueError as error:
                raise ValueError(f"{greek}: {error}") from error
            if uncertainty > budgets[greek] * 0.1:
                raise ValueError(
                    f"{greek} reference uncertainty must be <= 10% of its budget"
                )
        if set(greeks) != set(requested):
            raise ValueError("unexpected Greek references")
    return budget


def validate_references(cases, references):
    """Validate calibration references before pricing any of the cases."""
    for identifier, case in cases.items():
        validate_reference(case, references[identifier])


def accuracy(value, reference, budget, *, metric="price"):
    """Apply the same conservative absolute error budget to both libraries."""
    expected, uncertainty = reference_values(reference)
    error = abs(value - expected)
    total = error + uncertainty
    finite_total = finite_number(total)
    result = {
        metric: value,
        "absolute_error": error if finite_number(error) else None,
        "error_including_reference_uncertainty": total if finite_total else None,
        "passed": finite_total and total <= budget,
    }
    if not finite_total:
        result["error"] = f"{metric} error including reference uncertainty overflowed"
    return result


def batch_accuracy(batch, case, reference, budget):
    """Check the price and every requested Greek from the same native batch."""
    result = accuracy(batch["price"], reference, budget)
    requested = GREEK_BUNDLES.get(case["family"], ())
    if requested:
        greeks = {
            greek: accuracy(
                batch["greeks"][greek],
                reference["greeks"][greek],
                case["greek_error_budgets"][greek],
                metric="value",
            )
            for greek in requested
        }
        result["greeks"] = greeks
        result["price_passed"] = result["passed"]
        result["passed"] = result["price_passed"] and all(
            check["passed"] for check in greeks.values()
        )
    return result


def merge_accuracy(previous, current):
    """Keep the largest observed error for the price and each requested Greek."""

    def error(check):
        total = check["error_including_reference_uncertainty"]
        return math.inf if total is None else total

    price = max(previous, current, key=error)
    if "greeks" not in current:
        return price

    greeks = {
        name: max(previous["greeks"][name], check, key=error)
        for name, check in current["greeks"].items()
    }
    return {
        **price,
        "greeks": greeks,
        "passed": price["price_passed"]
        and all(check["passed"] for check in greeks.values()),
    }


def seed_ensemble(case, reference, executable, backend, *, warmup=True):
    """Measure empirical error and sampling dispersion outside timing."""
    value, uncertainty = reference_values(reference)
    policy = case["mc_validation"]
    seeds = policy["seeds"]
    timing_seed = policy["timing_seed"]
    if (
        len(seeds) < 16
        or len(set(seeds)) != len(seeds)
        or any(
            type(seed) is not int or not 0 < seed <= 4294967295
            for seed in [*seeds, timing_seed]
        )
        or timing_seed in seeds
    ):
        raise ValueError(
            "MC requires >=16 unique positive 32-bit validation seeds and a separate timing seed"
        )
    profile = case["profiles"][backend]
    if profile["seed"] != timing_seed:
        raise ValueError("native seed must equal predetermined timing_seed")
    limits = ("max_rmse", "max_abs_bias", "max_sample_stddev")
    if any(
        not finite_number(policy[key]) or not 0 < policy[key] <= case["error_budget"]
        for key in limits
    ):
        raise ValueError("MC precision limits must be positive and <= case budget")
    offset = policy.get("calibration_seed_offset")
    if offset is not None and (type(offset) is not int or offset <= 0):
        raise ValueError("calibration seeds must use the predetermined positive offset")
    if "calibration_seed" in profile:
        if (
            offset is None
            or type(profile["calibration_seed"]) is not int
            or profile["calibration_seed"] != timing_seed + offset
        ):
            raise ValueError("calibration seed must equal timing_seed plus the offset")
        pricing_seeds = {*seeds, timing_seed}
        if max(pricing_seeds) + offset > 4294967295:
            raise ValueError("calibration seeds must fit in 32 bits")
        if any(seed + offset in pricing_seeds for seed in pricing_seeds):
            raise ValueError(
                "calibration seeds must be disjoint from pricing and timing seeds"
            )
    rows = []
    for seed in seeds:
        validation_profile = {**profile, "seed": seed}
        if "calibration_seed" in profile:
            validation_profile["calibration_seed"] = seed + offset
        validation_case = {**case, "profiles": {backend: validation_profile}}
        batch = native(executable, validation_case, backend, 1, warmup=warmup)
        signed_error = batch["price"] - value
        if not finite_number(signed_error):
            raise ValueError(f"price error overflowed for {backend} seed {seed}")
        rows.append(
            {
                "seed": seed,
                "profile": validation_profile,
                "price": batch["price"],
                "signed_error": signed_error,
            }
        )
    errors = [row["signed_error"] for row in rows]
    maximum = max(map(abs, errors))
    rmse = (
        maximum * math.sqrt(statistics.mean((error / maximum) ** 2 for error in errors))
        if maximum
        else 0.0
    )
    bias = statistics.mean(errors)
    dispersion = statistics.stdev(errors)
    if not all(finite_number(metric) for metric in (rmse, bias, dispersion)):
        raise ValueError(f"Monte Carlo error metrics overflowed for {backend}")
    accuracy_passed = (
        rmse + uncertainty <= policy["max_rmse"]
        and abs(bias) + uncertainty <= policy["max_abs_bias"]
        and maximum + uncertainty <= case["error_budget"]
    )
    precision_passed = dispersion <= policy["max_sample_stddev"]
    return {
        "samples": rows,
        "rmse": rmse,
        "signed_bias": bias,
        "sample_stddev": dispersion,
        "mean_standard_error": dispersion / math.sqrt(len(seeds)),
        "max_absolute_error": maximum,
        "accuracy_passed": accuracy_passed,
        "precision_passed": precision_passed,
        "passed": accuracy_passed and precision_passed,
    }


def print_seed_ensemble(identifier, backend, refinement, ensemble):
    print(
        identifier,
        backend,
        refinement,
        "RMSE",
        ensemble["rmse"],
        "bias",
        ensemble["signed_bias"],
        "SD",
        ensemble["sample_stddev"],
        "max",
        ensemble["max_absolute_error"],
        "pass",
        ensemble["passed"],
        flush=True,
    )


def validate_native_registry(backend, metadata, expected_library):
    """Check the adapter registry and library identity before measuring."""
    if (
        not isinstance(metadata, dict)
        or not isinstance(metadata.get("version"), str)
        or not isinstance(metadata.get("families"), list)
        or any(not isinstance(family, str) for family in metadata["families"])
    ):
        raise ValueError(f"invalid native registry: {backend}")
    if metadata.get("library") != expected_library:
        raise ValueError(
            f"wrong native library for {backend}: expected {expected_library}, "
            f"got {metadata.get('library')!r}"
        )


def native_libraries(executables, *, report=None):
    """Check adapter identities and retain registry diagnostics in the run report."""
    info = {
        backend: json.loads(
            command([str(executable), "--info"], timeout=NATIVE_TIMEOUT_SECONDS),
            parse_constant=reject_constant,
            parse_float=finite_float,
        )
        for backend, executable in executables.items()
    }
    if report is not None:
        report["libraries"] = info
    for backend, metadata in info.items():
        expected_library = "QuantLib" if backend == "quantlib" else "kiyosi"
        validate_native_registry(backend, metadata, expected_library)
    if info["quantlib"]["version"] != "1.44":
        raise ValueError(f"QuantLib 1.44 headers required: {info['quantlib']}")
    return info


def native_family_error(family, backend, metadata):
    """Return the reason a native adapter cannot benchmark a family."""
    if family not in metadata["families"]:
        return f"missing native family {backend}/{family}"
    if (
        family == "fd_bsm_greeks"
        and backend == "kiyosi"
        and metadata.get("fd_greeks_single_rollback") is not True
    ):
        return f"{backend}/{family} requires single-rollback Greeks support. Rebuild the Rust adapter."
    return None


def measure(case, reference, executables, args, info):
    """Check accuracy, independently adapt batches, then collect 15 pairs."""
    result = {
        **case,
        "reference": reference,
        "backends": {},
        "ratio": None,
        "status": "failed",
    }
    try:
        budget = validate_reference(case, reference)
        unsupported = [
            error
            for backend in BACKENDS
            if (error := native_family_error(case["family"], backend, info[backend]))
            is not None
        ]
        if unsupported:
            result["status"] = "unsupported"
            raise ValueError(", ".join(unsupported))
        for backend in BACKENDS:
            batch = native(
                executables[backend],
                case,
                backend,
                1,
                warmup=info[backend].get("skip_warmup") is not True,
            )
            result["backends"][backend] = {
                "accuracy": batch_accuracy(batch, case, reference, budget),
                "warmup": batch,
            }
        if not all(
            value["accuracy"]["passed"] for value in result["backends"].values()
        ):
            result["status"] = "accuracy_failed"
            return result
        if case["family"].startswith("mc_") or "mc_validation" in case:
            if "mc_validation" not in case:
                raise ValueError("Monte Carlo cases require mc_validation")
            for backend in BACKENDS:
                result["backends"][backend]["seed_ensemble"] = seed_ensemble(
                    case,
                    reference,
                    executables[backend],
                    backend,
                    warmup=info[backend].get("skip_warmup") is not True,
                )
            ensembles = [
                value["seed_ensemble"] for value in result["backends"].values()
            ]
            if not all(value["precision_passed"] for value in ensembles):
                result["status"] = "precision_failed"
                return result
            if not all(value["accuracy_passed"] for value in ensembles):
                result["status"] = "accuracy_failed"
                return result
        if args.price_only:
            result["status"] = "passed"
            return result
        counts = {}
        for backend in BACKENDS:
            iterations = 1
            adaptation = []
            data = result["backends"][backend]
            data["timing"] = {
                "adaptation": adaptation,
                "samples": [],
            }
            for _ in range(12):
                batch = native(executables[backend], case, backend, iterations)
                adaptation.append(batch)
                check = batch_accuracy(batch, case, reference, budget)
                data["accuracy"] = merge_accuracy(data["accuracy"], check)
                if not check["passed"]:
                    result["status"] = "accuracy_failed"
                    return result
                if batch["elapsed_ns"] >= args.target_ms * 1e6:
                    break
                iterations = min(
                    1_000_000_000,
                    max(
                        iterations + 1,
                        math.ceil(
                            iterations
                            * args.target_ms
                            * 1e6
                            / batch["elapsed_ns"]
                            * 1.1
                        ),
                    ),
                )
            else:
                raise ValueError(f"cannot adapt batch: {backend}")
            counts[backend] = iterations
        result["sample_order"] = []
        for index in range(15):
            order = BACKENDS if index % 2 == 0 else BACKENDS[::-1]
            result["sample_order"].append(list(order))
            for backend in order:
                batch = native(executables[backend], case, backend, counts[backend])
                data = result["backends"][backend]
                data["timing"]["samples"].append(batch)
                check = batch_accuracy(batch, case, reference, budget)
                data["accuracy"] = merge_accuracy(data["accuracy"], check)
        for backend in BACKENDS:
            timing = result["backends"][backend]["timing"]
            latencies = [
                batch["elapsed_ns"] / batch["iterations"] for batch in timing["samples"]
            ]
            quartiles = statistics.quantiles(latencies, n=4, method="inclusive")
            timing.update(
                median_ns=statistics.median(latencies),
                q1_ns=quartiles[0],
                q3_ns=quartiles[2],
                iqr_ns=quartiles[2] - quartiles[0],
            )
        if all(value["accuracy"]["passed"] for value in result["backends"].values()):
            result["ratio"] = (
                result["backends"]["quantlib"]["timing"]["median_ns"]
                / result["backends"]["kiyosi"]["timing"]["median_ns"]
            )
            result["status"] = "passed"
        else:
            result["status"] = "accuracy_failed"
    except (
        RuntimeError,
        ValueError,
        OSError,
        KeyError,
        TypeError,
        OverflowError,
    ) as error:
        result["error"] = str(error)
    return result


def table(cases):
    """Print per-case latency and spread without an aggregate score."""
    print(
        "case / engine / model | accuracy (K / Q abs error) | K median [IQR] us | Q median [IQR] us | Q/K"
    )
    for case in cases:
        values = []
        errors = []
        for backend in BACKENDS:
            data = case["backends"].get(backend, {})
            accuracy_result = data.get("accuracy")
            error = accuracy_result["absolute_error"] if accuracy_result else None
            errors.append(f"{error:.3g}" if error is not None else "unavailable")
            timing = data.get("timing", {})
            values.append(
                f"{timing['median_ns'] / 1000:.3f} [{timing['iqr_ns'] / 1000:.3f}]"
                if "median_ns" in timing
                else "unavailable"
            )
        ratio = f"{case['ratio']:.3f}" if case["ratio"] is not None else "suppressed"
        print(
            f"{case['id']} / {case.get('engine', 'unknown')} / {case.get('model', 'unknown')} | {case['status']} ({' / '.join(errors)}) | {' | '.join(values)} | {ratio}"
        )
        if "error" in case:
            print(f"  {case['error']}")
        for backend, data in case["backends"].items():
            for greek, check in data.get("accuracy", {}).get("greeks", {}).items():
                if not check["passed"]:
                    total = check["error_including_reference_uncertainty"]
                    budget = case["greek_error_budgets"][greek]
                    detail = (
                        check.get("error")
                        or f"error including uncertainty {total:.6g} exceeds {budget:.6g}"
                    )
                    print(f"  {backend} {greek} failed: {detail}")


def main(argv=None):
    """Write diagnostic JSON and return failure for any requested failed case."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--no-build", action="store_true", help="use existing native executables"
    )
    parser.add_argument(
        "--rust-executable",
        type=Path,
        help="Rust executable to use with --no-build",
    )
    parser.add_argument(
        "--quantlib-executable", type=Path, default=DEFAULT_QUANTLIB_EXECUTABLE
    )
    parser.add_argument(
        "--quantlib-config",
        default=os.environ.get("QUANTLIB_CONFIG", "quantlib-config"),
    )
    parser.add_argument("--cxx", default=os.environ.get("CXX", "c++"))
    parser.add_argument("--cxxflags", default=os.environ.get("CXXFLAGS", ""))
    parser.add_argument("--cases", type=Path, default=HERE / "cases")
    parser.add_argument("--references", type=Path, default=HERE / "references")
    parser.add_argument(
        "--case", action="append", help="select an ID; repeat for multiple cases"
    )
    parser.add_argument(
        "--validate-only",
        dest="price_only",
        action="store_true",
        help="check requested prices and Greeks without collecting timing pairs",
    )
    parser.add_argument(
        "--target-ms", type=float, default=20, help="minimum adaptive batch duration"
    )
    parser.add_argument(
        "--report",
        type=Path,
        default=HERE / "report.json",
        help="report destination, separate from tracked files, manifests and native artifacts",
    )
    args = parser.parse_args(argv)
    report_path = args.report.resolve()
    if args.rust_executable is not None:
        args.rust_executable = args.rust_executable.absolute()
    args.quantlib_executable = args.quantlib_executable.absolute()
    protect_output_path(
        parser,
        "report",
        args.report,
        rust_executable=args.rust_executable,
        quantlib_executable=args.quantlib_executable,
        build_record=build_evidence_path(args.quantlib_executable),
        **benchmark_inputs(args),
    )
    if not args.no_build:
        protect_build_paths(parser, args)
    # Even a failed prerequisite can publish a diagnostic report before the build.
    if report_path.name == "quantlib_bench":
        try:
            outputs = cargo_outputs(cargo_rust_executable(), [report_path])
        except (OSError, RuntimeError, ValueError, KeyError, TypeError) as error:
            parser.error(f"cannot check Cargo outputs for --report: {error}")
        for output in outputs:
            protect_output_path(parser, "report", args.report, rust_executable=output)
    try:
        snapshots = {report_path: read_if_present(report_path)}
    except OSError as error:
        parser.error(f"cannot read existing report: {error}")
    start = time.monotonic()
    report = {
        "schema_version": 1,
        "status": "failed",
        "cases": [],
        "utc": datetime.datetime.now(datetime.UTC).isoformat(),
        "protocol": {
            "paired_samples": 15,
            "target_ms": args.target_ms if finite_number(args.target_ms) else None,
            "mc_workers": "per-case backend profiles",
            "quartiles": "inclusive linear interpolation",
            "price_only": args.price_only,
        },
        "machine": {
            "os": platform.platform(),
            "architecture": platform.machine(),
            "cpu": optional_command(["lscpu"]),
        },
        "source": source_state(),
        "toolchains": {
            "rustc": optional_command(["rustc", "--version"]),
            "cargo": optional_command(["cargo", "--version"]),
            "python": sys.version,
        },
    }
    try:
        if args.no_build:
            report["build"] = read_build_evidence(args.quantlib_executable)
            rust_executable = args.rust_executable or prebuilt_rust_executable(
                report["build"], quantlib_executable=args.quantlib_executable
            )
        else:
            rust_executable = cargo_rust_executable()
            protect_build_paths(parser, args, rust_executable)
        protect_output_path(
            parser, "report", args.report, rust_executable=rust_executable
        )
        if not sys.platform.startswith("linux"):
            raise ValueError("native benchmarks currently support Linux")
        if not math.isfinite(args.target_ms) or args.target_ms <= 0:
            raise ValueError("target-ms must be finite and positive")
        cases = load_entries(args.cases, snapshots=snapshots)
        selected = list(dict.fromkeys(args.case if args.case is not None else cases))
        cells = audit(cases)
        report["coverage"] = {
            "mode": "focused" if args.case is not None else "complete",
            "required_cells": len(cells),
            "covered_cells": sum(bool(cell["cases"]) for cell in cells),
            "eligible_engines": sorted({cell["engine"] for cell in cells}),
            "cells": cells,
        }
        for identifier in selected:
            case = cases.get(
                identifier, {"id": identifier, "engine": "unknown", "model": "unknown"}
            )
            error = None
            status = "pending"
            if identifier not in cases:
                error, status = "unknown requested case", "unsupported"
            elif not any(matches(case, cell) for cell in REQUIRED):
                error, status = (
                    "unsupported engine/model/product semantics",
                    "unsupported",
                )
            report["cases"].append(
                {**case, "status": status, "backends": {}, "ratio": None}
            )
            if error:
                report["cases"][-1]["error"] = error
        if args.case is None:
            for cell in cells:
                if not cell["cases"]:
                    report["cases"].append(
                        {
                            **cell,
                            "id": "required:" + cell["id"],
                            "status": "missing_coverage",
                            "error": "missing required semantic cell",
                            "backends": {},
                            "ratio": None,
                        }
                    )
        references = load_entries(args.references, snapshots=snapshots)
        if not args.no_build:
            if args.rust_executable is not None:
                raise ValueError("--rust-executable requires --no-build")
            rust_executable, report["build"] = build(args, parser)
        executables = {
            "kiyosi": rust_executable,
            "quantlib": args.quantlib_executable,
        }
        try:
            fingerprints = executable_fingerprints(executables)
        except FileNotFoundError as error:
            raise RuntimeError(f"missing executable: {error.filename}") from error
        report["build"] = match_build_evidence(report["build"], fingerprints)
        if not args.no_build and not isinstance(report["build"], dict):
            raise ValueError("native executables changed after the benchmark build")
        info = native_libraries(executables, report=report)
        for cell in report["coverage"]["cells"]:
            cell["native_support"] = {
                backend: native_family_error(cell["family"], backend, info[backend])
                is None
                for backend in BACKENDS
            }
        report["runtime_linkage"] = optional_command(
            ["ldd", str(args.quantlib_executable)]
        )
        resolved = []
        for line in report["runtime_linkage"].splitlines():
            if "libQuantLib" not in line:
                continue
            match = re.search(r"=> (\S+)", line)
            if match and Path(match[1]).exists():
                path = Path(match[1]).resolve()
                version = re.search(
                    r"(?:QuantLib[-_]|\.so\.)(\d+\.\d+)(?:\D|$)", path.name
                )
                resolved.append(
                    {
                        "path": str(path),
                        "filename_version": version[1] if version else None,
                    }
                )
        report["runtime_library"] = {
            "resolved": resolved,
            "version_api": "unavailable: QuantLib exposes no runtime library version API",
        }
        if any(item["filename_version"] not in (None, "1.44") for item in resolved):
            raise ValueError(f"QuantLib 1.44 runtime filename required: {resolved}")
        for index, row in enumerate(report["cases"]):
            if row["status"] != "pending":
                continue
            identifier = row["id"]
            if identifier not in references:
                row.update(status="failed", error="missing reference")
            else:
                report["cases"][index] = measure(
                    cases[identifier], references[identifier], executables, args, info
                )
        if executable_fingerprints_changed(executables, fingerprints):
            message = "native executables changed during the benchmark"
            report["build"] = f"unavailable: {message}"
            for row in report["cases"]:
                if row["backends"]:
                    row.update(status="failed", ratio=None, error=message)
                    for backend in row["backends"].values():
                        backend.pop("timing", None)
            raise ValueError(message)
        if report["cases"] and all(
            case["status"] == "passed" for case in report["cases"]
        ):
            report["status"] = "passed"
    except (
        RuntimeError,
        ValueError,
        OSError,
        KeyError,
        TypeError,
        OverflowError,
    ) as error:
        report["error"] = str(error)
        print(f"benchmark failed: {error}", file=sys.stderr)
        for row in report["cases"]:
            if row["status"] == "pending":
                row.update(status="prerequisite_failed", error=str(error))
    table(report["cases"])
    report["wall_seconds"] = time.monotonic() - start
    try:
        write_report(
            report_path,
            report,
            before_publish=lambda: check_file_snapshots(snapshots, "benchmark"),
        )
    except (OSError, RuntimeError) as error:
        print(f"cannot publish benchmark report: {error}", file=sys.stderr)
        return 1
    return 0 if report["status"] == "passed" else 1


if __name__ == "__main__":
    sys.exit(main())
