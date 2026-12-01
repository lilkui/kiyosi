"""Record predetermined MC path/time refinements without selecting seeds."""

import copy
import json
import time

from run import (
    HERE,
    accuracy,
    command,
    executable_fingerprints,
    executable_fingerprints_changed,
    load_entries,
    match_build_evidence,
    native,
    prebuilt_rust_executable,
    read_build_evidence,
    seed_ensemble,
    validate_reference_inputs,
    write_report,
)


def analytic_checks(cases, references, executables):
    """Check independent references with both native analytic counterparts."""
    rows = []
    for case in cases.values():
        reference = references[case["id"]]
        validate_reference_inputs(case, reference)
        analytic = {
            **case,
            "family": "european_bsm"
            if case["family"] == "mc_european_bsm"
            else "single_barrier_bsm",
            "profiles": {backend: {} for backend in executables},
        }
        for backend, executable in executables.items():
            batch = native(executable, analytic, backend, 1)
            check = accuracy(batch["price"], reference, 1e-9)
            if not check["passed"]:
                raise ValueError(
                    f"analytic reference cross-check failed: {case['id']}/{backend}"
                )
            rows.append({"id": case["id"], "backend": backend, **check})
    return rows


def main():
    started = time.monotonic()
    cases = load_entries(HERE / "cases/monte_carlo.json")
    references = load_entries(HERE / "references/monte_carlo.json")
    quantlib = HERE / "build/quantlib_bench"
    evidence = read_build_evidence(quantlib)
    executables = {
        "kiyosi": prebuilt_rust_executable(evidence, quantlib_executable=quantlib),
        "quantlib": quantlib,
    }
    fingerprints = executable_fingerprints(executables)
    build_evidence = match_build_evidence(evidence, fingerprints)
    libraries = {
        backend: json.loads(command([str(binary), "--info"]))
        for backend, binary in executables.items()
    }
    checks = analytic_checks(cases, references, executables)
    rows = []
    selected_profiles = {}
    for case in cases.values():
        selected = {}
        for backend, executable in executables.items():
            quantlib_barrier = (
                backend == "quantlib" and case["family"] == "mc_barrier_bsm"
            )
            one_step = {"step_count": 1} if quantlib_barrier else {}
            profiles = [
                {"path_count": paths, **one_step} for paths in (65536, 131072, 262144)
            ]
            if quantlib_barrier:
                profiles.extend(
                    {"path_count": 262144, "step_count": steps} for steps in (2, 4, 8)
                )
            for refinement in profiles:
                experiment = copy.deepcopy(case)
                experiment["profiles"][backend].update(refinement)
                ensemble = seed_ensemble(
                    experiment, references[case["id"]], executable, backend
                )
                timing_batch = native(executable, experiment, backend, 1)
                repeat = native(executable, experiment, backend, 1)
                row = {
                    "id": case["id"],
                    "backend": backend,
                    "profile": experiment["profiles"][backend],
                    "seed_ensemble": ensemble,
                    "timing_seed_accuracy": accuracy(
                        timing_batch["price"],
                        references[case["id"]],
                        case["error_budget"],
                    ),
                    "repeatable": timing_batch["price"] == repeat["price"],
                }
                rows.append(row)
                if (
                    refinement.get("step_count", 1) == 1
                    and ensemble["passed"]
                    and row["timing_seed_accuracy"]["passed"]
                    and row["repeatable"]
                ):
                    # Baseline trials are ordered by ascending path count.
                    selected.setdefault(backend, row["profile"])
                print(
                    case["id"],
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
            if backend not in selected:
                raise RuntimeError(
                    f"no passing Monte Carlo profile: {case['id']}/{backend}"
                )
        selected_profiles[case["id"]] = selected

    document = {
        "schema_version": 1,
        "build_evidence": build_evidence,
        "libraries": libraries,
        "validation_seed_policy": "Validation uses 1009 + 97*i for i=0..31, set before inspecting results. Timing uses seed 1729.",
        "prior_collision_evidence": "monte_carlo_seed_collision.json",
        "protocol": "methodology.md#monte-carlo; budget and seeds declared before profile selection",
        "references": references,
        "analytic_cross_checks": checks,
        "experiments": rows,
        "wall_seconds": time.monotonic() - started,
        "selected_profiles": selected_profiles,
        "selection_rule": "Select the smallest tested path count that passes the ensemble, timing-seed and repeatability checks. Barrier pricing uses one interval.",
    }

    def check_executables():
        if executable_fingerprints_changed(executables, fingerprints):
            raise RuntimeError(
                "native executables changed during Monte Carlo calibration"
            )

    write_report(
        HERE / "calibration/monte_carlo.json",
        document,
        before_publish=check_executables,
    )


if __name__ == "__main__":
    main()
